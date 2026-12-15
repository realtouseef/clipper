//! The Layout tab: output format (with the platforms each one suits and its exact size),
//! the webcam (on/off, device, mirror, live preview), and the webcam placement picker. Also
//! the webcam's handles on the preview: move it, resize it by a corner, drag a split's edge.

use crate::theme as tk;
use crate::knob::Knob;
use crate::layout::{self, CamFrame, Corner, Placement, Ratio, Res, Shape, Side};
use crate::timeline::Gesture;
use crate::{Clipper, Stage, grid, hex_color, color_hex, note, section, tip_owned};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::*;
use gpui_kit::{ClickEvent, CursorStyle, Div, FontWeight, MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, div, img, px, rgb};

/// Webcam border colors.
const BORDER_COLORS: [u32; 5] = tk::content::CAM_BORDER;

/// Corner handles of the floating webcam on the preview.
const HANDLE: f32 = 12.0;
/// Thickness of the grab strip on a split's edge, and the grip drawn in its middle.
const EDGE: f32 = 16.0;
const GRIP: (f32, f32) = (36.0, 6.0);
/// The hover group that shows the handles.
const CAM_GROUP: &str = "cam-handles";

impl Clipper {
    pub(crate) fn layout_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(section("Format", self.format_section(cx)))
            .child(section("Webcam", self.webcam_section(cx)))
            .child(section("Webcam layout", self.placement_section(cx)));
        if let Some(extra) = self.placement_settings(cx) {
            body = body.child(section("Webcam style", extra));
        }
        body.child(section(
            "Screen",
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.knob(Knob::ScreenZoom, "Screen zoom", cx))
                .child(note("Above 1× the camera follows the cursor even when the screen already fits the frame.")),
        ))
    }

    fn set_layout(&mut self, f: impl FnOnce(&mut crate::layout::Layout), cx: &mut Context<Self>) {
        f(&mut self.layout);
        self.recompute();
        cx.notify();
    }

    /// Two format cards (9:16 and 16:9) with the platforms they suit and the exact output
    /// size at the bottom, then the resolution.
    pub(crate) fn format_section(&self, cx: &mut Context<Self>) -> Div {
        let res = self.layout.res;
        let cards = Ratio::ALL.map(|ratio| {
            let selected = self.layout.ratio == ratio;
            let (w, h) = crate::layout::canvas(ratio, res);
            // A little frame in the format's shape.
            let (fw, fh) = if ratio == Ratio::Portrait { (14.0, 24.0) } else { (26.0, 15.0) };
            div()
                .id(("ratio", ratio as usize))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded(px(tk::R_CONTROL))
                .border_1()
                .when(selected, |d| d.bg(tk::violet_wash()).border_color(rgb(tk::violet())))
                .when(!selected, |d| d.bg(rgb(tk::card())).border_color(rgb(tk::line())).hover(|s| s.bg(rgb(tk::raised()))))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_layout(|l| l.set_ratio(ratio), cx)))
                .child(
                    div()
                        .h(px(26.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(fw))
                                .h(px(fh))
                                .rounded(px(4.))
                                .border_2()
                                .border_color(rgb(if selected { tk::selected() } else { tk::text_soft() })),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(div().text_size(px(tk::T13)).font_weight(FontWeight::SEMIBOLD).child(ratio.title()))
                                .child(div().text_size(px(tk::T11)).text_color(rgb(tk::text_soft())).child(ratio.label())),
                        ),
                )
                .tooltip(tip_owned(format!("For {}", ratio.platforms())))
                .child(div().mt_auto().pt_1().border_t_1().border_color(rgb(tk::line())).text_size(px(tk::T11)).font_weight(FontWeight::BOLD).text_color(
                    rgb(if selected { tk::violet_soft() } else { tk::text() }),
                ).child(format!("{w} × {h}")))
        });
        let resolution = crate::ui::segmented(
            "res",
            Res::ALL
                .map(|r| {
                    let on: crate::ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_layout(|l| l.res = r, cx)));
                    (r.label().into(), r == res, on)
                })
                .into_iter()
                .collect(),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().grid().grid_cols(2).gap_2().children(cards))
            .child(resolution)
    }

    pub(crate) fn webcam_section(&self, cx: &mut Context<Self>) -> Div {
        let idle = matches!(self.stage, Stage::Idle);
        let on = self.webcam.enabled;
        let toggle = Switch::new("webcam-on").cursor_pointer().large()
            .checked(on)
            .disabled(!idle)
            .on_click(cx.listener(|this, v: &bool, _, cx| {
                this.webcam.enabled = *v;
                this.restart_live();
                if *v && this.layout.placement == Placement::None {
                    this.layout.placement = Placement::FALLBACK;
                }
                this.recompute();
                cx.notify();
            }));
        let mirror = Switch::new("webcam-mirror").cursor_pointer().large()
            .checked(self.webcam.mirror)
            .label("Mirror")
            .on_click(cx.listener(|this, v: &bool, _, cx| {
                this.webcam.mirror = *v;
                this.live_mirror.store(*v, std::sync::atomic::Ordering::Relaxed);
                this.load_cam_frames(cx);
                cx.notify();
            }));
        // A tiny round live preview next to the device picker.
        let preview = div()
            .size(px(56.))
            .flex_none()
            .rounded_full()
            .bg(rgb(tk::surface()))
            .border_1()
            .border_color(rgb(tk::line()))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(tk::T11))
            .text_color(rgb(tk::text_soft()))
            .map(|d| match &self.live_frame {
                Some(frame) => d.child(img(frame.clone()).size_full().object_fit(ObjectFit::Cover).rounded_full()),
                None => d.child(crate::editor::icons::camera().size(px(tk::ICON)).text_color(rgb(tk::text_soft()))),
            });
        let devices_note = if self.cam_devices.is_empty() { Some("No camera found.") } else { None };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(tk::T13)).font_weight(FontWeight::MEDIUM).child("Record webcam"))
                    .child(toggle),
            )
            .when(on, |d| {
                d.child(div().flex().items_center().gap_3().when(idle, |d| d.child(preview)).child(div().flex_1().min_w_0().child(self.cam_select.clone())))
                    .child(mirror)
                    .when(idle && self.live.failed() && self.live_frame.is_none(), |d| d.child(note("Camera unavailable")))
            })
            .when_some(devices_note.filter(|_| on), |d, n| d.child(note(n)))
            .when_some(self.cam_notice.clone(), |d, n| d.child(note(&n)))
            .when(!on && self.recording.as_ref().is_none_or(|r| r.webcam.is_none()), |d| {
                d.child(note("Recorded as its own track, so you can change the layout after recording."))
            })
    }

    /// Thumbnail tiles of every placement valid for the current ratio.
    pub(crate) fn placement_section(&self, cx: &mut Context<Self>) -> Div {
        let ratio = self.layout.ratio;
        let current = self.layout.placement.for_ratio(ratio);
        let (tw, th) = if ratio == Ratio::Portrait { (30.0, 54.0) } else { (54.0, 30.0) };
        let tiles = Placement::options(ratio).into_iter().enumerate().map(|(i, p)| {
            let selected = p == current;
            div()
                .id(("placement", i))
                .h(px(70.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(rgb(tk::card()))
                .border_2()
                .border_color(rgb(if selected { tk::violet() } else { tk::card() }))
                .cursor_pointer()
                .when(!selected, |d| d.hover(|s| s.bg(rgb(tk::raised()))))
                .tooltip(tip_owned(p.label()))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    // A placement tile puts the webcam back in that corner.
                    this.set_layout(
                        |l| {
                            l.placement = p;
                            l.cam_pos = None;
                        },
                        cx,
                    );
                }))
                .child(thumb(p, tw, th, selected, &self.layout))
        });
        let has = self.has_webcam();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(grid(4).children(tiles))
            .child(note(&match current {
                _ if !has => "Turn on the webcam to see it in the layout.".to_string(),
                Placement::Split(_) => format!("{}, the screen gets the rest", current.label()),
                p => p.label(),
            }))
    }

    /// The camera picture's size: recorded, live, or the size the camera is asked for.
    fn cam_source(&self) -> (u32, u32) {
        if let Some(track) = self.recording.as_ref().and_then(|r| r.webcam.as_ref()) {
            return (track.width, track.height);
        }
        self.live_frame.as_ref().map_or(crate::webcam::CAPTURE, |f| {
            let s = f.size(0);
            (i32::from(s.width).max(2) as u32, i32::from(s.height).max(2) as u32)
        })
    }

    /// Which part of the picture shows, along the axis that's cropped (none when the whole
    /// picture fits the frame).
    fn focus_knob(&self, cx: &mut Context<Self>) -> Option<gpui_kit::Stateful<Div>> {
        let src = self.cam_source();
        let (w, h, _, _) = self.layout.frame(&self.style, true).cam?.crop(src);
        let cropped = src.0.saturating_sub(w) >= 8 || src.1.saturating_sub(h) >= 8;
        cropped.then(|| self.knob(Knob::CamFocus, "Framing", cx))
    }

    /// Size, shape, framing, margin and border for a floating webcam; share, framing and swap
    /// for a split.
    pub(crate) fn placement_settings(&self, cx: &mut Context<Self>) -> Option<Div> {
        match self.layout.placement.for_ratio(self.layout.ratio) {
            Placement::None => None,
            Placement::Float(shape, _) => {
                let shapes = (shape == Shape::Card).then(|| {
                    let now = self.layout.cam_aspect;
                    crate::ui::segmented(
                        "cam-shape",
                        layout::CARD_SHAPES
                            .map(|(name, aspect)| {
                                let on: crate::ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_layout(|l| l.cam_aspect = aspect, cx)));
                                (name.into(), (now - aspect).abs() < 0.02, on)
                            })
                            .into_iter()
                            .collect(),
                    )
                });
                let colors = div().flex().gap_2().children(BORDER_COLORS.iter().enumerate().map(|(i, &v)| {
                    let selected = color_hex(self.layout.cam_border_color) == v;
                    div()
                        .id(("cam-border", i))
                        .size(px(28.))
                        .p(px(2.))
                        .rounded(px(9.))
                        .border_2()
                        .border_color(rgb(if selected { tk::violet() } else { tk::surface() }))
                        .cursor_pointer()
                        .child(div().size_full().rounded(px(6.)).border_1().border_color(rgb(tk::pressed())).bg(rgb(v)))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.layout.cam_border_color = hex_color(v);
                            cx.notify();
                        }))
                }));
                let shadow = Switch::new("cam-shadow").cursor_pointer().large()
                    .checked(self.layout.cam_shadow)
                    .label("Shadow")
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.layout.cam_shadow = *v;
                        cx.notify();
                    }));
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .children(shapes)
                        .child(self.knob(Knob::CamSize, "Size", cx))
                        .child(note("Or drag a corner of the webcam on the preview."))
                        .children(self.focus_knob(cx))
                        .child(self.knob(Knob::CamMargin, "Margin", cx))
                        .child(self.knob(Knob::CamBorder, "Border", cx))
                        .child(div().flex().items_center().justify_between().child(div().text_size(px(tk::T13)).child("Border color")).child(colors))
                        .child(shadow),
                )
            }
            Placement::Split(_) => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.knob(Knob::Split, "Webcam size", cx))
                    .child(note("Or drag the edge between the webcam and the screen on the preview."))
                    .children(self.focus_knob(cx))
                    .child(
                        crate::ui::secondary_button("swap-sides")
                            .label("Swap sides")
                            .w_full()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.set_layout(|l| l.placement = l.placement.swapped(), cx);
                            })),
                    ),
            ),
        }
    }
}

