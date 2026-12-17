//! Floating recording control bar: a small always-on-top pill just above the Dock with
//! elapsed time, Pause (a wider orange Resume while paused), Stop, Mute and (when recording
//! the webcam) Webcam on/off. If the webcam drops out, a second pill over it says so. The
//! window follows the pill's size (`fit_window`).
//! Drag it by its left end (the grip, the dot and the time); the next recording opens it
//! where it was left, while that spot is still on the main display.
//!
//! Keeping it out of the recording: the screen recorder (ScreenCaptureKit) leaves out every
//! Clipper window, and the bar is also marked `NSWindowSharingNone` so screenshots and other
//! capture tools skip it.

use crate::editor::icons;
use crate::theme as tk;
use crate::{Clipper, ui};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::{Disableable, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, ClickEvent, CursorStyle, Entity, FontWeight, MouseButton, Pixels, Point, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, rgb, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

const W: f32 = 316.;
/// Extra width for the webcam button, and for Resume while paused.
const W_CAM: f32 = 48.;
const W_RESUME: f32 = 67.;
const H: f32 = 60.;
/// A round button in the bar, and the Resume pill.
const BTN: f32 = 44.;
/// The "webcam disconnected" pill, and the gap over the bar.
const ALERT: (f32, f32) = (474., 54.);
const ALERT_GAP: f32 = 10.;
/// Room around the pill for its shadow (the window itself is transparent).
const INSET: f32 = 6.;
/// Gap between the bar and the top of the Dock (or the bottom of the screen).
const BOTTOM_GAP: f32 = 10.;

/// Where the bar's window was when the last recording ended (bottom-left, main display
/// points).
static PLACE: Mutex<Option<Point<Pixels>>> = Mutex::new(None);

/// The bar's window size: the pill's, plus the alert over it.
fn window_size(webcam: bool, paused: bool, alert: bool) -> (f32, f32) {
    let w = W + if webcam { W_CAM } else { 0. } + if paused { W_RESUME } else { 0. };
    if alert { (w.max(ALERT.0) + INSET * 2., H + ALERT_GAP + ALERT.1 + INSET * 2.) } else { (w + INSET * 2., H + INSET * 2.) }
}

/// What the bar shows; read from `Clipper` on every render.
#[derive(PartialEq)]
pub struct BarState {
    pub starting: bool,
    pub paused: bool,
    pub muted: bool,
    pub has_audio: bool,
    /// This recording has a webcam, and whether it's on right now.
    pub has_webcam: bool,
    pub webcam_on: bool,
    /// The webcam was on and stopped mid-recording.
    pub cam_lost: bool,
    pub secs: u64,
    pub pause_key: String,
    pub stop_key: String,
}

pub struct ControlBar {
    clipper: Entity<Clipper>,
    /// Opened with room for the webcam button.
    webcam: bool,
    /// The window's current size.
    size: (f32, f32),
    /// The "webcam disconnected" notice was read.
    alert_seen: bool,
}

/// Opens the bar centered above the Dock. `webcam` adds the webcam button.
pub fn open(clipper: Entity<Clipper>, webcam: bool, cx: &mut App) -> Option<AnyWindowHandle> {
    let display = cx.primary_display()?;
    // `visible_bounds` excludes the menu bar and the Dock.
    let area = display.bounds();
    let visible = display.visible_bounds();
    let (w, h) = window_size(webcam, false, false);
    let bottom = visible.origin.y + visible.size.height;
    let centered = point(
        visible.origin.x + (visible.size.width - px(w)) / 2.,
        bottom - px(h) - px(BOTTOM_GAP),
    );
    // Where it was dragged last time, if the whole bar still fits there (the Dock or the
    // display may have changed since).
    let frame = |o: Point<Pixels>| Bounds::new(o, size(px(w), px(h)));
    let placed = PLACE.lock().ok().and_then(|p| *p).map(|o| point(o.x, o.y - px(h))).filter(|&o| {
        let b = frame(o);
        b.left() >= visible.left() && b.right() <= visible.right() && b.top() >= visible.top() && b.bottom() <= visible.bottom()
    });
    let origin = placed.unwrap_or(centered);
    // Distance from the bar's bottom edge to the bottom of the display (AppKit's origin).
    let appkit_y = f64::from(f32::from(area.origin.y + area.size.height - (origin.y + px(h))));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(frame(origin))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        // Moved only by dragging its grip (`start_window_move`); it has no title bar.
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id: Some(display.id()),
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        // AppKit coordinates: origin at the bottom-left of the primary display.
        let x = f64::from(f32::from(origin.x));
        make_borderless(window, (x, appkit_y));
        // Dev escape hatch for screenshotting the bar itself.
        if !(cfg!(debug_assertions) && std::env::var_os("CLIPPER_BAR_CAPTURABLE").is_some()) {
            exclude_from_capture(window);
        }
        cx.new(|cx| {
            cx.observe(&clipper, |_, _, cx| cx.notify()).detach();
            ControlBar { clipper, webcam, size: (w, h), alert_seen: false }
        })
    })
    .ok()
    .map(|(handle, _)| {
        // Kit's root paints the theme background; clear it so only the pill is visible. GPUI
        // already drew one frame inside `open_window`, black edge to edge: `clear_root` also
        // redraws, so that frame is replaced before it's shown. (Without the redraw it stayed
        // up until the clock's first tick, a black box behind the bar.)
        crate::selector::clear_root(handle, cx);
        handle
    })
}

