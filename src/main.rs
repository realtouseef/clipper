mod art;
mod audio;
mod backgrounds;
mod bgremove;
mod bg_picker;
mod blur_panel;
mod credits;
mod cam_bubble;
mod camera;
mod captions;
mod captions_panel;
mod canvas_preview;
mod children;
mod composite;
mod clicks;
mod clock;
mod control_bar;
mod dropdown;
mod cutting;
mod editing;
mod editor;
mod edit_page;
mod cursor;
mod export;
mod export_page;
mod formats;
mod frames;
mod gpu;
mod home;
mod hotkeys;
mod imaging;
mod island;
mod knob;
mod layout;
mod layout_panel;
mod mascot;
mod memory;
mod menubar;
mod models;
mod mic_settings;
mod motion;
mod nav;
mod permissions;
mod pulse;
mod recorder;
mod redact;
mod reel;
mod region;
mod screenshot;
mod selector;
mod shots_panel;
mod style;
mod studio;
mod teleprompter;
mod teleprompter_panel;
mod theme;
mod timeline;
mod tools;
mod ui;
mod updater;
mod updates_panel;
mod video;
mod webcam;
mod welcome;
mod zoom;

use crate::theme as tk;
use camera::{CameraPath, FollowConfig};
use zoom::{ZoomMotion, ZoomRegion};
use canvas_preview::{ArtPixels, CamShow, CanvasArt};
use layout::Layout;
#[cfg(test)]
use layout::Res;
use knob::{Knob, KnobBounds};
use style::{Color, Style};
use control_bar::BarState;
use gpui::PathPromptOptions;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyWindowHandle, App, Bounds, ClickEvent, Div, FocusHandle, FontWeight, MouseButton, Pixels,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, div, point, px, rgb, size,
};
use std::cell::Cell;
use std::rc::Rc;
use mic_settings::MicSettings;
use recorder::{Recorder, Recording};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
#[cfg(test)]
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOCATOR: memory::Pages = memory::Pages;

/// The app's name, as people see it.
pub const APP_NAME: &str = "Clipper";

/// How long opening a recording waits for its first picture (it takes a few hundredths of a second).
const FIRST_PICTURE: Duration = Duration::from_millis(400);

/// The app's top-level lifecycle (see docs/state-machines.md for every machine).
///
/// Transitions:
/// - Idle → Starting (Record) → Recording (capture up) → Processing (Stop) → Review
/// - Starting → Idle (cancelled before capture started)
/// - Starting / Recording / Processing → Error (capture or processing failed)
/// - Review → Exporting (Export) → Review (done, failed or cancelled)
/// - Review / Error → Idle (new recording, discard)
///
/// Invariants (checked in debug builds by `Clipper::stage_violations`):
/// - `Recording` has a `recorder`.
/// - `Review` and `Exporting` have a `recording` and its `preview`.
/// - `Exporting` exactly while `export.run` is some.
/// - Timeline gestures (scrub, zoom, trim) only happen in `Review`.
enum Stage {
    Idle,
    /// Main window is minimizing and ffmpeg is spinning up.
    Starting,
    Recording,
    /// Recording stopped; joining segments, building the preview.
    Processing,
    /// Editing the finished recording.
    Review,
    /// An export runs (the preview still plays).
    Exporting,
    Error(String),
}

/// Which page the main window shows while no recording is open (`Stage::Idle`). Every other
/// stage is the editor. (The sidebar's "Screenshots" is the Library with its filter set.)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    /// The first-launch page (no sidebar: it leads to the rest).
    Welcome(welcome::Welcome),
    Library,
    /// The recording setup.
    Studio,
    /// The Image tools.
    Tools,
    Teleprompter,
}

/// What the column on the right shows (the recording setup and the editor).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    /// The page's own cards: the layout at a glance, or the transcript. The rest open from
    /// there and lead back to it.
    Overview,
    /// Background and frame.
    Scene,
    /// Output format and webcam layout.
    Layout,
    /// Zoom regions and camera follow.
    Zoom,
    /// Blur, pixelate or solid boxes over sensitive parts (editor only).
    Blur,
    Captions,
    /// Source, audio, frame rate, save folder, screenshots and shortcuts.
    Output,
}

impl Panel {
    #[cfg(debug_assertions)]
    const ALL: [Panel; 7] = [Panel::Overview, Panel::Scene, Panel::Layout, Panel::Zoom, Panel::Blur, Panel::Captions, Panel::Output];

    fn label(self) -> &'static str {
        match self {
            Panel::Overview => "Overview",
            Panel::Layout => "Webcam",
            Panel::Scene => "Scene",
            Panel::Captions => "Captions",
            Panel::Zoom => "Zoom",
            Panel::Blur => "Blur",
            Panel::Output => "Recording settings",
        }
    }
}

struct Clipper {
    stage: Stage,
    /// The page shown while `Idle`.
    screen: Screen,
    /// The page the keyboard was last handed to (see `focus_page`).
    focused_page: Option<(Screen, bool, bool)>,
    /// The start screen.
    library: gpui_kit::Entity<home::Library>,
    /// The Image tools page.
    tools: gpui_kit::Entity<tools::Tools>,
    /// "Discard changes" asked; the confirm dialog is up.
    confirm_discard: bool,
    /// The "…" menu or the shortcuts popover in the header, or the Settings card.
    header_menu: HeaderMenu,
    /// The keyboard's place while the Settings card is open.
    settings_focus: FocusHandle,
    /// Automatic updates (see `updates_panel.rs`).
    updates: updater::Updater,
    /// The project name in the header (the recording's folder name; renaming moves it).
    name_input: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    /// A name to put in `name_input` on the next render (setting it needs the window).
    name_sync: Option<String>,
    recorder: Option<Recorder>,
    recording: Option<Arc<Recording>>,
    path: Option<CameraPath>,
    settings: Settings,
    /// Background, frame and cursor look, shared by the preview and the export.
    style: Style,
    /// Output ratio, resolution and webcam placement.
    layout: Layout,
    /// Webcam on/off, device and mirror.
    webcam: webcam::Settings,
    cam_devices: Vec<String>,
    cam_select: gpui_kit::Entity<dropdown::Dropdown>,
    /// Live camera feed while idle with the webcam on (or that it failed to open), and
    /// its newest frame.
    live: webcam::LivePreview,
    /// The live webcam bubble while recording.
    bubble: Option<AnyWindowHandle>,
    preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    live_frame: Option<Arc<gpui_kit::RenderImage>>,
    live_mirror: Arc<std::sync::atomic::AtomicBool>,
    /// GPU images to free on the next render.
    stale_images: Vec<Arc<gpui_kit::RenderImage>>,
    /// Auto captions: settings, style, the transcript, and the model download / transcription
    /// running in the background.
    cap: captions_panel::CaptionSettings,
    /// What's on disk of `cap` (saved when they differ).
    cap_saved: captions_panel::SavedCaptions,
    cap_style: captions::render::CaptionStyle,
    captions: Option<captions::Captions>,
    download: Option<models::Download>,
    stt: Option<captions::transcribe::Job>,
    cap_error: Option<String>,
    /// The caption being typed in, in the transcript.
    cap_edit: Option<captions_panel::CaptionEdit>,
    /// Where the transcript is scrolled to, following the clip.
    cap_scroll: edit_page::TranscriptScroll,
    /// Rendered caption for the preview and the inputs it was made from.
    cap_art: Option<(String, Arc<gpui_kit::RenderImage>, (f32, f32, f32, f32))>,
    cap_dropdowns: captions_panel::CaptionDropdowns,
    /// Export dialog (formats, estimates, the running export) and its options.
    export: export_page::Export,
    export_opts: formats::Options,
    /// The export's file name, if the user types one (blank: `clip_<date-time>`).
    export_name: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    /// The export dialog's own focus scope: while it's open the keyboard stays inside it.
    export_focus: FocusHandle,
    /// Clicks of the current recording (for the preview's ripples).
    clicks: Vec<clicks::Click>,
    /// Record a region of a display instead of the whole display, and that region.
    use_region: bool,
    region: Option<region::Region>,
    /// The region selector overlay window, while open.
    selector: Option<AnyWindowHandle>,
    /// Thin border around the region while recording (never captured).
    region_border: Option<AnyWindowHandle>,
    /// The last export of this recording; the editor stays open for changes and re-exports.
    saved: Option<PathBuf>,
    /// Non-blocking webcam message (lost mid-recording, didn't start).
    cam_notice: Option<String>,
    /// Track bounds of the settings sliders and the one being dragged.
    knob_bounds: KnobBounds,
    /// Background picker thumbnails.
    /// This moment's animated background frame and corner patches: (background key, frame
    /// time in 1/60 s, frame, patches).
    anim_frame: Option<(u64, i64, Arc<gpui_kit::RenderImage>, Vec<(Arc<gpui_kit::RenderImage>, (f32, f32, f32, f32))>)>,
    /// Clock for animated backgrounds before there is a recording (its timeline drives them after).
    idle_clock: Instant,
    watch_scan: Instant,
    /// The shared background picker (Scene tab).
    bg_picker: gpui_kit::Entity<bg_picker::BgPicker>,
    /// Thumbnail of the user's own background photo.
    /// Cached preview layers and the inputs they were built from.
    art: Option<(String, CanvasArt)>,
    /// Background render of new preview layers; at most one runs at a time.
    art_job: Option<Task<()>>,
    /// Plays the recording's mic track.
    player: audio::Player,
    /// Restart preview audio at the playhead on the next tick (after a seek or loop).
    audio_restart: bool,
    /// A drawing of an app window, shown in the clip area before there is footage.
    empty_frame: Arc<gpui_kit::RenderImage>,
    out_dir: PathBuf,
    /// Zoom regions on the clip timeline, sorted and non-overlapping.
    zooms: Vec<ZoomRegion>,
    motion: ZoomMotion,
    /// Index into `zooms` of the region being edited.
    selected: Option<usize>,
    /// Suggest zooms from the clicks when a recording finishes.
    auto_zoom: bool,
    /// Result of the last "Suggest zooms".
    suggest_note: Option<String>,
    /// Boxes that hide sensitive parts of the screen (blur, pixelate, solid), in the order
    /// they were added; saved next to the recording. `blur_sel` is the one being edited.
    blurs: Vec<redact::Redaction>,
    blur_sel: Option<usize>,
    /// Preview looks of the blur and pixelate boxes on screen and what each was made from.
    blur_art: Vec<(blur_panel::BlurKey, Arc<gpui_kit::RenderImage>)>,
    /// The edit (kept segments of the raw recording), its undo history, and the selected
    /// segment on the timeline.
    edit: editing::EditList,
    edit_history: editing::History,
    edit_sel: Option<usize>,
    /// Derived from the edit for the preview: captions and click ripples on the output
    /// timeline. And the waveform (peaks per 1/100 s of raw time), once it's been read.
    edited_caps: Option<captions::Captions>,
    edited_clicks: Vec<(clicks::Click, f64)>,
    waveform: Option<Arc<Vec<f32>>>,
    /// Timeline zoom (1 = the whole clip fits) and horizontal scroll (px).
    tl_zoom: f32,
    tl_scroll: f32,
    /// The timeline shows only its toolbar.
    tl_collapsed: bool,
    /// The column on the right is hidden (the preview takes the room).
    panel_hidden: bool,
    /// The open recording's pictures and sound.
    reel: Option<reel::Reel>,
    /// A recording being opened from the Library, which stays on screen for that moment.
    opening: Option<Task<()>>,
    /// What the recording bar last showed.
    bar_shown: Option<BarState>,
    /// Preview playback position in raw recording time (always inside a kept segment), and
    /// whether it advances.
    playhead: f64,
    playing: bool,
    last_tick: Instant,
    /// How long the main loop sleeps now.
    beat: Duration,
    panel: Panel,
    /// The pointer gesture in progress (timeline scrub, zoom/trim drag, webcam drag, slider).
    gesture: timeline::Gesture,
    /// Window bounds of the focus picker, from the last paint.
    picker_bounds: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    /// Mic mute for the current/next recording (toggled from the control bar).
    muted: bool,
    /// Mic on/off + device picker + level meter (the Audio settings section).
    mic: gpui_kit::Entity<MicSettings>,
    main_window: AnyWindowHandle,
    bar: Option<AnyWindowHandle>,
    hotkey_config: hotkeys::Config,
    hotkeys: Option<hotkeys::Registration>,
    /// Screenshot settings, a capture in progress, the always-on hotkey and recent shots.
    shot: screenshot::Settings,
    shot_busy: bool,
    /// Why an image couldn't be opened for editing.
    shot_error: Option<String>,
    /// Watches for macOS's own screenshots (⌘⇧3/4/5).
    system_shots: Option<screenshot::watch::Watcher>,
    system_poll: Instant,
    shot_hotkey: Option<hotkeys::Registration>,
    /// Teleprompter scripts and settings, and what's on disk (saved when they differ).
    prompter: teleprompter::Store,
    prompter_saved: teleprompter::Store,
    /// The teleprompter is used for this session's recordings. Off at every launch, so a
    /// script saved long ago never pops up uninvited; switched on from its card.
    prompter_on: bool,
    /// Bumped when the active script's text changes (the island re-lays it out).
    prompter_rev: u64,
    /// The recording island (while recording, or the settings preview) and the preview's
    /// hotkeys.
    island: Option<(AnyWindowHandle, gpui_kit::Entity<island::view::Island>)>,
    preview_keys: Option<hotkeys::Registration>,
    /// The script editor and name field in Settings, and a script to load into them on the
    /// next render (setting a value needs the window).
    script_input: gpui_kit::Entity<gpui_kit::component::input::TextareaState>,
    script_name: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    script_sync: bool,