/// The webcam's handles on the preview, shown while the pointer is over it.
impl Clipper {
    /// A window point in output px on the preview.
    pub(crate) fn canvas_point(&self, pos: Point<Pixels>) -> Option<(f32, f32)> {
        let b = self.preview_bounds.get();
        let k = f32::from(b.size.width) / self.layout.canvas().0.max(1) as f32;
        let at = |v: Pixels, o: Pixels| (f32::from(v) - f32::from(o)) / k;
        (k > 0.0).then(|| (at(pos.x, b.origin.x), at(pos.y, b.origin.y)))
    }

    /// A window point along the axis the layout splits, in output px.
    pub(crate) fn split_point(&self, pos: Point<Pixels>) -> Option<f32> {
        let (side, _) = self.layout.split_edge()?;
        let (x, y) = self.canvas_point(pos)?;
        Some(if side.stacked() { y } else { x })
    }

    /// Handles for the webcam at `cam` (`k`: logical px per output px), before recording and
    /// while editing.
    pub(crate) fn cam_handles(&self, cam: Option<CamFrame>, k: f32, cx: &mut Context<Self>) -> Option<Div> {
        let cam = cam.filter(|_| matches!(self.stage, Stage::Idle | Stage::Review))?;
        if cam.floating { Some(self.float_handles(cam, k, cx)) } else { self.split_handle(k, cx) }
    }