pub fn close(handle: AnyWindowHandle, cx: &mut App) {
    let _ = handle.update(cx, |_, window, cx| {
        // Remembered only on the main display, where `open` puts it back.
        let main = cx.primary_display().map(|d| d.id());
        if main.is_some() && window.display(cx).map(|d| d.id()) == main {
            if let Ok(mut place) = PLACE.lock() {
                *place = Some(window.bounds().bottom_left());
            }
        }
        window.remove_window()
    });
}

/// Gives the bar's window a new size: its bottom-left corner stays put, unless that would run
/// it off its display.
fn fit_window(window: &mut Window, (w, h): (f32, f32), cx: &mut App) {
    let (Some(display), Some(main)) = (window.display(cx), cx.primary_display()) else { return };
    let (b, d) = (window.bounds(), display.bounds());
    // GPUI measures y from the top of the window's own display; frames are global.
    let bottom = b.bottom() + main.bounds().size.height - d.size.height;
    let x = b.left().min(d.right() - px(w)).max(d.left());
    let y = (bottom - px(h)).max(d.top());
    let f = |v: Pixels| f64::from(f32::from(v));
    crate::island::platform::platform().set_frame(window, crate::island::layout::Rect::new(f(x), f(y), w as f64, h as f64));
    // The window is busy with this very update, so it misses its own resize event.
    window.bounds_changed(cx);
}