    _ticker: Task<()>,
    _job: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// What's open over the main window: from the editor's header, or the sidebar's gear.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeaderMenu {
    None,
    More,
    Shortcuts,
    /// The Settings card by the sidebar, on any page.
    Settings,
}

/// Values behind the settings panel (sliders write here; preview, camera and export read).
#[derive(Clone, Copy)]
struct Settings {
    /// Index into `displays()`.
    display: usize,
    /// Camera deadzone margin, fraction of crop width.
    deadzone: f64,
    /// Camera settling time in seconds.
    smoothing: f64,
    fps: u32,
}

impl Default for Settings {
    fn default() -> Self {
        let follow = FollowConfig::default();
        Self {
            display: 0,
            deadzone: follow.margin,
            smoothing: follow.settle,
            fps: 30,
        }
    }
}

impl Settings {
    fn follow(&self) -> FollowConfig {
        FollowConfig { margin: self.deadzone, settle: self.smoothing }
    }
}

const FPS_CHOICES: [u32; 2] = [30, 60];


/// A short key for a background (part of the cached canvas layers' key).
fn bg_key(bg: &backgrounds::Background) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(bg).unwrap_or_default().hash(&mut h);
    h.finish()
}

fn color_hex(c: Color) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

fn hex_color(v: u32) -> Color {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// Active displays as (label, width × height in points).
fn displays() -> Vec<(String, String)> {
    (0..8)
        .map_while(cursor::display_bounds)
        .enumerate()
        .map(|(i, (_, _, w, h))| {
            let name = if i == 0 { "Main display".to_string() } else { format!("Display {}", i + 1) };
            (name, format!("{w:.0} × {h:.0}"))
        })
        .collect()
}

impl Clipper {
    fn new(main_window: AnyWindowHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // One loop drives the timer, preview playback and export progress (see `pulse`).
        let ticker = cx.spawn(async move |this, cx| {
            let mut beat = pulse::CALM;
            loop {
                pulse::sleep(cx.background_executor().timer(beat)).await;
                match this.update(cx, |this, cx| {
                    this.tick(cx);
                    this.beat = this.next_beat();
                    this.beat
                }) {
                    Ok(next) => beat = next,
                    Err(_) => break,
                }
            }
        });
        let settings = Settings::default();
        let style = Style::default();
        let motion = ZoomMotion::default();
        let mut subs = Vec::new();
        // The level meter is drawn on the recording setup too.
        let mic = cx.new(|cx| MicSettings::new(window, cx));
        subs.push(cx.observe(&mic, |this, _, cx| {
            if matches!(this.stage, Stage::Idle) && this.screen == Screen::Studio {
                cx.notify();
            }
        }));
        let cap = captions_panel::CaptionSettings::load();
        let cap_dropdowns = captions_panel::CaptionDropdowns::new(&cap, cx, &mut subs);
        let bg_picker = bg_picker::new_picker(style.bg.clone(), true, None, window, cx);
        subs.push(cx.subscribe(&bg_picker, |this, _, ev: &bg_picker::PickerEvent, cx| {
            if let bg_picker::PickerEvent::Changed(bg) = ev {
                this.style.bg = bg.clone();
                cx.notify();
            }
        }));
        // macOS light/dark switched: follow it when the appearance is Auto.
        subs.push(cx.observe_window_appearance(window, |_, _, cx| theme::system_changed(cx)));
        let cam_select = cx.new(|_| dropdown::Dropdown::new("webcam-device", "Camera"));
        subs.push(cx.subscribe(&cam_select, |this, _, ev: &dropdown::DropdownEvent, cx| {
            let dropdown::DropdownEvent::Select(i) = ev;
            if let Some(name) = this.cam_devices.get(*i) {
                this.webcam.device = Some(name.clone());
                this.restart_live();
                cx.notify();
            }
        }));
        cx.spawn_in(window, async move |this, cx| {
            let devices = cx.background_executor().spawn(async { webcam::backend().devices() }).await;
            let _ = this.update(cx, |this, cx| this.set_cam_devices(devices, cx));
        })
        .detach();
        let weak = cx.weak_entity();
        let hotkey_config = hotkeys::load();
        let shot = screenshot::Settings::load();
        let out_dir = export::load_export_dir();
        let library = {
            let (e, p) = (out_dir.clone(), shot.folder.clone());
            let keys = (hotkey_config.screenshot.label().to_string(), hotkey_config.stop.label().to_string());
            cx.new(|cx| home::Library::new(weak, e, p, keys, window, cx))
        };
        let tools = cx.new(|cx| tools::Tools::new(tools::Mode::Cutout, true, window, cx));
        let name_input = cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx));
        let prompter = teleprompter::Store::load();
        let script_input = cx.new(|cx| {
            gpui_kit::component::input::TextareaState::new(window, cx)
                .placeholder("Paste or write what you want to say. It scrolls at your speed while you record.")
        });
        subs.push(cx.subscribe(&script_input, |this, input, ev: &gpui_kit::component::input::InputEvent, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                let text = input.read(cx).value().to_string();
                this.set_script_text(text, cx);
            }
        }));
        let script_name = cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx).placeholder("Script name"));
        subs.push(cx.subscribe(&script_name, |this, input, ev: &gpui_kit::component::input::InputEvent, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::Change) {
                let name = input.read(cx).value().to_string();
                if let Some(sc) = this.prompter.active_mut() {
                    sc.name = name;
                    cx.notify();
                }
            }
        }));
        subs.push(cx.subscribe(&name_input, |this, _, ev: &gpui_kit::component::input::InputEvent, cx| {
            if matches!(ev, gpui_kit::component::input::InputEvent::PressEnter { .. } | gpui_kit::component::input::InputEvent::Blur) {
                this.rename_project(cx);
            }
        }));
        Self {
            stage: Stage::Idle,
            screen: Screen::Library,
            focused_page: None,
            library,
            tools,
            confirm_discard: false,
            header_menu: HeaderMenu::None,
            settings_focus: cx.focus_handle(),
            updates: updater::Updater::new(),
            name_input,
            name_sync: None,
            recorder: None,
            recording: None,
            path: None,
            settings,
            style,
            layout: Layout::default(),
            webcam: webcam::Settings::default(),
            cam_devices: Vec::new(),
            cam_select,
            live: webcam::LivePreview::Off,
            bubble: None,
            preview_bounds: Rc::new(Cell::new(Bounds::default())),
            live_frame: None,
            live_mirror: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            stale_images: Vec::new(),
            cam_notice: None,
            saved: None,
            clicks: Vec::new(),
            export: export_page::Export::default(),
            export_opts: formats::Options::default(),
            export_name: cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx).placeholder("clip_YYYYMMDD-HHMMSS")),
            export_focus: cx.focus_handle(),
            use_region: false,
            region: region::load_last(),
            selector: None,
            region_border: None,
            cap_saved: cap.saved(),
            cap,
            cap_style: captions::render::CaptionStyle::default(),
            captions: None,
            download: None,
            stt: None,
            cap_error: None,
            cap_edit: None,
            cap_scroll: Default::default(),
            cap_art: None,
            cap_dropdowns,
            knob_bounds: knob::new_bounds(),
            bg_picker,
            anim_frame: None,
            idle_clock: Instant::now(),
            watch_scan: Instant::now(),
            art: None,
            art_job: None,
            player: audio::Player::default(),
            audio_restart: false,
            empty_frame: art::mock_app(),
            out_dir,
            zooms: Vec::new(),
            motion,
            selected: None,
            blurs: Vec::new(),
            blur_sel: None,
            blur_art: Vec::new(),
            auto_zoom: true,
            suggest_note: None,
            edit: editing::EditList::full(0.0),
            edit_history: editing::History::default(),
            edit_sel: None,
            edited_caps: None,
            edited_clicks: Vec::new(),
            waveform: None,
            tl_zoom: 1.0,
            tl_scroll: 0.0,
            tl_collapsed: false,
            panel_hidden: false,
            reel: None,
            opening: None,
            bar_shown: None,
            playhead: 0.0,
            playing: false,
            last_tick: Instant::now(),
            beat: pulse::CALM,
            panel: Panel::Overview,
            gesture: timeline::Gesture::None,
            picker_bounds: Rc::new(Cell::new(Bounds::default())),
            focus: cx.focus_handle(),
            muted: false,
            mic,
            main_window,
            bar: None,
            hotkey_config,
            hotkeys: None,
            shot,
            shot_busy: false,
            shot_error: None,
            system_shots: None,
            system_poll: Instant::now(),
            shot_hotkey: None,
            prompter_saved: prompter.clone(),
            prompter,
            prompter_on: false,
            prompter_rev: 0,
            island: None,
            preview_keys: None,
            script_input,
            script_name,
            script_sync: true,
            _ticker: ticker,
            _job: None,
            _subs: subs,
        }
    }

    /// How long the main loop can sleep: not at all long while something moves on screen, longer
    /// while something only counts up, and long when nothing happens by itself.
    fn next_beat(&self) -> Duration {
        let moves = (self.playing && matches!(self.stage, Stage::Review | Stage::Exporting)) || matches!(self.live, webcam::LivePreview::Running(_)) || self.gesture != timeline::Gesture::None || matches!(self.stage, Stage::Starting);
        let counts = !matches!(self.stage, Stage::Idle | Stage::Review | Stage::Error(_)) || self.download.is_some() || self.stt.is_some() || self.export.open || self.recorder.is_some();
        match (moves, counts) {
            (true, _) => pulse::LIVELY,
            (_, true) => pulse::LIVELY * 3,
            _ => pulse::CALM,
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        {
            static LAST: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
            let now = self.stage_violations();
            let mut last = LAST.lock().unwrap();
            for v in now.iter().filter(|v| !last.contains(v)) {
                eprintln!("Clipper: state invariant broken: {v}");
            }
            *last = now;
        }
        // Watched background folder: look for new images every few seconds, off the UI thread.
        if self.watch_scan.elapsed() > Duration::from_secs(5) {
            self.watch_scan = Instant::now();
            if !backgrounds::library::scanning() {
                std::thread::spawn(backgrounds::library::scan_watched_global);
            }
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        self.sync_audio();
        self.sync_live();
        self.poll_captions(cx);
        self.poll_export(cx);
        self.tick_updates(cx);
        if let Some(rec) = &self.recorder {
            if rec.webcam_lost() && self.cam_notice.is_none() {
                self.cam_notice = Some("Webcam disconnected. Still recording screen and audio; the rest of the clip has no webcam.".into());
            }
        }
        // A screenshot taken with macOS's shortcuts: show its card right away.
        if self.shot.detect_system && self.system_poll.elapsed() >= Duration::from_millis(250) {
            self.system_poll = Instant::now();
            let new = self.system_shots.as_mut().map(|w| w.poll()).unwrap_or_default();
            if !new.is_empty() {
                cx.defer(move |cx| {
                    let display = screenshot::capture::display_under_cursor();
                    for path in new {
                        if let Some(d) = display {
                            screenshot::cards::show(path, d, cx);
                        }
                    }
                });
            }
        }
        for action in menubar::take_actions() {
            match action {
                menubar::Action::ShotFull => self.capture(screenshot::Mode::Full, 0, false, cx),
                menubar::Action::ShotRegion => self.capture(screenshot::Mode::Region, 0, false, cx),
                menubar::Action::EditImage => {
                    cx.activate(true);
                    self.choose_images(cx);
                }
                menubar::Action::Open => self.show_main(cx),
                menubar::Action::Record => {
                    if matches!(self.stage, Stage::Idle) {
                        self.show_main(cx);
                        self.start_recording(cx);
                    } else {
                        self.show_main(cx);
                    }
                }
                menubar::Action::Quit => cx.quit(),
            }
        }
        let pressed = hotkeys::take_pressed();
        if pressed.contains(&hotkeys::Action::Screenshot) {
            self.take_screenshot(false, cx);
        }
        for &action in &pressed {
            self.island_hotkey(action, cx);
        }
        let cap = self.cap.saved();
        if cap != self.cap_saved {
            self.cap.save();
            self.cap_saved = cap;
        }
        if self.prompter != self.prompter_saved {
            self.prompter.save();
            self.prompter_saved = self.prompter.clone();
        }
        match self.stage {
            Stage::Starting | Stage::Recording => {
                for action in pressed {
                    match action {
                        hotkeys::Action::PauseResume => self.toggle_pause(cx),
                        hotkeys::Action::Stop => self.stop_recording(cx),
                        _ => {}
                    }
                }
                // Capture is live: the countdown's "go".
                if self.recorder.as_ref().is_some_and(|r| !r.is_warming_up()) {
                    self.island_send(island::machine::Event::Go, cx);
                }
                if let Some(Err(e)) = self.recorder.as_mut().map(|r| r.poll()) {
                    self.recorder = None;
                    self.end_session(cx);
                    self.stage = Stage::Error(format!(
                        "Screen capture stopped.\nCheck Screen Recording permission in System Settings, Privacy & Security.\n\n{e}"
                    ));
                    cx.notify();
                }
                // The bar counts seconds: nothing to draw in between.
                let bar = self.bar_state();
                if self.bar_shown.as_ref() != Some(&bar) {
                    self.bar_shown = Some(bar);
                    cx.notify();
                }
            }
            Stage::Review | Stage::Exporting => {
                self.keep_playhead_in_edit();
                // A picture that was being read is there: show it.
                if self.reel.as_ref().is_some_and(|r| r.take_news()) {
                    cx.notify();
                }
                // Playback runs on the edited timeline, so it plays straight through cuts.
                if self.playing && !self.gesture.holds_playback() {
                    let d = self.out_duration().max(0.01);
                    let mut next = self.out_time() + dt;
                    if next >= d {
                        self.audio_restart = true;
                        next %= d;
                    }
                    self.playhead = self.edit.output_to_source(next);
                    cx.notify();
                }
                if matches!(self.stage, Stage::Exporting) {
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// Runs the live camera feed while idle with the webcam on, and stops it otherwise
    /// (always before recording, so only the recorder holds the camera).
    fn sync_live(&mut self) {
        // Never while the window is closed: in the menu bar Clipper leaves the camera alone.
        let want = matches!(self.stage, Stage::Idle) && self.webcam.enabled && !menubar::window_hidden();
        if !want {
            self.live.stop();
            return;
        }
        match &mut self.live {
            webcam::LivePreview::Failed => {}
            webcam::LivePreview::Running(l) => {
                if l.failed() {
                    self.live = webcam::LivePreview::Failed;
                    self.cam_notice = Some("Can't open the camera. Check Camera permission in System Settings, Privacy & Security.".into());
                }
            }
            webcam::LivePreview::Off => {
                let Some(device) = webcam::resolve_device(&self.webcam, &self.cam_devices) else { return };
                self.live_mirror.store(self.webcam.mirror, Ordering::Relaxed);
                match webcam::backend().live(&device, self.live_mirror.clone()) {
                    Ok(live) => self.live = webcam::LivePreview::Running(live),
                    Err(e) => {
                        self.live = webcam::LivePreview::Failed;
                        self.cam_notice = Some(e.to_string());
                    }
                }
            }
        }
    }

    /// Restarts the live feed (new device, switched on again).
    fn restart_live(&mut self) {
        self.live = webcam::LivePreview::Off;
        self.cam_notice = None;
    }

    fn set_cam_devices(&mut self, devices: Vec<String>, cx: &mut Context<Self>) {
        self.cam_devices = devices;
        let items: Vec<gpui_kit::SharedString> = self.cam_devices.iter().map(|d| d.clone().into()).collect();
        let current = webcam::resolve_device(&self.webcam, &self.cam_devices)
            .and_then(|cur| self.cam_devices.iter().position(|d| *d == cur));
        self.cam_select.update(cx, |s, cx| s.set_items(items, current, cx));
        cx.notify();
    }

    /// The display to record (by the Source setting), and the source.
    fn source(&self) -> region::Source {
        let displays = cursor::displays();
        let display = displays.get(self.settings.display).or(displays.first()).map_or(0, |d| d.id);
        match self.region.filter(|r| self.use_region && displays.iter().any(|d| d.id == r.display)) {
            Some(r) => region::Source::Region(r),
            None => region::Source::Display(display),
        }
    }

    /// Pixel size of what will be captured, and its pixels per point.
    fn capture_size(&self) -> (u32, u32, f64) {
        let displays = cursor::displays();
        match self.source() {
            region::Source::Region(r) => {
                let s = displays.iter().find(|d| d.id == r.display).map_or(2.0, |d| d.scale);
                (r.w, r.h, s)
            }
            region::Source::Display(id) => displays
                .iter()
                .find(|d| d.id == id)
                .map(|d| {
                    let (w, h) = d.pixels();
                    (region::even(w), region::even(h), d.scale)
                })
                .unwrap_or((1920, 1080, 1.0)),
        }
    }

    /// Whether the canvas has a webcam to lay out: the recorded track once there is a
    /// recording, otherwise the webcam switch.
    fn has_webcam(&self) -> bool {
        match &self.recording {
            Some(rec) => rec.webcam.is_some(),
            None => self.webcam.enabled,
        }
    }

    /// The webcam's Mirror switch changed: the recording's frames are read again.
    fn mirror_changed(&mut self, cx: &mut Context<Self>) {
        if let (Some(reel), Some(rec)) = (&mut self.reel, &self.recording) {
            self.stale_images.extend(reel.set_mirror(rec, self.webcam.mirror));
        }
        cx.notify();
    }

    /// Keeps preview audio in step with playback: playing from the playhead while the
    /// preview plays, silent otherwise.
    fn sync_audio(&mut self) {
        let want = self.playing
            && !self.gesture.holds_playback()
            && matches!(self.stage, Stage::Review | Stage::Exporting);
        match self.reel.as_ref().and_then(|r| r.sound.as_ref()) {
            Some(sound) if want => {
                if self.audio_restart || !self.player.is_playing() {
                    self.player.play_from(sound, &self.edit, self.edit.source_to_output(self.playhead));
                }
            }
            _ => self.player.stop(),
        }
        self.audio_restart = false;
    }

    /// Minimizes the main window, shows the floating control bar, registers the global
    /// hotkeys, then starts capture once the window is out of the way.
    fn start_recording(&mut self, cx: &mut Context<Self>) {
        self.opening = None;
        self.stage = Stage::Starting;
        self.hotkey_config = hotkeys::load();
        let (registration, failed) = hotkeys::register(&self.hotkey_config);
        if !failed.is_empty() {
            eprintln!("Clipper: could not register hotkeys {failed:?} (in use by another app?)");
        }
        self.hotkeys = Some(registration);

        // The island only comes up when the teleprompter is on with a script: it counts down,
        // then shows the script while recording. Without it there's no island and no countdown
        // (the countdown is a teleprompter setting).
        self.close_island_now(cx);
        let show_island = self.prompter_script().is_some();
        let countdown = if show_island { self.prompter.settings.countdown } else { 0 };
        let (island_display, scroll) = (self.source().display_id(), self.prompter.settings.start_with_recording);
        let (main, this) = (self.main_window, cx.entity());
        let webcam_bar = self.webcam.enabled;
        let border = match self.source() {
            region::Source::Region(r) => cursor::displays().into_iter().find(|d| d.id == r.display).map(|d| (d, r)),
            _ => None,
        };
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, _| window.minimize_window());
            // A thin outline just outside the region shows what's being recorded.
            if let Some((d, r)) = border {
                let handle = selector::open_border(d, r, cx);
                this.update(cx, |c, _| c.region_border = handle);
            }
            let bar = control_bar::open(this.clone(), webcam_bar, cx);
            this.update(cx, |c, _| c.bar = bar);
            if show_island {
                let first = island::machine::Event::Start { secs: countdown };
                let isl = island::view::open(this.clone(), island::view::Mode::Recording, island_display, first, true, scroll, cx);
                this.update(cx, |c, _| c.island = isl);
            }
        });

        let muted = self.muted;
        let mic = self.mic.read(cx).mic_arg();
        self.live.stop();
        self.cam_notice = None;
        let cam_settings = self.webcam.clone();
        let source = self.source();
        self._job = Some(cx.spawn(async move |this, cx| {
            // Let the minimize animation finish so it isn't recorded, and the countdown run
            // (capture takes a moment to spin up, so it starts just before "go").
            let wait = (countdown as u64 * 1000).saturating_sub(300).max(450);
            cx.background_executor().timer(Duration::from_millis(wait)).await;
            let result = cx.background_executor()
                .spawn(async move {
                    let cam = cam_settings
                        .enabled
                        .then(|| webcam::resolve_device(&cam_settings, &webcam::backend().devices()))
                        .flatten();
                    Recorder::start_with(source, muted, mic, cam)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.stage, Stage::Starting) {
                    // Stopped while starting: throw the capture away.
                    if let Ok(r) = result {
                        let dir = r.dir().to_path_buf();
                        drop(r);
                        let _ = std::fs::remove_dir_all(dir);
                    }
                    return;
                }
                match result {
                    Ok(r) => {
                        let with_cam = r.has_webcam();
                        this.recorder = Some(r);
                        this.stage = Stage::Recording;
                        // The camera is warm now: show the live bubble.
                        if let Some(device) = with_cam.then(|| webcam::resolve_device(&this.webcam, &this.cam_devices)).flatten() {
                            this.live_mirror.store(this.webcam.mirror, Ordering::Relaxed);
                            let (me, mirror) = (cx.entity(), this.live_mirror.clone());
                            cx.defer(move |cx| {
                                let handle = cam_bubble::open(me.clone(), device, mirror, cx);
                                me.update(cx, |c, _| c.bubble = handle);
                            });
                        }
                    }
                    Err(e) => {
                        this.end_session(cx);
                        this.stage = Stage::Error(e.to_string());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Closes the control bar, drops the hotkeys and brings the main window back.
    fn end_session(&mut self, cx: &mut Context<Self>) {
        self.hotkeys = None;
        // Leaves at once unless `stop_recording` already set it to show "Saved".
        self.island_end(false, cx);
        let (bar, main, border) = (self.bar.take(), self.main_window, self.region_border.take());
        let bubble = self.bubble.take();
        cx.defer(move |cx| {
            if let Some(b) = bubble {
                cam_bubble::close(b, cx);
            }
            if let Some(bar) = bar {
                control_bar::close(bar, cx);
            }
            if let Some(b) = border {
                let _ = b.update(cx, |_, window, _| window.remove_window());
            }
            // Restore on a later tick: un-minimizing in the same pass as the bar's teardown
            // trips an AppKit Touch Bar KVO exception.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(150)).await;
                let _ = cx.update(|cx| {
                    menubar::set_dock_icon_visible(true);
                    let _ = main.update(cx, |_, window, _| {
                        menubar::show_window(window);
                        window.activate_window();
                    });
                    cx.activate(true);
                });
            })
            .detach();
        });
    }

    fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        let Some(rec) = self.recorder.as_mut() else { return };
        if rec.is_paused() {
            if let Err(e) = rec.resume() {
                self.recorder = None;
                self.end_session(cx);
                self.stage = Stage::Error(e.to_string());
            } else {
                self.island_send(island::machine::Event::Resume, cx);
            }
        } else {
            rec.pause();
            self.island_send(island::machine::Event::Pause, cx);
        }
        cx.notify();
    }

    fn toggle_webcam(&mut self, cx: &mut Context<Self>) {
        if let Some(rec) = self.recorder.as_mut() {
            rec.toggle_webcam();
            if rec.webcam_on() {
                self.cam_notice = None;
            }
        }
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if let Some(rec) = self.recorder.as_mut() {
            rec.set_muted(self.muted);
        }
        cx.notify();
    }

    fn bar_state(&self) -> BarState {
        let rec = self.recorder.as_ref();
        let elapsed = rec.map(|r| r.elapsed()).unwrap_or_default();
        // Dev: CLIPPER_BAR=<1|paused|lost> shows that state without a recording.
        #[cfg(debug_assertions)]
        if let (None, Ok(look)) = (rec, std::env::var("CLIPPER_BAR")) {
            return BarState {
                starting: false,
                paused: look == "paused",
                muted: look == "paused",
                has_audio: true,
                secs: 767,
                cam_lost: look == "lost",
                has_webcam: true,
                webcam_on: look != "lost",
                pause_key: self.hotkey_config.pause.label(),
                stop_key: self.hotkey_config.stop.label(),
            };
        }
        BarState {
            starting: rec.is_none_or(|r| r.is_warming_up()),
            paused: rec.is_some_and(|r| r.is_paused()),
            muted: self.muted,
            has_audio: rec.is_none_or(|r| r.has_audio()),
            secs: elapsed.as_secs(),
            cam_lost: rec.is_some_and(|r| r.webcam_lost()),
            has_webcam: rec.map_or(self.webcam.enabled, |r| r.has_webcam()),
            webcam_on: rec.map_or(self.webcam.enabled, |r| r.webcam_on()),
            pause_key: self.hotkey_config.pause.label(),
            stop_key: self.hotkey_config.stop.label(),
        }
    }

    fn stop_recording(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Starting | Stage::Recording) {
            return;
        }
        // "Saved" (or, cancelled during the countdown, just gone).
        self.island_end(true, cx);
        self.end_session(cx);
        let Some(recorder) = self.recorder.take() else {
            // Still starting: cancel.
            self.stage = Stage::Idle;
            cx.notify();
            return;
        };
        self.stage = Stage::Processing;
        let mirror = self.webcam.mirror;
        let job = cx.background_executor().spawn(async move {
            let rec = recorder.stop()?;
            let reel = reel::Reel::open(&rec, mirror)?;
            reel.ready(0.0, FIRST_PICTURE);
            anyhow::Ok((rec, reel))
        });
        self._job = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((rec, reel)) => {
                        if this.webcam.enabled && rec.webcam.is_none() && this.cam_notice.is_none() {
                            this.cam_notice = Some("The webcam didn't record (no camera or no permission). The clip has screen and audio only.".into());
                        }
                        this.show_recording(rec, reel, None, cx);
                    }
                    Err(e) => this.stage = Stage::Error(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Broken invariants between `stage` and the state that belongs to it (empty when all
    /// hold). Debug builds log each new one from the ticker, so drift shows up right away.
    #[cfg(debug_assertions)]
    fn stage_violations(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        let reviewing = matches!(self.stage, Stage::Review | Stage::Exporting);
        if matches!(self.stage, Stage::Recording) && self.recorder.is_none() {
            v.push("Recording without a recorder");
        }
        if reviewing && (self.recording.is_none() || self.reel.is_none()) {
            v.push("Review/Exporting without a recording and its reel");
        }
        if matches!(self.stage, Stage::Exporting) != self.export.run.is_some() {
            v.push("Exporting and export.run disagree");
        }
        if self.gesture.holds_playback() && !matches!(self.stage, Stage::Review) {
            v.push("timeline gesture outside Review");
        }
        v
    }

    /// Opens a finished recording in the editor. `captions` are its saved captions; without
    /// them, transcription starts (when captions are on).
    fn show_recording(&mut self, rec: Recording, reel: reel::Reel, captions: Option<captions::Captions>, cx: &mut Context<Self>) {
        self.zooms = if self.auto_zoom { zoom::suggest(&rec.samples, rec.width, rec.height, rec.duration) } else { Vec::new() };
        self.selected = None;
        self.suggest_note = None;
        self.recording = Some(Arc::new(rec));
        self.drop_preview();
        self.reel = Some(reel);
        self.load_levels(cx);
        self.recompute();
        self.playhead = 0.0;
        self.playing = true;
        self.panel = Panel::Overview;
        self.stage = Stage::Review;
        self.screen = Screen::Studio;
        self.name_sync = self.project_name();
        self.cap_scroll = Default::default();
        let have_captions = captions.is_some();
        self.captions = captions;
        self.load_edit();
        self.load_blurs();
        // Transcription runs only now, after Stop, in the background.
        if self.cap.enabled && !have_captions {
            self.start_transcription(cx);
        }
        // It got ready with the window closed: nobody is looking at it yet.
        if menubar::window_hidden() {
            let (main, this) = (self.main_window, cx.entity());
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| this.update(cx, |c, cx| c.release_memory(window, cx)));
            });
        }
    }

    /// Reads the timeline's waveform in the background.
    fn load_levels(&mut self, cx: &mut Context<Self>) {
        self.waveform = None;
        let (Some(rec), Some(reel)) = (self.recording.clone(), &self.reel) else { return };
        if reel.sound.is_none() {
            return;
        }
        let start = reel.start();
        cx.spawn(async move |this, cx| {
            let r = rec.clone();
            let levels = cx.background_executor().spawn(async move { audio::levels(&r.raw, start, r.duration, &reel::Reel::levels(&r)) }).await;
            let _ = this.update(cx, |c, cx| {
                if c.recording.as_ref().is_some_and(|now| Arc::ptr_eq(now, &rec)) {
                    c.waveform = levels.map(Arc::new);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Lets go of the recording's pictures and sound, on the GPU too.
    fn drop_preview(&mut self) {
        self.player.stop();
        self.stale_images.extend(self.reel.take().into_iter().flat_map(|r| r.release()));
        self.drop_cap_art();
    }

    /// Lets go of the drawn caption; the next frame draws it again.
    fn drop_cap_art(&mut self) {
        self.stale_images.extend(self.cap_art.take().map(|(_, img, _)| img));
    }

    /// Frees the images that aren't shown any more.
    fn free_stale(&mut self, window: &mut Window) {
        for old in self.stale_images.drain(..) {
            let _ = window.drop_image(old);
        }
    }

    fn recompute(&mut self) {
        self.clicks = self.recording.as_ref().map(|r| clicks::clicks(&r.samples)).unwrap_or_default();
        if let Some(rec) = &self.recording {
            self.path = Some(camera::compute_zoomed(
                &rec.samples,
                rec.width,
                rec.height,
                rec.duration,
                self.layout.frame(&self.style, self.has_webcam()).screen.aspect(),
                self.layout.zoom as f64,
                self.settings.follow(),
                &self.zooms,
                &self.motion,
            ));
        }
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Export Here".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| {
                export::save_export_dir(&dir);
                this.out_dir = dir;
                cx.notify();
            });
        })
        .detach();
    }

    /// Picks a background photo and decodes it off the main thread.
    fn reset(&mut self, discard: bool, cx: &mut Context<Self>) {
        if discard {
            if let Some(rec) = &self.recording {
                let _ = std::fs::remove_dir_all(&rec.dir);
            }
        }
        self.recording = None;
        self.drop_preview();
        self.path = None;
        self.recorder = None;
        self.cam_notice = None;
        self.saved = None;
        self.captions = None;
        self.stt = None;
        self.cap_edit = None;
        self.cap_error = None;
        self.player.stop();
        self.zooms.clear();
        self.selected = None;
        self.suggest_note = None;
        self.blurs.clear();
        self.blur_sel = None;
        self.stale_images.extend(self.blur_art.drain(..).map(|(_, img)| img));
        self.edit = editing::EditList::full(0.0);
        self.edit_history.clear();
        self.edit_sel = None;
        self.waveform = None;
        self.refresh_edit_derived();
        self.playhead = 0.0;
        self.playing = false;
        self.gesture = timeline::Gesture::None;
        self.panel = Panel::Overview;
        self.stage = Stage::Idle;
        self.confirm_discard = false;
        self.header_menu = HeaderMenu::None;
        self.go_library(cx);
        cx.notify();
    }

    /// The header's name was edited: move the recording's folder to the new name and reopen
    /// it there (its edits are already saved in the folder).
    fn rename_project(&mut self, cx: &mut Context<Self>) {
        let Some(rec) = self.recording.clone().filter(|_| matches!(self.stage, Stage::Review)) else { return };
        let name = self.name_input.read(cx).value().trim().to_string();
        let current = rec.dir.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        // A timestamped folder shows as a readable date; leaving that alone renames nothing.
        if name.is_empty() || name == current || self.project_name().as_deref() == Some(name.as_str()) {
            return;
        }
        self.reset(false, cx);
        match home::rename_item(&rec.dir, &name) {
            Ok(dir) => self.open_session(dir, false, cx),
            Err(e) => {
                self.open_session(rec.dir.clone(), false, cx);
                eprintln!("Clipper: rename failed: {e}");
            }
        }
    }

    /// Shows the Library (and re-reads its folders).
    fn go_library(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Library;
        self.refresh_library(cx);
        cx.notify();
    }

    /// Re-reads the Library's folders (after a save, export, delete or folder change).
    pub(crate) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        let (e, p) = (self.out_dir.clone(), self.shot.folder.clone());
        self.library.update(cx, |l, cx| {
            l.set_folders(e, p);
            l.refresh(cx);
        });
    }

    /// Create → Record screen: the recording setup.
    pub(crate) fn show_studio(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Idle) {
            self.screen = Screen::Studio;
            cx.notify();
        }
    }

    /// Sidebar: opens a page. From the editor, its recording is closed first (edits are
    /// already saved next to it); while a recording or an export runs the window stays put.
    pub(crate) fn go_to(&mut self, page: nav::Page, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Idle => {}
            Stage::Review | Stage::Error(_) => self.reset(false, cx),
            _ => return,
        }
        self.header_menu = HeaderMenu::None;
        self.panel = Panel::Overview;
        match page {
            nav::Page::Library | nav::Page::Screenshots => {
                let filter = if page == nav::Page::Library { home::Filter::All } else { home::Filter::Screenshots };
                self.library.update(cx, |l, cx| l.set_filter(filter, cx));
                self.go_library(cx);
            }
            nav::Page::Record => self.screen = Screen::Studio,
            nav::Page::Tools => self.screen = Screen::Tools,
            nav::Page::Teleprompter => self.screen = Screen::Teleprompter,
        }
        cx.notify();
    }

    /// The sidebar's highlighted place. The editor belongs to the Library.
    fn page(&self, cx: &App) -> nav::Page {
        match self.screen {
            _ if !matches!(self.stage, Stage::Idle) => nav::Page::Library,
            Screen::Library if self.library.read(cx).filter() == home::Filter::Screenshots => nav::Page::Screenshots,
            Screen::Library | Screen::Welcome(_) => nav::Page::Library,
            Screen::Studio => nav::Page::Record,
            Screen::Tools => nav::Page::Tools,
            Screen::Teleprompter => nav::Page::Teleprompter,
        }
    }

    /// Opens the Image tools page on `mode` with `paths` added. `false` while a recording is
    /// open or running: the tools get a window of their own then.
    pub(crate) fn show_tools(&mut self, mode: tools::Mode, paths: Vec<PathBuf>, editor: Option<PathBuf>, cx: &mut Context<Self>) -> bool {
        if !matches!(self.stage, Stage::Idle) {
            return false;
        }
        self.screen = Screen::Tools;
        self.tools.update(cx, |t, cx| t.take(mode, paths, editor, cx));
        self.show_main(cx);
        cx.notify();
        true
    }

    /// Vertical or landscape (a tile in the Library, the tabs on the recording setup).
    pub(crate) fn set_ratio(&mut self, ratio: layout::Ratio, cx: &mut Context<Self>) {
        self.layout.set_ratio(ratio);
        self.recompute();
        cx.notify();
    }

    /// Hands the keyboard to the page on screen when it changes (or when nothing has it), so
    /// its shortcuts work without a click first.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idle = matches!(self.stage, Stage::Idle);
        let now = (self.screen, idle, self.export.open);
        if self.focused_page == Some(now) && window.focused(cx).is_some() {
            return;
        }
        self.focused_page = Some(now);
        let handle = match self.screen {
            Screen::Library if idle => self.library.read(cx).focus_handle().clone(),
            Screen::Tools if idle => self.tools.read(cx).focus.clone(),
            // The name field; its page while an export locks it.
            _ if self.export.open && self.export.run.is_none() => gpui_kit::Focusable::focus_handle(self.export_name.read(cx), cx),
            _ if self.export.open => self.export_focus.clone(),
            _ => self.focus.clone(),
        };
        handle.focus(window, cx);
    }

    /// The header's back arrow: leave the editor (edits are already saved next to the
    /// recording) or the setup, for the Library.
    fn back_to_library(&mut self, cx: &mut Context<Self>) {
        match self.stage {
            Stage::Review | Stage::Error(_) => self.reset(false, cx),
            Stage::Idle => self.go_library(cx),
            _ => {}
        }
    }

    /// Opens a saved recording (raw.mp4, cursor.csv, webcam.mp4, captions.json) in the
    /// editor, loading off the UI thread. With `export`, the Export dialog opens once ready.
    pub(crate) fn open_session(&mut self, dir: PathBuf, export: bool, cx: &mut Context<Self>) {
        if !matches!(self.stage, Stage::Idle) || self.opening.is_some() {
            return;
        }
        let mirror = self.webcam.mirror;
        let job = cx.background_executor().spawn(async move {
            let raw = dir.join("raw.mp4");
            let movie = video::Movie::read(&raw).ok_or_else(|| anyhow::anyhow!("Could not read recording"))?;
            let ((width, height), duration) = (movie.size(), movie.length);
            let samples = std::fs::read_to_string(dir.join("cursor.csv"))
                .unwrap_or_default()
                .lines()
                .skip(1)
                .filter_map(|l| {
                    let v: Vec<&str> = l.split(',').collect();
                    Some(cursor::Sample { t: v.first()?.parse().ok()?, x: v.get(1)?.parse().ok()?, y: v.get(2)?.parse().ok()?, down: *v.get(3)? == "1" })
                })
                .collect();
            let cam = dir.join("webcam.mp4");
            let webcam = video::Movie::read(&cam).map(|m| webcam::Track { path: cam, width: m.size().0, height: m.size().1, spans: vec![(0.0, duration)] });
            let rec = Recording { dir: dir.clone(), raw, width, height, duration, samples, webcam, px_per_pt: 2.0 };
            let reel = reel::Reel::open(&rec, mirror)?;
            reel.ready(0.0, FIRST_PICTURE);
            let caps = captions::Captions::load(&dir);
            tidy_preview(&dir);
            anyhow::Ok((rec, reel, caps))
        });
        // It usually takes a tenth of a second, so the page on screen stays until then. Only when
        // it takes longer does the editor say it's getting ready.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |c, cx| {
                if c.opening.is_some() && matches!(c.stage, Stage::Idle) {
                    c.screen = Screen::Studio;
                    c.stage = Stage::Processing;
                    cx.notify();
                }
            });
        })
        .detach();
        self.opening = Some(cx.spawn(async move |this, cx| {
            let res = job.await;
            let _ = this.update(cx, |c, cx| {
                c.opening = None;
                if !matches!(c.stage, Stage::Idle | Stage::Processing) {
                    return;
                }
                match res {
                    Ok((rec, reel, caps)) => {
                        c.show_recording(rec, reel, caps, cx);
                        c.playing = false;
                        if export {
                            c.open_export(cx);
                        }
                    }
                    Err(e) => {
                        c.screen = Screen::Studio;
                        c.stage = Stage::Error(format!("Couldn't open this recording: {e}. Its raw.mp4 may be missing or damaged; use Show in folder to check."));
                    }
                }
                cx.notify();
            });
        }));
    }

    // ---------- preview (center) ----------

    /// Background, framed clip and cursor via `canvas_preview`, the same layers the export uses.
    fn canvas(&mut self, cw: f32, ch: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let has_cam = self.has_webcam();
        let frame = self.layout.frame(&self.style, has_cam);
        let output = frame.canvas;
        let aspect = frame.screen.aspect();
        let caption = self.caption_layer(&frame, cw, window);
        let playing = matches!(self.stage, Stage::Review | Stage::Exporting);
        let footage = match (&self.reel, &self.path, &self.recording) {
            (Some(r), Some(path), Some(rec)) if playing => Some((r, path, rec.clone())),
            _ => None,
        };
        // Before there is footage, frame a placeholder the size of what will be captured
        // (the region, or the chosen display).
        let (pw, ph, ppp) = self.capture_size();
        let rec = footage.as_ref().map(|f| f.2.clone()).unwrap_or_else(|| {
            Arc::new(Recording {
                dir: PathBuf::new(),
                raw: PathBuf::new(),
                width: pw,
                height: ph,
                duration: 0.0,
                samples: Vec::new(),
                webcam: None,
                px_per_pt: ppp,
            })
        });
        let (crop_w, crop_h) = match &footage {
            Some((_, path, _)) => (path.crop_w, path.crop_h),
            None => camera::crop_size(rec.width, rec.height, aspect, self.layout.zoom as f64),
        };

        // Rebuild the cached layers only when something they depend on changed.
        let st = &self.style;
        let key = format!(
            "{:?}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{}|{}|{}|{}|{}|{}x{}|{}|{}|{}",
            frame,
            (self.layout.cam_border_color, self.layout.cam_shadow),
            bg_key(&st.bg),
            0,
            0,
            0,
            0,
            st.padding,
            st.radius,
            st.shadow_blur,
            st.shadow_opacity,
            st.cursor_scale,
            output.0,
            output.1,
            cw,
            crop_w,
            window.scale_factor(),
        );
        let (border_color, cam_shadow) = (self.layout.cam_border_color, self.layout.cam_shadow);
        if self.art.is_none() {
            let art = CanvasArt::new(&self.style, &frame, border_color, cam_shadow, size(px(cw), px(ch)), &rec, crop_w, window);
            self.art = Some((key, art));
        } else if self.art.as_ref().is_some_and(|(k, _)| *k != key) && self.art_job.is_none() {
            // Re-render off the UI thread and keep showing the current layers meanwhile, so
            // dragging a slider stays smooth. When this lands, the next render starts if the
            // settings moved on in the meantime.
            let (style, scale_factor, ppp) = (self.style.clone(), window.scale_factor(), canvas_preview::px_per_pt(&rec));
            let display = size(px(cw), px(ch));
            self.art_job = Some(cx.spawn_in(window, async move |this, cx| {
                let pixels = cx
                    .background_executor()
                    .spawn(async move {
                        ArtPixels::render(&style, &frame, border_color, cam_shadow, display, scale_factor, ppp, crop_w)
                    })
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.art_job = None;
                    if let Some((_, old)) = this.art.replace((key, CanvasArt::upload(pixels))) {
                        old.release(window);
                    }
                    cx.notify();
                });
            }));
        }
        // Newest live camera frame; the replaced one is freed below.
        if let Some(img) = self.live.take() {
            if let Some(old) = self.live_frame.replace(webcam::frame_image(img)) {
                self.stale_images.push(old);
            }
        }
        if !self.webcam.enabled || !matches!(self.stage, Stage::Idle) {
            self.stale_images.extend(self.live_frame.take());
        }
        if let Some(reel) = &self.reel {
            self.stale_images.extend(reel.take_evicted());
        }
        for old in self.stale_images.drain(..) {
            let _ = window.drop_image(old);
        }
        // Animated background: render this moment's low-resolution frame (timeline time while
        // reviewing, so pausing freezes it and the export matches; a free-running clock before
        // recording) and re-tint the rounded corners from it.
        let anim_on = matches!(&self.style.bg, backgrounds::Background::Animated(a) if !a.frozen)
            && self.art.as_ref().is_some_and(|(_, a)| a.animated());
        if anim_on {
            if let backgrounds::Background::Animated(a) = &self.style.bg {
                // Edited timeline time, so the background never jumps at a cut.
                let t = if playing { self.out_time() } else { self.idle_clock.elapsed().as_secs_f64() };
                let key = (bg_key(&self.style.bg), (t * 60.0).round() as i64);
                if self.anim_frame.as_ref().is_none_or(|f| (f.0, f.1) != key) {
                    let (lw, lh) = backgrounds::render::low_size(output.0, output.1);
                    let low = backgrounds::render::animated_frame(a, lw, lh, t);
                    let patches = self.art.as_ref().unwrap().1.anim_corners(&low);
                    let frame_img = canvas_preview::to_render_image(image::DynamicImage::ImageRgb8(low).to_rgba8());
                    if let Some((_, _, old, old_patches)) = self.anim_frame.replace((key.0, key.1, frame_img, patches)) {
                        self.stale_images.push(old);
                        self.stale_images.extend(old_patches.into_iter().map(|(p, _)| p));
                    }
                }
                // Keep it moving (before recording; while reviewing the playhead drives it).
                if (!playing || self.playing) && !menubar::window_hidden() {
                    window.request_animation_frame();
                }
            }
        } else if let Some((_, _, old, old_patches)) = self.anim_frame.take() {
            self.stale_images.push(old);
            self.stale_images.extend(old_patches.into_iter().map(|(p, _)| p));
        }
        for old in self.stale_images.drain(..) {
            let _ = window.drop_image(old);
        }
        let anim = self.anim_frame.as_ref().filter(|_| anim_on).map(|(_, _, f, p)| (f.clone(), p.as_slice()));
        let art = &self.art.as_ref().unwrap().1;

        let content = match footage {
            Some((reel, path, rec)) => {
                let t = self.playhead.clamp(0.0, rec.duration);
                // The picture at the playhead, with every pixel while paused, and while playing
                // what comes next on the edited timeline. Until it's there the last one stays.
                if !menubar::window_hidden() {
                    reel.want(t, if self.playing { reel::Around::Playing(&self.edit) } else { reel::Around::Still });
                }
                let screen_frame = reel.picture(t);
                let blurs = match &screen_frame {
                    Some(f) => blur_panel::preview_layers(&self.blurs, &mut self.blur_art, &mut self.stale_images, f, &rec, t),
                    None => Vec::new(),
                };
                let cam = match (rec.webcam.as_ref().is_some_and(|w| w.active_at(t)), reel.cam_picture(t)) {
                    (true, Some(frames::Shot::Image(i))) => CamShow::Frame(i),
                    (true, _) => CamShow::Placeholder,
                    _ => CamShow::Hidden,
                };
                canvas_preview::canvas_preview(
                    art,
                    screen_frame,
                    &rec,
                    path.at_time(t),
                    camera::cursor_at(&rec.samples, t),
                    cam,
                    caption,
                    &if self.style.click.enabled { editing::remap::active_clicks(&self.edited_clicks, self.edit.source_to_output(t), self.style.click.duration) } else { Vec::new() },
                    self.style.click,
                    anim,
                    blurs,
                )
            }
            None => canvas_preview::canvas_preview(
                art,
                Some(frames::Shot::Image(self.empty_frame.clone())),
                &rec,
                (0, 0, crop_w, crop_h),
                None,
                match &self.live_frame {
                    Some(img) => CamShow::Frame(img.clone()),
                    None => CamShow::Placeholder,
                },
                caption,
                &[],
                self.style.click,
                anim,
                Vec::new(),
            ),
        };

        let k = cw / output.0 as f32;
        let cam_handles = self.cam_handles(frame.cam, k, cx);
        let blur_handles = self.blur_handles(k, cx);
        let store = self.preview_bounds.clone();
        div()
            .relative()
            .w(px(cw))
            .h(px(ch))
            .rounded(px(canvas_preview::corner_radius((cw, ch))))
            .overflow_hidden()
            .child(content)
            // Pinned to the top-left: without an inset an absolute child sits where it would flow
            // (below `content`), and every pointer mapping would be one preview height off.
            .child(gpui_kit::canvas(move |b, _, _| store.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .children(blur_handles)
            .children(cam_handles)
    }

    // ---------- settings (right) ----------

    /// The settings behind one card or tile, shown in the column on the right.
    fn panel_body(&self, panel: Panel, cx: &mut Context<Self>) -> Div {
        let stack = || div().flex().flex_col().gap(px(tk::S5));
        match panel {
            Panel::Overview => div(),
            Panel::Layout => self.layout_panel(cx),
            Panel::Scene => {
                // Images are ordered for the output's shape (portrait first for 9:16).
                let portrait = self.layout.ratio == layout::Ratio::Portrait;
                self.bg_picker.update(cx, |p, cx| p.set_portrait(portrait, cx));
                stack().child(section("Background", self.background_section(cx))).child(section("Frame", self.frame_section(cx)))
            }
            Panel::Zoom => stack().child(self.zoom_panel(cx)).child(section("Camera follow", self.camera_section(cx))).child(section("Cursor", self.cursor_section(cx))),
            Panel::Blur => self.blur_panel(cx),
            Panel::Captions => self.captions_panel(cx),
            // A finished recording: what its exports are like. The rest is about recording.
            Panel::Output if self.recording.is_some() => stack().child(section("Resolution", self.res_section(cx))).child(section("Save folder", self.folder_button(cx))),
            Panel::Output => stack()
                .child(section("Display", self.source_section(cx)))
                .child(section("Microphone", div().child(self.mic.clone())))
                .child(section("Output", self.output_section(cx)))
                .child(self.screenshot_panel(cx))
                .child(section(
                    "Shortcuts while recording",
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(ui::shortcut("Pause or resume", self.hotkey_config.pause.label()))
                        .child(ui::shortcut("Stop", self.hotkey_config.stop.label())),
                )),
        }
    }

    fn source_section(&self, cx: &mut Context<Self>) -> Div {
        let list = displays();
        let picked = self.settings.display.min(list.len().saturating_sub(1));
        let rows = list.iter().enumerate().map(|(i, (name, dims))| {
            ui::card_button(format!("display-{i}"), cx)
                .rounded(px(tk::R_CONTROL))
                .w_full()
                .h(px(tk::BUTTON_H))
                .border_2()
                .border_color(if i == picked { rgb(tk::accent()).into() } else { gpui_kit::transparent_black() })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.settings.display = i;
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_between()
                        .text_size(px(tk::T13))
                        .child(name.clone())
                        .child(div().text_size(px(tk::T12)).text_color(rgb(tk::text_soft())).child(dims.clone())),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(rows)
            .child(note("Full-screen and region recordings use this display. Pick Full screen or Region next to Record."))
    }

    /// Opens the region selector on the chosen display.
    fn open_selector(&mut self, cx: &mut Context<Self>) {
        if self.selector.is_some() || !matches!(self.stage, Stage::Idle) {
            return;
        }
        let displays = cursor::displays();
        let Some(display) = displays.get(self.settings.display).or(displays.first()).copied() else { return };
        let (this, last) = (cx.entity(), self.region);
        cx.defer(move |cx| {
            let handle = selector::open(this.clone(), display, last, cx);
            this.update(cx, |c, _| c.selector = handle);
        });
    }

    /// The selector closed: `Some` with the picked region (recorded right away with
    /// `record`), `None` if cancelled.
    pub(crate) fn region_selected(&mut self, region: Option<region::Region>, record: bool, cx: &mut Context<Self>) {
        self.selector = None;
        if let Some(r) = region {
            self.region = Some(r);
            self.use_region = true;
            if let Some(i) = cursor::displays().iter().position(|d| d.id == r.display) {
                self.settings.display = i;
            }
        } else if self.region.is_none() {
            self.use_region = false;
        }
        self.art = None;
        self.recompute();
        if record && self.region.is_some() && matches!(self.stage, Stage::Idle | Stage::Error(_)) {
            self.start_recording(cx);
            cx.notify();
            return;
        }
        let main = self.main_window;
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, _| window.activate_window());
        });
        cx.notify();
    }

    fn camera_section(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.knob(Knob::Deadzone, "Deadzone margin", cx))
            .child(self.knob(Knob::Smoothing, "Smoothing", cx))
    }

    /// Cursor size and the click highlight.
    fn cursor_section(&self, cx: &mut Context<Self>) -> Div {
        const RIPPLE_COLORS: [u32; 5] = tk::content::RIPPLE;
        let click = self.style.click;
        let toggle = crate::ui::Switch::new("click-highlight")
            .checked(click.enabled)
            .label("Highlight clicks")
            .on_click(cx.listener(|this, v: &bool, _, cx| {
                this.style.click.enabled = *v;
                cx.notify();
            }));
        let colors = div().flex().gap_1p5().children(RIPPLE_COLORS.iter().enumerate().map(|(i, &v)| {
            let selected = color_hex(click.color) == v;
            div()
                .id(("click-color", i))
                .size(px(26.))
                .p(px(2.))
                .rounded(px(9.))
                .border_2()
                .border_color(rgb(if selected { tk::selected() } else { tk::surface() }))
                .cursor_pointer()
                .child(div().size_full().rounded_full().border_1().border_color(rgb(tk::line())).bg(rgb(v)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.style.click.color = hex_color(v);
                    cx.notify();
                }))
        }));
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.knob(Knob::Cursor, "Cursor size", cx))
            .child(toggle)
            .when(click.enabled, |d| {
                d.child(div().flex().items_center().justify_between().child(div().text_size(px(tk::T13)).child("Ripple color")).child(colors))
                    .child(self.knob(Knob::ClickSize, "Ripple size", cx))
                    .child(self.knob(Knob::ClickDuration, "Ripple duration", cx))
                    .child(note("Drawn from the recorded clicks (left and right), in the preview and every export."))
            })
    }

    fn background_section(&self, _: &mut Context<Self>) -> Div {
        div().child(self.bg_picker.clone())
    }

    fn frame_section(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.knob(Knob::Padding, "Padding", cx))
            .child(self.knob(Knob::Radius, "Corner radius", cx))
            .child(self.knob(Knob::ShadowBlur, "Shadow blur", cx))
            .child(self.knob(Knob::ShadowOpacity, "Shadow opacity", cx))
    }

    fn output_section(&self, cx: &mut Context<Self>) -> Div {
        let st = self.settings;
        let fps = ui::segmented(
            "fps",
            FPS_CHOICES
                .map(|f| {
                    let on: ui::OnClick = Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.fps = f;
                        cx.notify();
                    }));
                    (format!("{f} fps").into(), st.fps == f, on)
                })
                .into_iter()
                .collect(),
        );
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(field("Frame rate", fps))
            .child(field("Save folder", self.folder_button(cx)))
    }

    /// Where exports go; click to pick another folder.
    fn folder_button(&self, cx: &mut Context<Self>) -> gpui_kit::component::button::Button {
        ui::card_button("folder", cx)
            .rounded(px(tk::R_CONTROL))
            .w_full()
            .h(px(tk::BUTTON_H))
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folder(cx)))
            .child(
                div()
                    .w_full()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .text_size(px(tk::T13))
                    .child(div().truncate().child(display_path(&self.out_dir)))
                    .child(div().text_color(rgb(tk::text_soft())).child("Change")),
            )
    }
}