    /// Drag the webcam to move it, a corner to resize it.
    fn float_handles(&self, cam: CamFrame, k: f32, cx: &mut Context<Self>) -> Div {
        let r = cam.rect;
        let (x0, y0, x1, y1) = (r.x as f32, r.y as f32, (r.x + r.w) as f32, (r.y + r.h) as f32);
        let (w, h, radius) = (r.w as f32 * k, r.h as f32 * k, cam.radius as f32 * k);
        let moving = matches!(self.gesture, Gesture::Cam { .. });
        let sizing = matches!(self.gesture, Gesture::CamSize { .. });
        let body = div()
            .id("cam-handle")
            .absolute()
            .left(px(HANDLE / 2.0))
            .top(px(HANDLE / 2.0))
            .w(px(w))
            .h(px(h))
            .rounded(px(radius))
            .border_2()
            .border_color(if moving || sizing { tk::alpha(tk::WHITE, 0.7) } else { gpui_kit::transparent_black() })
            .group_hover(CAM_GROUP, |s| s.border_color(tk::alpha(tk::WHITE, 0.7)))
            .cursor(if moving { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .tooltip(tip_owned("Drag to move, or a corner to resize".into()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let Some((x, y)) = this.canvas_point(ev.position) else { return };
                    this.gesture = Gesture::Cam { grab: (x - (x0 + x1) / 2.0, y - (y0 + y1) / 2.0) };
                    cx.notify();
                }),
            );
        // On the outline itself, which a rounded corner pulls in from the rect's corner.
        let inset = radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        let grips = Corner::ALL.into_iter().enumerate().map(|(i, grip)| {
            let (right, bottom) = (grip.is_right(), grip.is_bottom());
            let corner = (if right { x1 } else { x0 }, if bottom { y1 } else { y0 });
            let fixed = (if right { x0 } else { x1 }, if bottom { y0 } else { y1 });
            div()
                .id(("cam-grip", i))
                .absolute()
                .left(px(if right { w - inset } else { inset }))
                .top(px(if bottom { h - inset } else { inset }))
                .size(px(HANDLE))
                .rounded_full()
                .bg(rgb(tk::WHITE))
                .border_2()
                .border_color(rgb(tk::SELECTION))
                .opacity(if sizing { 1.0 } else { 0.0 })
                .group_hover(CAM_GROUP, |s| s.opacity(1.0))
                .cursor(if right == bottom { CursorStyle::ResizeUpLeftDownRight } else { CursorStyle::ResizeUpRightDownLeft })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let Some((x, y)) = this.canvas_point(ev.position) else { return };
                        this.gesture = Gesture::CamSize { grip, fixed, grab: (x - corner.0, y - corner.1) };
                        cx.notify();
                    }),
                )
        });
        // Room around the webcam for the handles, so they don't vanish under the pointer.
        div()
            .group(CAM_GROUP)
            .absolute()
            .left(px(x0 * k - HANDLE / 2.0))
            .top(px(y0 * k - HANDLE / 2.0))
            .w(px(w + HANDLE))
            .h(px(h + HANDLE))
            .child(body)
            .children(grips)
    }

    /// Drag the edge between a split webcam and the screen to share the frame differently.
    fn split_handle(&self, k: f32, cx: &mut Context<Self>) -> Option<Div> {
        let (side, edge) = self.layout.split_edge()?;
        let (cw, ch) = self.layout.canvas();
        let (cw, ch, at) = (cw as f32 * k, ch as f32 * k, edge * k);
        let dragging = matches!(self.gesture, Gesture::Split { .. });
        let stacked = side.stacked();
        let grip = div()
            .map(|d| if stacked { d.w(px(GRIP.0)).h(px(GRIP.1)) } else { d.w(px(GRIP.1)).h(px(GRIP.0)) })
            .rounded_full()
            .bg(rgb(tk::WHITE))
            .border_1()
            .border_color(rgb(tk::SELECTION))
            .opacity(if dragging { 1.0 } else { 0.0 })
            .group_hover(CAM_GROUP, |s| s.opacity(1.0));
        let strip = div()
            .id("split-handle")
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .cursor(if stacked { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight })
            .tooltip(tip_owned("Drag to resize the webcam".into()))
            .child(grip)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let Some(p) = this.split_point(ev.position) else { return };
                    this.gesture = Gesture::Split { grab: p - edge };
                    cx.notify();
                }),
            );
        // Over the webcam's side plus the strip: hovering the webcam shows the grip.
        let half = EDGE / 2.0;
        let area = div().group(CAM_GROUP).absolute();
        Some(match side {
            Side::Top => area.left_0().top_0().w(px(cw)).h(px(at + half)).child(strip.left_0().bottom_0().w(px(cw)).h(px(EDGE))),
            Side::Bottom => area.left_0().top(px(at - half)).w(px(cw)).h(px(ch - at + half)).child(strip.left_0().top_0().w(px(cw)).h(px(EDGE))),
            Side::Left => area.left_0().top_0().w(px(at + half)).h(px(ch)).child(strip.top_0().right_0().w(px(EDGE)).h(px(ch))),
            Side::Right => area.left(px(at - half)).top_0().w(px(cw - at + half)).h(px(ch)).child(strip.top_0().left_0().w(px(EDGE)).h(px(ch))),
        })
    }
}