impl Render for ControlBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.clipper.read(cx).bar_state();
        let live = !s.starting && !s.paused;
        if !s.cam_lost {
            self.alert_seen = false;
        }
        let alert = s.cam_lost && !self.alert_seen;
        let want = window_size(self.webcam, s.paused, alert);
        if want != self.size {
            self.size = want;
            window.defer(cx, move |window, cx| fit_window(window, want, cx));
        }

        // A steady orange dot with a glow while recording (no blinking), a hollow gray one
        // while paused or starting.
        let dot = div().size(px(18.)).mx(px(-4.)).flex_none().rounded_full().flex().items_center().justify_center().when(live, |d| d.bg(tk::alpha(tk::rec(), 0.25))).child(
            div().size(px(10.)).rounded_full().map(|d| if live { d.bg(rgb(tk::rec())) } else { d.border_2().border_color(rgb(tk::text_soft())) }),
        );
        let secs = if s.starting { 0 } else { s.secs };
        let time = div()
            .flex_none()
            .w(px(74.))
            .ml(px(tk::S1))
            .text_size(px(tk::T16))
            .font_weight(FontWeight::SEMIBOLD)
            .font_features(ui::tnum())
            .text_color(rgb(if live { tk::text() } else { tk::text_soft() }))
            .child(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60));

        let clipper = self.clipper.clone();
        let toggle_pause = move |_: &ClickEvent, _: &mut Window, cx: &mut App| clipper.update(cx, |c, cx| c.toggle_pause(cx));
        let pause = if s.paused {
            ui::primary_button("bar-pause").w(px(BTN + W_RESUME)).h(px(BTN)).px(px(0.)).icon(icons::play_solid()).label("Resume").tooltip(format!("Resume  {}", s.pause_key))
        } else {
            round("bar-pause", icons::pause(), Some(tk::raised()), tk::text(), cx).tooltip(format!("Pause  {}", s.pause_key))
        }
        .disabled(s.starting)
        .on_click(toggle_pause);

        let clipper = self.clipper.clone();
        // Orange while it's the next thing to press; gray while Resume is.
        let (fill, ink) = if s.paused { (tk::raised(), tk::text()) } else { (tk::accent(), tk::on_accent()) };
        let stop = round("bar-stop", icons::stop_solid().size(px(24.)), Some(fill), ink, cx)
            .tooltip(format!("Stop  {}", s.stop_key))
            .on_click(move |_: &ClickEvent, _, cx| clipper.update(cx, |c, cx| c.stop_recording(cx)));

        let clipper = self.clipper.clone();
        let mic_tip = if !s.has_audio {
            "No microphone"
        } else if s.muted {
            "Unmute microphone"
        } else {
            "Mute microphone"
        };
        let off = s.muted && s.has_audio;
        let mute = toggle("bar-mute", if s.muted { icons::mic_off() } else { icons::mic() }, off, cx)
            .tooltip(mic_tip)
            .disabled(!s.has_audio)
            .on_click(move |_: &ClickEvent, _, cx| clipper.update(cx, |c, cx| c.toggle_mute(cx)));

        let clipper = self.clipper.clone();
        let cam = self.webcam.then(|| {
            let tip = if !s.has_webcam {
                "No camera available"
            } else if s.webcam_on {
                "Turn webcam off"
            } else {
                "Turn webcam on"
            };
            toggle("bar-webcam", if s.webcam_on { icons::video() } else { icons::video_off() }, !s.webcam_on && s.has_webcam, cx)
                .tooltip(tip)
                .disabled(s.starting || !s.has_webcam)
                .on_click(move |_: &ClickEvent, _, cx| clipper.update(cx, |c, cx| c.toggle_webcam(cx)))
        });

        // The grip, the dot and the time drag the bar (the buttons never do: a drag started
        // there would swallow their click).
        let grip = icons::dots().size(px(22.)).flex_none().text_color(rgb(tk::text_faint()));
        let shell = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .rounded_full()
                .bg(rgb(tk::void()))
                .border_1()
                // Not the soft shadow: it would spill past this small window and be cut off.
                .shadow(ui::contact_shadow())
        };
        let bar = shell()
            .w(px(window_size(self.webcam, s.paused, false).0 - INSET * 2.))
            .h(px(H))
            .gap(px(tk::S1))
            .pl(px(tk::S2))
            .pr(px(tk::S2 - 1.0))
            .border_color(ui::hairline_strong())
            .child(
                div()
                    .id("bar-drag")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(tk::S1))
                    .cursor(CursorStyle::OpenHand)
                    .tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new("Drag to move").build(window, cx))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        cx.stop_propagation();
                        window.start_window_move();
                    })
                    .child(grip)
                    .child(dot)
                    .child(time),
            )
            .child(ui::vdivider(24.).mx(px(tk::S1)))
            .child(pause)
            .child(stop)
            .child(ui::vdivider(24.).mx(px(tk::S1)))
            .child(mute)
            .children(cam);
        // Non-blocking: the screen and the audio keep recording.
        let notice = alert.then(|| {
            shell()
                .id("cam-lost")
                .role(gpui_kit::Role::Alert)
                .h(px(ALERT.1))
                .gap(px(tk::S3))
                .pl(px(tk::S4))
                .pr(px(tk::S2 + 2.0))
                .border_color(rgb(tk::hero_chip()))
                .child(
                    div().size(px(28.)).flex_none().rounded_full().border(px(1.5)).border_color(rgb(tk::accent())).flex().items_center().justify_center().child(icons::alert().size(px(14.)).text_color(rgb(tk::accent()))),
                )
                .child(div().text_size(px(tk::T13)).whitespace_nowrap().child("Webcam disconnected. Still recording screen and audio."))
                .child(ui::small_button("cam-lost-ok", cx).label("OK").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.alert_seen = true;
                    cx.notify();
                })))
        });
        div()
            .size_full()
            .p(px(INSET))
            .flex()
            .flex_col()
            .items_start()
            .justify_end()
            .gap(px(ALERT_GAP))
            .text_color(rgb(tk::text()))
            .font_family(tk::font())
            .children(notice)
            .child(bar)
    }
}