impl Render for Clipper {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Here and not only with the preview: closing a recording leads to a page without one.
        self.free_stale(window);
        // Something moves now (Play was pressed): the main loop picks up the pace.
        if self.next_beat() < self.beat {
            pulse::ring();
        }
        if let Some(n) = self.name_sync.take() {
            self.name_input.update(cx, |s, cx| s.set_value(n, window, cx));
        }
        if std::mem::take(&mut self.script_sync) {
            self.sync_script_inputs(window, cx);
        }
        self.focus_page(window, cx);
        let _ = cx.theme();
        let idle = matches!(self.stage, Stage::Idle);
        let free = matches!(self.stage, Stage::Idle | Stage::Review | Stage::Error(_));
        let welcome = match self.screen {
            Screen::Welcome(w) if idle => Some(w),
            _ => None,
        };
        let nav = welcome.is_none().then(|| nav::sidebar(Some(self.page(cx)), free, window, cx));
        let page = div().flex_1().min_w_0().h_full().relative().flex().flex_col();
        // The Library and the Image tools are views of their own, with their own keys.
        let page = match self.screen {
            Screen::Library if idle => page.child(self.library.clone()),
            Screen::Tools if idle => page.child(self.tools.clone()),
            _ => {
                let page = page
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_mouse_move(cx.listener(Self::on_drag_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_drag_end))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_drag_end));
                match self.screen {
                    Screen::Welcome(w) if idle => page.child(self.welcome_page(w, window, cx)),
                    Screen::Teleprompter if idle => page.child(self.teleprompter_page(window, cx)),
                    _ if idle => page.child(self.studio(window, cx)),
                    _ if self.export.open => page.child(self.export_page(window, cx)),
                    _ => page.child(self.edit_page(window, cx)),
                }
            }
        };
        div()
            .size_full()
            .relative()
            .flex()
            .bg(rgb(tk::void()))
            .text_color(rgb(tk::text()))
            .font_family(theme::font())
            .children(nav)
            .child(page)
            .children(self.header_overlays(cx))
            .children(self.update_toast(cx))
            .children(self.settings_card(window, cx))
    }
}