/// A mini canvas showing where the webcam goes in `layout`.
fn thumb(p: Placement, w: f32, h: f32, selected: bool, layout: &layout::Layout) -> Div {
    let split = layout.split;
    let accent = rgb(if selected { tk::selected() } else { tk::text_soft() });
    let screen = rgb(tk::pressed());
    let canvas = div().relative().w(px(w)).h(px(h)).rounded(px(5.)).bg(rgb(tk::surface())).border_1().border_color(rgb(tk::line()));
    let pad = 3.0;
    match p {
        Placement::None => canvas.child(
            div().absolute().left(px(pad)).top(px(pad)).w(px(w - 2.0 * pad)).h(px(h - 2.0 * pad)).rounded(px(3.)).bg(screen),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(div().w(px(w.min(h) * 0.7)).h(px(2.)).bg(accent).rounded_full()),
        ),
        Placement::Float(shape, corner) => {
            let d = w.min(h) * 0.38;
            // A card in its own shape, grown a little so a narrow one still reads.
            let a = if shape == Shape::Card { layout.cam_aspect } else { 1.0 };
            let (dw, dh) = (d / a.sqrt(), d * a.sqrt());
            let m = 3.0;
            let x = if corner.is_right() { w - m - dw - 2.0 } else { m };
            let y = if corner.is_bottom() { h - m - dh - 2.0 } else { m };
            canvas
                .child(div().absolute().left(px(pad)).top(px(pad)).w(px(w - 2.0 * pad)).h(px(h - 2.0 * pad)).rounded(px(3.)).bg(screen))
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(dw))
                        .h(px(dh))
                        .bg(accent)
                        .border_1()
                        .border_color(rgb(tk::on_selected()))
                        .map(|d2| if shape == Shape::Circle { d2.rounded_full() } else { d2.rounded(px(d * 0.25)) }),
                )
        }
        Placement::Split(side) => {
            let vertical = side.stacked();
            let inner = (w - 2.0 * pad, h - 2.0 * pad);
            let (cam_len, screen_len) = if vertical {
                let a = (inner.1 - 2.0) * split;
                (a, inner.1 - 2.0 - a)
            } else {
                let a = (inner.0 - 2.0) * split;
                (a, inner.0 - 2.0 - a)
            };
            let cam_first = matches!(side, Side::Top | Side::Left);
            let block = |len: f32, color| {
                let d = div().rounded(px(3.)).bg(color);
                if vertical { d.w_full().h(px(len)) } else { d.h_full().w(px(len)) }
            };
            let (a, b) = if cam_first {
                (block(cam_len, accent), block(screen_len, screen))
            } else {
                (block(screen_len, screen), block(cam_len, accent))
            };
            canvas.child(
                div()
                    .absolute()
                    .left(px(pad))
                    .top(px(pad))
                    .w(px(inner.0))
                    .h(px(inner.1))
                    .flex()
                    .when(vertical, |d| d.flex_col())
                    .gap(px(2.))
                    .child(a)
                    .child(b),
            )
        }
    }
}