/// A round button in the bar; without a fill it's bare until hovered.
fn round(id: &'static str, icon: Icon, fill: Option<u32>, ink: u32, cx: &App) -> Button {
    let c = |h: u32| -> gpui_kit::Hsla { rgb(h).into() };
    let hover = if fill == Some(tk::accent()) { tk::accent_soft() } else { tk::pressed() };
    let rest = fill.map_or(gpui_kit::transparent_black(), c);
    let v = ButtonCustomVariant::new(cx).color(rest).foreground(c(ink)).hover(c(hover)).active(c(hover));
    ui::sized(Button::new(id)).cursor_pointer().custom(v).bg(rest).rounded_full().size(px(BTN)).px(px(0.)).icon(icon)
}

/// A switch drawn as a round button: bare while on, on a brown disc while off (muted, camera
/// off), so what isn't recorded stands out.
fn toggle(id: &'static str, icon: Icon, off: bool, cx: &App) -> Button {
    let (fill, ink) = if off { (Some(tk::hero_chip()), tk::hero_chip_text()) } else { (None, tk::text()) };
    round(id, icon, fill, ink, cx)
}

// ---------- capture exclusion ----------

#[link(name = "objc")]
unsafe extern "C" {
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

/// Sets `NSWindowSharingNone` on the window, which removes it from screen captures.
fn exclude_from_capture(window: &Window) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    unsafe {
        let send_id: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_uint: extern "C" fn(*mut c_void, *mut c_void, usize) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let ns_window = send_id(h.ns_view.as_ptr(), sel_registerName(c"window".as_ptr()));
        if !ns_window.is_null() {
            send_uint(ns_window, sel_registerName(c"setSharingType:".as_ptr()), 0);
        }
    }
}

/// Makes the panel borderless (a titled panel gets an opaque system frame behind our
/// transparent content) and drops the system shadow; the pill draws its own.
fn make_borderless(window: &Window, appkit_origin: (f64, f64)) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    unsafe {
        let send_id: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_uint: extern "C" fn(*mut c_void, *mut c_void, usize) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_bool: extern "C" fn(*mut c_void, *mut c_void, bool) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let ns_window = send_id(h.ns_view.as_ptr(), sel_registerName(c"window".as_ptr()));
        if !ns_window.is_null() {
            // NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
            send_uint(ns_window, sel_registerName(c"setStyleMask:".as_ptr()), 1 << 7);
            send_bool(ns_window, sel_registerName(c"setHasShadow:".as_ptr()), false);
            // Re-place it: AppKit nudged the titled panel up at creation; a borderless one
            // can sit flush at the bottom (inside the strip the recorder crops away).
            #[repr(C)]
            struct NSPoint {
                x: f64,
                y: f64,
            }
            let send_point: extern "C" fn(*mut c_void, *mut c_void, NSPoint) =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let (x, y) = appkit_origin;
            send_point(ns_window, sel_registerName(c"setFrameOrigin:".as_ptr()), NSPoint { x, y });
        }
    }
}