/// A panel section: a plain heading over its body, set off by a stone divider and space
/// (no boxes inside boxes).
fn section(title: &'static str, body: impl IntoElement) -> Div {
    ui::section(title, false, body)
}

/// Small label above a control.
fn field(label: &'static str, control: impl IntoElement) -> Div {
    div().flex().flex_col().gap(px(tk::S1 + 2.0)).child(ui::eyebrow(label)).child(control)
}

/// Hover label from an owned string.
fn tip_owned(text: String) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView {
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

/// Hover label for a picker tile.
fn tip(text: &'static str) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView {
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text).build(window, cx)
}

/// A `cols`-wide grid of picker tiles.
fn grid(cols: u16) -> Div {
    div().grid().grid_cols(cols).gap_2()
}

fn note(text: &str) -> Div {
    ui::hint(text.to_string())
}

/// `/Users/me/Movies/Clipper` → `~/Movies/Clipper`.
fn display_path(p: &Path) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match p.strip_prefix(&home) {
        Ok(rest) if !home.is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

// ---------- GPUI Kit components, styled for Clipper ----------

/// A secondary pill sized by the caller (`.small()`, `.xsmall()`): a line edge, white text.
fn button(id: &'static str, label: &'static str, _: &App) -> Button {
    Button::new(id).cursor_pointer().secondary().rounded_full().border_1().border_color(ui::hairline()).font_weight(FontWeight::SEMIBOLD).label(label)
}

/// Earlier versions kept hundreds of pictures of a recording next to it, for the preview.
fn tidy_preview(dir: &Path) {
    for e in std::fs::read_dir(dir.join("preview")).into_iter().flatten().flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.strip_suffix(".jpg").is_some_and(|n| n.len() == 5 && n.bytes().all(|b| b.is_ascii_digit())) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Closes the main window; Clipper keeps running in the menu bar.
fn close_to_menu_bar(clipper: &gpui_kit::Entity<Clipper>, window: &mut Window, cx: &mut App) {
    menubar::hide_window(window);
    menubar::set_dock_icon_visible(false);
    clipper.update(cx, |c, cx| c.release_memory(window, cx));
}

/// Dev (`--features snapshot`): `CLIPPER_SNAPSHOT=out.png` renders every window offscreen
/// after `CLIPPER_SNAPSHOT_DELAY` ms (default 3000) and quits: the main window to `out.png`,
/// others to `out-1.png`, `out-2.png`, ... No Screen Recording permission involved.
#[cfg(feature = "snapshot")]
fn snapshot(main: AnyWindowHandle, cx: &mut App) {
    let Some(out) = std::env::var_os("CLIPPER_SNAPSHOT").map(PathBuf::from) else { return };
    let delay = std::env::var("CLIPPER_SNAPSHOT_DELAY").ok().and_then(|v| v.parse().ok()).unwrap_or(3000u64);
    cx.spawn(async move |cx| {
        // A covered window gets no frames, so draw them here (animations play out).
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(delay) {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let _ = cx.update(|cx| {
                for w in cx.windows() {
                    let _ = w.update(cx, |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    });
                }
            });
        }
        // With CLIPPER_EDIT or CLIPPER_SELECT the input below goes to the image editor's or the
        // region selector's window.
        let out_main = main;
        let main = if std::env::var_os("CLIPPER_EDIT").is_some() || std::env::var_os("CLIPPER_SELECT").is_some() { cx.update(|cx| cx.windows().into_iter().rfind(|w| *w != main)).unwrap_or(main) } else { main };
        // CLIPPER_SNAPSHOT_SCROLL=x,y,dy[,dx][;...]: scrolls (points; dx sideways) into the main
        // window before the capture, to check scroll areas.
        if let Ok(spec) = std::env::var("CLIPPER_SNAPSHOT_SCROLL") {
            for one in spec.split(';') {
                let v: Vec<f32> = one.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                if !(3..=4).contains(&v.len()) {
                    continue;
                }
                let dx = v.get(3).copied().unwrap_or(0.0);
                for _ in 0..20 {
                    let _ = cx.update(|cx| {
                        let _ = main.update(cx, |_, window, cx| {
                            let ev = gpui::ScrollEvent {
                                position: point(px(v[0]), px(v[1])),
                                delta: gpui::ScrollDelta::Pixels(point(px(dx / 20.0), px(v[2] / 20.0))),
                                ..Default::default()
                            };
                            window.dispatch_event(gpui::PlatformInput::Scroll(ev), cx);
                            window.refresh();
                            window.draw(cx).clear(cx);
                        });
                    });
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                }
            }
        }
        // CLIPPER_SNAPSHOT_CLICK=x,y[;x,y...]: left clicks (points) in the main window.
        if let Ok(spec) = std::env::var("CLIPPER_SNAPSHOT_CLICK") {
            for one in spec.split(';') {
                let v: Vec<f32> = one.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                if v.len() != 2 {
                    continue;
                }
                let at = point(px(v[0]), px(v[1]));
                let _ = cx.update(|cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        window.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at, ..Default::default() }), cx);
                        window.dispatch_event(
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() }),
                            cx,
                        );
                        window.dispatch_event(
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() }),
                            cx,
                        );
                    });
                });
                for _ in 0..30 {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                    let _ = cx.update(|cx| {
                        for w in cx.windows() {
                            let _ = w.update(cx, |_, window, cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                            });
                        }
                    });
                }
            }
        }
        // CLIPPER_SNAPSHOT_KEYS=s;b;space;cmd-z: key presses in the main window, each one
        // like a real press (the focused element's bindings and key handlers, then the text
        // field if nothing took it).
        if let Ok(spec) = std::env::var("CLIPPER_SNAPSHOT_KEYS") {
            // `parse` wants a 'static str; this is a one-shot debug run, so leak the spec.
            let spec: &'static str = spec.leak();
            let keys: Vec<gpui::Keystroke> = spec.split(';').filter_map(|k| gpui::Keystroke::parse(k).ok()).collect();
            for ks in keys {
                let _ = cx.update(|cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        window.dispatch_keystroke(ks, cx);
                        window.refresh();
                        window.draw(cx).clear(cx);
                    });
                });
                cx.background_executor().timer(Duration::from_millis(32)).await;
            }
        }
        // CLIPPER_SNAPSHOT_DRAG=x0,y0,x1,y1[;...]: left-button drags (points) in the main
        // window: press, 12 moves with the button held, release.
        if let Ok(spec) = std::env::var("CLIPPER_SNAPSHOT_DRAG") {
            for one in spec.split(';') {
                let v: Vec<f32> = one.split(',').filter_map(|n| n.trim().parse().ok()).collect();
                if v.len() != 4 {
                    continue;
                }
                let at = |f: f32| point(px(v[0] + (v[2] - v[0]) * f), px(v[1] + (v[3] - v[1]) * f));
                let _ = cx.update(|cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        window.dispatch_event(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: at(0.0), ..Default::default() }), cx);
                        window.dispatch_event(
                            gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button: MouseButton::Left, position: at(0.0), click_count: 1, ..Default::default() }),
                            cx,
                        );
                        window.refresh();
                        window.draw(cx).clear(cx);
                    });
                });
                for s in 1..=12 {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                    let _ = cx.update(|cx| {
                        let _ = main.update(cx, |_, window, cx| {
                            let ev = gpui::MouseMoveEvent { position: at(s as f32 / 12.0), pressed_button: Some(MouseButton::Left), ..Default::default() };
                            window.dispatch_event(gpui::PlatformInput::MouseMove(ev), cx);
                            window.refresh();
                            window.draw(cx).clear(cx);
                        });
                    });
                }
                let _ = cx.update(|cx| {
                    let _ = main.update(cx, |_, window, cx| {
                        window.dispatch_event(
                            gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button: MouseButton::Left, position: at(1.0), click_count: 1, ..Default::default() }),
                            cx,
                        );
                        window.refresh();
                        window.draw(cx).clear(cx);
                    });
                });
                // Let the preview's layers catch up (they re-render in the background).
                for _ in 0..40 {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                    let _ = cx.update(|cx| {
                        let _ = main.update(cx, |_, window, cx| {
                            window.refresh();
                            window.draw(cx).clear(cx);
                        });
                    });
                }
            }
        }
        let _ = cx.update(|cx| {
            let mut others = 0;
            for w in cx.windows() {
                let path = if w == out_main {
                    out.clone()
                } else {
                    others += 1;
                    out.with_file_name(format!("{}-{others}.png", out.file_stem().unwrap_or_default().to_string_lossy()))
                };
                match w.update(cx, |_, window, _| window.render_to_image()) {
                    Ok(Ok(img)) => {
                        let _ = img.save(&path);
                        eprintln!("snapshot: {}", path.display());
                    }
                    other => eprintln!("snapshot failed for {}: {:?}", path.display(), other.err()),
                }
            }
            cx.quit();
        });
    })
    .detach();
}

/// Dev only: `CLIPPER_DEMO=1 cargo run` drives a scripted session (record, pause, mute +
/// resume, stop) so the control bar flow can be checked without clicking.
#[cfg(debug_assertions)]
fn demo(clipper: gpui_kit::Entity<Clipper>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let ex = cx.background_executor().clone();
        let wait = |ms| ex.timer(Duration::from_millis(ms));
        let _ = clipper.update(cx, |c, cx| c.start_recording(cx));
        while clipper.update(cx, |c, _| !matches!(c.stage, Stage::Recording)) {
            wait(100).await;
        }
        eprintln!("demo: recording");
        wait(3000).await;
        eprintln!("demo: pause");
        let _ = clipper.update(cx, |c, cx| c.toggle_pause(cx));
        wait(3000).await;
        eprintln!("demo: mute + resume");
        let _ = clipper.update(cx, |c, cx| {
            c.toggle_mute(cx);
            c.toggle_pause(cx);
        });
        wait(3000).await;
        eprintln!("demo: stop");
        let _ = clipper.update(cx, |c, cx| c.stop_recording(cx));
        if std::env::var_os("CLIPPER_EXPORT").is_some() {
            while clipper.update(cx, |c, _| !matches!(c.stage, Stage::Review)) {
                wait(100).await;
            }
            let _ = clipper.update(cx, |c, cx| {
                c.export_opts.gif = true;
                c.export_opts.webp = true;
                c.open_export(cx);
            });
        }
    })
    .detach();
}

fn main() {
    // Before anything else: Velopack may be starting the app just to finish an install.
    updater::startup();
    // ffmpeg: the copy bundled next to the executable (Clipper.app/Contents/MacOS) first, then
    // Homebrew's (an app opened from Finder doesn't get the shell's PATH).
    let path = std::env::var("PATH").unwrap_or_default();
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.to_string_lossy().to_string()));
    let bundled = exe_dir.filter(|d| std::path::Path::new(d).join("ffmpeg").exists());
    let extra = bundled
        .iter()
        .map(String::as_str)
        .chain(["/opt/homebrew/bin", "/usr/local/bin"])
        .filter(|d| !path.split(':').any(|p| p == *d))
        .collect::<Vec<_>>()
        .join(":");
    if !extra.is_empty() {
        // SAFETY: at the very start of main, before any other thread exists.
        unsafe { std::env::set_var("PATH", if path.is_empty() { extra } else { format!("{extra}:{path}") }) };
    }
    // Packaging: `Clipper --write-iconset DIR` writes the app icon at every size `iconutil` needs.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--write-iconset") {
        let dir = PathBuf::from(args.get(2).expect("--write-iconset DIR"));
        std::fs::create_dir_all(&dir).expect("create iconset dir");
        for size in [16u32, 32, 128, 256, 512] {
            mascot::icon(size).save(dir.join(format!("icon_{size}x{size}.png"))).expect("write icon");
            mascot::icon(size * 2).save(dir.join(format!("icon_{size}x{size}@2x.png"))).expect("write icon");
        }
        return;
    }
    // Recordings stay in Clipper's own folder until exported (older versions kept them in
    // the save folder).
    recorder::migrate_recordings();
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    // Clicking the Dock icon (or opening Clipper.app again) while it lives in the menu bar
    // brings the main window back, like the menu's Open Clipper.
    app.on_reopen(|_| menubar::request(menubar::Action::Open));
    app.run(|cx: &mut App| {
        gpui_kit::init(cx);
        theme::init(cx);

        let bounds = Bounds::centered(None, crate::theme::initial_size(), cx);
        let main = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(APP_NAME.into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(18.), px(19.))),
                }),
                is_resizable: true,
                // Room for the panel, a usable preview and the timeline.
                window_min_size: Some(size(px(tk::MIN_W), px(tk::MIN_H))),
                ..Default::default()
            },
            cx,
            |window, cx| {
                let handle = window.window_handle();
                cx.new(|cx| Clipper::new(handle, window, cx))
            },
        )
        .expect("failed to open window");
        mascot::set_dock_icon(cx);
        nav::register(main.1.downgrade(), main.0, cx);
        main.1.update(cx, |c, cx| {
            c.init_screenshots(cx);
            if permissions::first_launch() {
                c.show_welcome(cx);
            }
        });
        // A downloaded update is installed on the way out, unless something is still going on.
        // Then what's still rendering is stopped, and its half-made files go.
        let clipper = main.1.clone();
        cx.on_app_quit(move |cx| {
            clipper.update(cx, |c, cx| c.update_on_quit(cx));
            // After the updater, which has to see a running export as still going on.
            children::quit();
            async {}
        })
        .detach();
        #[cfg(feature = "snapshot")]
        {
            snapshot(main.0, cx);
            memory::walk::start(main.0, main.1.clone(), cx);
        }
        // Quit with the main window (not when the control bar closes).
        #[cfg(debug_assertions)]
        if std::env::var_os("CLIPPER_DEMO").is_some() {
            demo(main.1.clone(), cx);
        }
        // Dev: CLIPPER_BAR=1 shows the recording control bar without recording.
        #[cfg(debug_assertions)]
        if std::env::var_os("CLIPPER_BAR").is_some() {
            let clipper = main.1.clone();
            cx.defer(move |cx| {
                let _ = control_bar::open(clipper, true, cx);
            });
        }
        // Dev only: open on a settings tab / background type for screenshots.
        #[cfg(debug_assertions)]
        {
            let tab = std::env::var("CLIPPER_PANEL").ok();
            let bg = std::env::var("CLIPPER_BG").ok();
            let _ = main.1.update(cx, |c, cx| {
                let named = |p: &Panel| match p {
                    Panel::Layout => "layout".to_string(),
                    Panel::Output => "output".to_string(),
                    p => p.label().to_lowercase(),
                };
                if let Some(p) = Panel::ALL.into_iter().find(|p| Some(named(p)) == tab) {
                    c.panel = p;
                }
                // CLIPPER_BG=gradient|animated|image|color picks a background type.
                let pick = match bg.as_deref() {
                    Some("animated") => Some(backgrounds::Background::Animated(backgrounds::presets::animated()[0].anim.clone())),
                    Some("image") => Some(backgrounds::Background::Image(backgrounds::ImageBg::new(backgrounds::ImageSource::Builtin(0)))),
                    Some("color") => Some(backgrounds::Background::Solid { color: [0xf2, 0xf2, 0xf4], grain: 0.0 }),
                    Some("gradient") => Some(backgrounds::Background::default()),
                    _ => None,
                };
                if let Some(b) = pick {
                    c.style.bg = b.clone();
                    c.bg_picker.update(cx, |p, cx| p.set_background(b, cx));
                }
                // CLIPPER_RATIO=16:9, CLIPPER_PLACEMENT=circle|square|split (shows the
                // webcam spot without turning the camera on).
                if std::env::var("CLIPPER_RATIO").as_deref() == Ok("16:9") {
                    c.layout.set_ratio(layout::Ratio::Landscape);
                }
                let side = if c.layout.ratio == layout::Ratio::Portrait { layout::Side::Top } else { layout::Side::Left };
                let placement = match std::env::var("CLIPPER_PLACEMENT").as_deref() {
                    Ok("circle") => Some(layout::Placement::FALLBACK),
                    Ok("square") => Some(layout::Placement::Float(layout::Shape::Card, layout::Corner::TopRight)),
                    Ok("split") => Some(layout::Placement::Split(side)),
                    _ => None,
                };
                if std::env::var_os("CLIPPER_SELECT").is_some() {
                    c.open_selector(cx);
                }
                if std::env::var_os("CLIPPER_CAPTIONS").is_some() {
                    c.cap.enabled = true;
                }
                // CLIPPER_ISLAND=preview|cycle: the teleprompter preview at launch (with a sample
                // script when there's none; pair with CLIPPER_PROMPTER_FILE). `cycle` keeps
                // morphing through the states, for the capture and frame-drop tests.
                if let Ok(mode) = std::env::var("CLIPPER_ISLAND") {
                    c.prompter_on = true;
                    if c.prompter.active_text().is_none() {
                        c.prompter.add("Sample", teleprompter::SAMPLE);
                        c.prompter_rev += 1;
                        c.script_sync = true;
                    }
                    c.toggle_preview(cx);
                    // `end`: shows the script, then "Saved" and leaves (as when a recording stops).
                    if mode == "end" {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(Duration::from_millis(1500)).await;
                            let _ = this.update(cx, |c, cx| {
                                if let Some((_, e)) = &c.island {
                                    e.update(cx, |i, cx| i.send(island::machine::Event::Stop, true, cx));
                                }
                            });
                        })
                        .detach();
                    }
                    if mode == "cycle" {
                        cx.spawn(async move |this, cx| {
                            use island::machine::Event::*;
                            let steps = [(Toggle, 1400), (Toggle, 1600), (Start { secs: 3 }, 3200), (Go, 1800), (Toggle, 1200), (Toggle, 1600)];
                            for (event, ms) in steps.into_iter().cycle() {
                                cx.background_executor().timer(Duration::from_millis(ms)).await;
                                if this.update(cx, |c, cx| c.island_send(event, cx)).is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                    }
                }
                // CLIPPER_OPEN=<session dir>: opens a saved recording in the editor (its raw,
                // cursor track, webcam and captions); with CLIPPER_EXPORT, on the Export dialog.
                if let Some(dir) = std::env::var_os("CLIPPER_OPEN").map(PathBuf::from) {
                    c.open_session(dir, std::env::var_os("CLIPPER_EXPORT").is_some(), cx);
                    // CLIPPER_EDIT_DEMO: a few cuts once it's open, to look at the timeline.
                    if std::env::var_os("CLIPPER_EDIT_DEMO").is_some() {
                        cx.spawn(async move |this, cx| {
                            while this.update(cx, |c, _| !matches!(c.stage, Stage::Review)).unwrap_or(false) {
                                cx.background_executor().timer(Duration::from_millis(100)).await;
                            }
                            let _ = this.update(cx, |c, cx| {
                                for t in [2.0, 4.0, 7.0] {
                                    c.playhead = t;
                                    c.split_at_playhead();
                                }
                                c.edit_sel = Some(1);
                                c.delete_segment();
                                c.edit_sel = Some(2);
                                c.seek_output(1.0);
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    // CLIPPER_BLUR_DEMO: a blur, a pixelate and a solid box (two overlapping),
                    // the first selected, paused inside them. Not saved.
                    if std::env::var_os("CLIPPER_BLUR_DEMO").is_some() {
                        cx.spawn(async move |this, cx| {
                            while this.update(cx, |c, _| !matches!(c.stage, Stage::Review)).unwrap_or(false) {
                                cx.background_executor().timer(Duration::from_millis(100)).await;
                            }
                            let _ = this.update(cx, |c, cx| {
                                let a = |x, y, w, h| redact::Area { x, y, w, h };
                                let mut list = vec![redact::Redaction::new(0.5, 3.5, a(0.3, 0.2, 0.35, 0.18)), redact::Redaction::new(1.0, 4.0, a(0.2, 0.55, 0.25, 0.2)), redact::Redaction::new(4.0, 6.0, a(0.6, 0.6, 0.2, 0.1))];
                                list[1].effect = redact::Effect::Pixelate;
                                list[2].effect = redact::Effect::Solid;
                                c.blurs = list;
                                c.select_blur(Some(0));
                                c.playing = false;
                                c.playhead = 1.5;
                                c.keep_playhead_in_edit();
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                }
                // Dev: open on the recording setup (CLIPPER_STUDIO=1), as before the Library.
                // CLIPPER_PAGE=welcome|screenshots|tools|teleprompter: start on that page.
                match std::env::var("CLIPPER_PAGE").as_deref() {
                    Ok("welcome") => c.show_welcome(cx),
                    Ok("screenshots") => c.go_to(nav::Page::Screenshots, cx),
                    Ok("tools") => c.go_to(nav::Page::Tools, cx),
                    Ok("teleprompter") => c.go_to(nav::Page::Teleprompter, cx),
                    _ => {}
                }
                // CLIPPER_UPDATE=idle|checking|downloading|ready|offered|uptodate|offline|damaged:
                // a made-up update, to look at the Settings card, the toast and the dot.
                if let Ok(state) = std::env::var("CLIPPER_UPDATE") {
                    c.updates.pretend(&state);
                }
                // CLIPPER_SETTINGS=1: the Settings card is open.
                if std::env::var_os("CLIPPER_SETTINGS").is_some() {
                    c.header_menu = HeaderMenu::Settings;
                }
                if std::env::var_os("CLIPPER_STUDIO").is_some() || std::env::var_os("CLIPPER_PANEL").is_some() || std::env::var_os("CLIPPER_SELECT").is_some() {
                    c.screen = Screen::Studio;
                }
                // CLIPPER_FAKE_CAPTIONS=<session dir>: that session's captions, repeated into a
                // long list (nothing is saved: there's no recording).
                if let Some(dir) = std::env::var_os("CLIPPER_FAKE_CAPTIONS") {
                    if let Some(mut caps) = captions::Captions::load(std::path::Path::new(&dir)) {
                        let one = caps.lines.clone();
                        let span = one.last().map(|c| c.end).unwrap_or(1.0);
                        for k in 1..5 {
                            caps.lines.extend(one.iter().cloned().map(|mut c| {
                                c.start += span * k as f64;
                                c.end += span * k as f64;
                                c
                            }));
                        }
                        c.cap.enabled = true;
                        c.captions = Some(caps);
                    }
                }
                if let Some(m) = std::env::var("CLIPPER_CAP_MODEL").ok().and_then(|id| models::by_id(&id)) {
                    c.cap.model = m;
                }
                // Dev overrides above aren't the user's choice: don't save them.
                c.cap_saved = c.cap.saved();
                if let Some(v) = std::env::var("CLIPPER_SPLIT").ok().and_then(|v| v.parse().ok()) {
                    c.layout.split = v;
                }
                if let Some(p) = placement {
                    c.layout.placement = p;
                    c.webcam.enabled = true;
                    c.live = webcam::LivePreview::Failed; // placeholder only
                    // A red|blue test card in place of the camera.
                    if std::env::var_os("CLIPPER_FAKE_CAM").is_some() {
                        let card = image::RgbaImage::from_fn(320, 180, |x, y| {
                            let ring = ((x as i32 - 160).pow(2) + (y as i32 - 90).pow(2)) < 60 * 60;
                            match (ring, x < 160) {
                                (true, _) => image::Rgba([255, 255, 255, 255]),
                                (false, true) => image::Rgba([255, 0, 0, 255]), // BGRA: blue
                                (false, false) => image::Rgba([0, 0, 255, 255]), // BGRA: red
                            }
                        });
                        c.live_frame = Some(webcam::frame_image(card));
                    }
                }
            });
        }
        // Closing the main window keeps Clipper running in the menu bar (Quit is in its menu
        // and ⌘Q).
        let clipper = main.1.clone();
        let _ = main.0.update(cx, |_, window, cx| {
            window.on_window_should_close(cx, move |window, cx| {
                close_to_menu_bar(&clipper, window, cx);
                false
            });
        });
        // Dev: CLIPPER_NO_ACTIVATE opens without taking focus from other apps.
        if std::env::var_os("CLIPPER_NO_ACTIVATE").is_none() {
            cx.activate(true);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// End-to-end: records 3s of the real screen and exports each background type at both
    /// output sizes. Run with `cargo test -- --ignored --nocapture` (needs Screen Recording permission).
    #[test]
    #[ignore]
    fn record_and_export() {
        let r = Recorder::start(false).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let rec = r.stop().unwrap();
        println!("raw {}x{} {:.2}s, {} cursor samples", rec.width, rec.height, rec.duration, rec.samples.len());
        assert!(!rec.samples.is_empty());
        let reel = reel::Reel::open(&rec, false).unwrap();
        reel.ready(rec.duration / 2.0, Duration::from_secs(5));
        assert!(reel.settled(rec.duration / 2.0));
        let out_dir = rec.dir.join("exports");
        // A gradient, a built-in image and a solid color, at both resolutions.
        let backgrounds = [
            backgrounds::Background::default(),
            backgrounds::Background::Image(backgrounds::ImageBg::new(backgrounds::ImageSource::Builtin(0))),
            backgrounds::Background::Solid { color: [20, 20, 20], grain: 0.0 },
        ];
        for (kind, res) in backgrounds.into_iter().zip([Res::P1080, Res::P720, Res::P1080]) {
            let style = Style { bg: kind.clone(), ..Style::default() };
            let layout = Layout { res, ..Layout::default() };
            let output = layout.canvas();
            let path = camera::compute_with(
                &rec.samples,
                rec.width,
                rec.height,
                rec.duration,
                layout.frame(&style, false).screen.aspect(),
                FollowConfig::default(),
            );
            let out = export::export(&rec, &path, &style, &layout, true, recorder::FPS, &out_dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();
            assert!(out.starts_with(&out_dir));
            assert!(out.file_name().unwrap().to_string_lossy().starts_with("clip_"));
            let (w, h, d) = recorder::probe(&out).unwrap();
            assert_eq!((w, h), output);
            println!("{:?} -> {}x{} {:.2}s crop {}x{} {}", kind, w, h, d, path.crop_w, path.crop_h, out.display());
        }
    }
}
