//! Light and dark palettes, and which one is showing.
//!
//! Every UI color comes from here through a semantic token (`tk::text()`, `tk::card()`, …),
//! never a raw hex in a view, so a theme switch repaints the whole app. The choice is
//! System / Light / Dark; System follows macOS and updates live. The kit's component theme
//! (buttons, switches, sliders, popovers) is mapped from the same palette in `apply`.
//!
//! Surfaces that always sit on dark pixels (the recording pill, the region selector over the
//! screen, video overlays) use `DARK` directly so they read the same in both themes.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, WindowAppearance, hsla, px, rgb};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// What the user picked in Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

// Kept for the light theme's return (dark only this release, no picker).
#[allow(dead_code)]
impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }

    fn parse(s: &str) -> Appearance {
        match s.trim() {
            "light" => Appearance::Light,
            "dark" => Appearance::Dark,
            _ => Appearance::System,
        }
    }
}

/// One theme's semantic colors (0xRRGGBB). Neutrals carry no hue; orange is the one accent
/// (the primary action, what's active, progress), always with dark ink on it; the hero band
/// is a deep brown of the same hue.
#[derive(Debug)]
pub struct Palette {
    /// App background, and the fill of chips and controls inside a card.
    pub void: u32,
    /// Menus, popovers and dialogs.
    pub surface: u32,
    /// Cards and control tracks.
    pub card: u32,
    /// Hover, the current page in the sidebar, small buttons.
    pub raised: u32,
    /// Pressed fills.
    pub pressed: u32,
    /// 1 px dividers.
    pub line: u32,
    /// Edges of outlined buttons, inputs and floating surfaces; switch and progress tracks.
    pub line_strong: u32,
    pub text: u32,
    pub text_soft: u32,
    /// Placeholders and disabled text.
    pub text_faint: u32,
    /// The accent fill (`on_accent` ink on it) and accent text and icons on dark.
    pub accent: u32,
    /// Lighter accent: hover, and small accent text.
    pub accent_soft: u32,
    /// Accent text on a white tile.
    pub accent_deep: u32,
    /// Text and icons on an accent fill.
    pub on_accent: u32,
    /// The recording dot and Stop.
    pub rec: u32,
    pub success: u32,
    pub warning: u32,
    pub error: u32,
    /// Soft fill behind warnings, a muted microphone and destructive confirms.
    pub warning_bg: u32,
    /// Zoom blocks on the timeline when not selected.
    pub zoom_bg: u32,
    pub zoom_line: u32,
    /// The hero band: its fill, edges, chips, and its three text strengths.
    pub hero: u32,
    pub hero_line: u32,
    pub hero_chip: u32,
    pub hero_chip_text: u32,
    pub hero_text: u32,
    pub hero_faint: u32,
    /// Strength of the soft shadow (popovers and the tool pill only).
    pub shadow: f32,
}

pub const DARK: Palette = Palette {
    void: 0x161616,
    surface: 0x1c1c1c,
    card: 0x222222,
    raised: 0x262626,
    pressed: 0x333333,
    line: 0x262626,
    line_strong: 0x3a3a3a,
    text: 0xf5f5f5,
    text_soft: 0xa3a3a3,
    text_faint: 0x8a8a8a,
    accent: 0xff6039,
    accent_soft: 0xff8566,
    accent_deep: 0xc2401c,
    on_accent: 0x161616,
    rec: 0xff6039,
    success: 0xff6039,
    warning: 0xffd3c6,
    error: 0xff8566,
    warning_bg: 0x5a2a1c,
    zoom_bg: 0x5a2a1c,
    zoom_line: 0x6b3a2b,
    hero: 0x3a1c13,
    hero_line: 0x6b3a2b,
    hero_chip: 0x5a2a1c,
    hero_chip_text: 0xffd3c6,
    hero_text: 0xf0d9d0,
    hero_faint: 0xe0b9ad,
    shadow: 1.0,
};

/// Kept ready for a light theme later; this release shows `DARK` only.
pub const LIGHT: Palette = Palette {
    void: 0xffffff,
    surface: 0xfafafa,
    card: 0xf2f2f2,
    raised: 0xe8e8e8,
    pressed: 0xdcdcdc,
    line: 0xe5e5e5,
    line_strong: 0xcfcfcf,
    text: 0x161616,
    text_soft: 0x5c5c5c,
    text_faint: 0x757575,
    accent: 0xff6039,
    accent_soft: 0xc2401c,
    accent_deep: 0xc2401c,
    on_accent: 0x161616,
    rec: 0xff6039,
    success: 0xc2401c,
    warning: 0x8a3a1e,
    error: 0xb53a18,
    warning_bg: 0xffe3da,
    zoom_bg: 0xffd3c6,
    zoom_line: 0xffb39e,
    hero: 0x3a1c13,
    hero_line: 0x6b3a2b,
    hero_chip: 0x5a2a1c,
    hero_chip_text: 0xffd3c6,
    hero_text: 0xf0d9d0,
    hero_faint: 0xe0b9ad,
    shadow: 0.35,
};

/// Fixed colors that are not theme dependent: the selection handles drawn over the user's
/// pixels, and plain white for marks that must read on any image.
pub const WHITE: u32 = 0xffffff;
/// The light pill (the selected tab, the pick bar) and the ink on it, in every theme.
pub const PAPER: u32 = 0xf5f5f5;
pub const PAPER_PRESSED: u32 = 0xe0e0e0;
pub const PAPER_SOFT: u32 = 0x525252;
pub const INK: u32 = 0x161616;
/// Selection handles and marquee drawn on the user's image: the accent.
pub const SELECTION: u32 = 0xff6039;

/// Snap guides drawn over the user's image in the editor (content-facing, not chrome).
pub const GUIDE: u32 = 0xff2d92;
/// Text over video frames (the preview's loading note).
pub const ON_VIDEO: u32 = 0xc7c7cc;

/// The recording island and teleprompter: true black with white text in every theme (it
/// floats over any app). Text and dimmed text keep 7:1 on `BG`; the accent is its recording
/// dot, its progress and its main control.
pub mod island {
    pub const BG: u32 = 0x000000;
    pub const TEXT: u32 = 0xffffff;
    pub const TEXT_DIM: u32 = 0xa3a3a3;
    /// The recording dot, the main control and the "Saved" tick, and what's drawn on it.
    pub const ACCENT: u32 = 0xff6039;
    pub const ON_ACCENT: u32 = 0x161616;
    /// Edge against black screens.
    pub const LINE: u32 = 0x333333;
    /// Control fills on the island: resting and hover, pressed.
    pub const HOVER: u32 = 0x1c1c1c;
    pub const PRESSED: u32 = 0x333333;
    /// Strongest shadow alpha under the expanded island.
    pub const SHADOW: f32 = 0.45;
}

/// Swatches the user picks for their content (not interface colors). They live here so the
/// views hold no hex values.
pub mod content {
    /// Click ripple colors.
    pub const RIPPLE: [u32; 5] = [0xa4f47c, 0xffffff, 0xfacc15, 0x22d3ee, 0xf472b6];
    /// Caption text and pill colors.
    pub const CAPTION_TEXT: [u32; 6] = [0xffffff, 0xfacc15, 0xa4f47c, 0x22d3ee, 0xf472b6, 0x0a0a0b];
    pub const CAPTION_PILL: [u32; 5] = [0x000000, 0x18181a, 0xffffff, 0x1e3a8a, 0x7c3aed];
    /// Webcam border colors.
    pub const CAM_BORDER: [u32; 5] = [0xffffff, 0x0a0a0b, 0xa4f47c, 0x22d3ee, 0xf472b6];
    /// Solid backgrounds.
    pub const SOLIDS: [[u8; 3]; 14] = [
        [0xf2, 0xf2, 0xf4],
        [0xff, 0xff, 0xff],
        [0x0a, 0x0a, 0x0b],
        [0x1c, 0x1c, 0x1f],
        [0xa4, 0xf4, 0x7c],
        [0x30, 0xd1, 0x58],
        [0x0a, 0x84, 0xff],
        [0x5e, 0x5c, 0xe6],
        [0xbf, 0x5a, 0xf2],
        [0xff, 0x37, 0x5f],
        [0xff, 0x9f, 0x0a],
        [0xff, 0xd6, 0x0a],
        [0xfb, 0xe2, 0xd5],
        [0xd8, 0xe7, 0xf5],
    ];
    /// Annotation colors in the image editor (arrows, shapes, text).
    pub const ANNOTATION: [[u8; 4]; 12] = [
        [0xff, 0x60, 0x39, 255],
        [0xff, 0xff, 0xff, 255],
        [0x16, 0x16, 0x16, 255],
        [0xfa, 0xcc, 0x15, 255],
        [0x7c, 0xf4, 0x7c, 255],
        [0x22, 0xd3, 0xee, 255],
        [0xf4, 0x72, 0xb6, 255],
        [0xff, 0x3b, 0x30, 255],
        [0x30, 0xd1, 0x58, 255],
        [0x0a, 0x84, 0xff, 255],
        [0xbf, 0x5a, 0xf2, 255],
        [0x8e, 0x8e, 0x93, 255],
    ];
    /// Highlighter colors.
    pub const HIGHLIGHT: [[u8; 4]; 5] = [[0xff, 0xe6, 0x00, 255], [0x7c, 0xf4, 0x7c, 255], [0xff, 0x8a, 0xd8, 255], [0x7c, 0xd4, 0xff, 255], [0xff, 0xb3, 0x47, 255]];
    /// The star on a favorite image.
    pub const FAVORITE: u32 = 0xffd60a;
}

// ---------- type, radius, spacing, motion ----------

/// Type scale (Inter). 12 captions and details, 13 secondary, 14 body and buttons, 16 page
/// titles in the header, 17 tiles, 20 section titles, then the hero headlines (36 to 46,
/// semibold, tight). Headings use `display()`, the same Inter with the tight tracking built
/// into the font (GPUI has no letter spacing).
pub const T11: f32 = 11.0;
pub const T12: f32 = 12.0;
pub const T13: f32 = 13.0;
pub const T14: f32 = 14.0;
pub const T15: f32 = 15.0;
pub const T16: f32 = 16.0;
pub const T17: f32 = 17.0;
pub const T20: f32 = 20.0;
pub const T25: f32 = 25.0;
pub const T32: f32 = 32.0;
pub const T36: f32 = 36.0;
pub const T40: f32 = 40.0;
pub const T44: f32 = 44.0;
pub const T46: f32 = 46.0;
/// Headline line height (× size).
pub const HEADLINE_LEADING: f32 = 1.03;

/// The UI font, its tighter cut for headings, and the fallback when they can't load.
pub const FONT: &str = "Inter";
pub const FONT_DISPLAY: &str = "Inter Clipper Display";
pub const FONT_FALLBACK: &str = ".SystemUIFont";

/// Radius hierarchy: the live preview, cards and the hero, tiles and pictures, inputs.
/// Buttons, chips, tabs and the tool bar are pills (`rounded_full`).
pub const R_STAGE: f32 = 28.0;
/// A picture that fills most of its stage (the editor's preview).
pub const R_PICTURE: f32 = 24.0;
pub const R_PANEL: f32 = 20.0;
pub const R_TILE: f32 = 14.0;
pub const R_CONTROL: f32 = 12.0;

/// Spacing on a 4 px base.
pub const S1: f32 = 4.0;
pub const S2: f32 = 8.0;
pub const S3: f32 = 12.0;
pub const S4: f32 = 16.0;
pub const S5: f32 = 20.0;
pub const S6: f32 = 24.0;
pub const S7: f32 = 28.0;
pub const S8: f32 = 32.0;

/// Fixed sizes of the shell: the sidebar (and its icon rail on a narrow window), the page
/// header, the column on the right, and the page's side margin.
pub const NAV_W: f32 = 232.0;
pub const RAIL_W: f32 = 76.0;
/// Below this window width the sidebar is the icon rail.
pub const RAIL_BELOW: f32 = 1240.0;
pub const HEADER_H: f32 = 80.0;
pub const ASIDE_W: f32 = 340.0;
pub const PAGE_X: f32 = 32.0;
/// Pill button heights: the one big Record button, primary, secondary, and small ones.
pub const BUTTON_XL: f32 = 52.0;
pub const BUTTON_H: f32 = 44.0;
pub const BUTTON_M: f32 = 40.0;
pub const CONTROL_H: f32 = 32.0;
pub const TOOL_BTN: f32 = 42.0;
/// The floating tool pill over the screenshot editor's canvas.
pub const PILL_H: f32 = 56.0;
/// Icons: 18 px on their own, 16 px next to a label and in small controls.
pub const ICON: f32 = 18.0;
pub const ICON_SM: f32 = 16.0;
/// Room at the top left for the traffic lights, above the sidebar's logo.
pub const TRAFFIC_H: f32 = 52.0;
/// Smallest window the layout is designed for.
pub const MIN_W: f32 = 1100.0;
pub const MIN_H: f32 = 680.0;

/// A new window's size: 1440 × 940, or `CLIPPER_SIZE=WxH` in debug builds (to check the
/// layout at the minimum size).
pub fn initial_size() -> gpui_kit::Size<gpui_kit::Pixels> {
    #[cfg(debug_assertions)]
    if let Some((w, h)) = std::env::var("CLIPPER_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
    }) {
        return gpui_kit::size(px(w.max(MIN_W)), px(h.max(MIN_H)));
    }
    gpui_kit::size(px(1440.), px(940.))
}

/// Motion (`src/motion.rs` has the rules). How long: a hover fade, anything leaving, a menu or
/// dialog coming in, the selected pill sliding over, a card arriving, a toast, and the welcome
/// page's entrance.
pub const HOVER_MS: u64 = 120;
pub const EXIT_MS: u64 = 140;
pub const PANEL_MS: u64 = 180;
pub const GLIDE_MS: u64 = 200;
pub const CARD_MS: u64 = 240;
pub const TOAST_MS: u64 = 300;
pub const WELCOME_MS: u64 = 500;
/// How far: a menu out of its button, and a dialog, bar or card into place. A toast comes its
/// own height.
pub const SHIFT: f32 = 4.0;
pub const RISE: f32 = 8.0;
pub const TOAST_H: f32 = 44.0;
/// A control while it's pressed. (GPUI can't scale it down.)
pub const PRESSED: f32 = 0.8;

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

/// macOS "Reduce motion": read once off the UI thread at startup.
pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

fn read_reduce_motion(cx: &mut App) {
    // Dev: CLIPPER_REDUCE_MOTION=1 acts as if the system setting were on (the kit's own controls
    // read that setting themselves).
    if cfg!(debug_assertions) && std::env::var_os("CLIPPER_REDUCE_MOTION").is_some() {
        REDUCE_MOTION.store(true, Ordering::Relaxed);
        cx.set_reduce_motion(true);
        return;
    }
    std::thread::spawn(|| {
        let on = std::process::Command::new("defaults")
            .args(["read", "com.apple.universalaccess", "reduceMotion"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
            .unwrap_or(false);
        REDUCE_MOTION.store(on, Ordering::Relaxed);
    });
}

static LIGHT_ON: AtomicBool = AtomicBool::new(false);
static PREF: AtomicU8 = AtomicU8::new(0);
/// The appearance last forced on the window chrome (0 none, 1 light, 2 dark, 255 never set),
/// so `apply` only touches it on a change (a change notifies appearance observers).
static FORCED: AtomicU8 = AtomicU8::new(255);

/// The palette showing now.
pub fn palette() -> &'static Palette {
    if LIGHT_ON.load(Ordering::Relaxed) { &LIGHT } else { &DARK }
}

#[allow(dead_code)] // for the light theme's return
pub fn is_light() -> bool {
    LIGHT_ON.load(Ordering::Relaxed)
}

macro_rules! tokens {
    ($($name:ident),*) => { $( #[inline] #[allow(dead_code)] pub fn $name() -> u32 { palette().$name } )* };
}
tokens!(
    void, surface, card, raised, pressed, line, line_strong, text, text_soft, text_faint, accent, accent_soft, accent_deep,
    on_accent, rec, success, warning, error, warning_bg, zoom_bg, zoom_line, hero, hero_line, hero_chip, hero_chip_text,
    hero_text, hero_faint
);

/// The selected state: the accent fill (dark ink on it).
#[inline]
pub fn selected() -> u32 {
    palette().accent
}

/// Text and icons on the selected accent fill.
#[inline]
pub fn on_selected() -> u32 {
    palette().on_accent
}

/// Text color at `alpha`: hairlines and faint washes that follow the theme.
pub fn ink(alpha: f32) -> Hsla {
    let c: Hsla = rgb(palette().text).into();
    Hsla { a: alpha, ..c }
}

/// A slider's empty track: the page color, cut into the card it sits on.
pub fn slider_track() -> Hsla {
    rgb(palette().void).into()
}

/// A slider's fill: a lighter gray than the track (lighter still while dragged or hovered).
pub fn slider_fill(active: bool) -> Hsla {
    rgb(if active { palette().line_strong } else { palette().pressed }).into()
}

/// A color token at `alpha`.
pub fn alpha(hex: u32, a: f32) -> Hsla {
    let c: Hsla = rgb(hex).into();
    Hsla { a, ..c }
}

/// A drop-shadow color at `alpha`, softened in light mode.
pub fn shadow(alpha: f32) -> Hsla {
    hsla(0., 0., 0., alpha * palette().shadow)
}

/// The one soft elevation, for floating elements only (tool pill, popovers, toasts).
pub fn float_shadow() -> Vec<gpui_kit::BoxShadow> {
    vec![
        gpui_kit::BoxShadow { color: shadow(0.28), offset: gpui_kit::point(px(0.), px(8.)), blur_radius: px(24.), spread_radius: px(-4.), inset: false },
        gpui_kit::BoxShadow { color: shadow(0.12), offset: gpui_kit::point(px(0.), px(1.)), blur_radius: px(3.), spread_radius: px(0.), inset: false },
    ]
}

/// The editor's preview lifting off its brown stage: one wide, deep shadow.
pub fn picture_shadow() -> Vec<gpui_kit::BoxShadow> {
    vec![gpui_kit::BoxShadow { color: shadow(0.4), offset: gpui_kit::point(px(0.), px(20.)), blur_radius: px(50.), spread_radius: px(0.), inset: false }]
}

/// A tight edge shadow for things drawn in their own small window: the recording bar, the
/// screenshot cards and the buttons on them. The soft shadow would run past the window and
/// be cut off there, a gray rectangle on a light desktop. GPUI draws a shadow out to three
/// times its blur, so this one ends 5.5 pt out (offset 1 + 3 × 1.5), inside the bar's 6 pt.
pub fn contact_shadow() -> Vec<gpui_kit::BoxShadow> {
    vec![gpui_kit::BoxShadow { color: shadow(0.24), offset: gpui_kit::point(px(0.), px(1.)), blur_radius: px(1.5), spread_radius: px(0.), inset: false }]
}

/// The bottom scrim on a hovered library card (always dark: it sits on the user's pixels).
pub fn scrim(alpha: f32) -> Hsla {
    hsla(0., 0., 0., alpha)
}


pub fn preference() -> Appearance {
    match PREF.load(Ordering::Relaxed) {
        1 => Appearance::Light,
        2 => Appearance::Dark,
        _ => Appearance::System,
    }
}

fn store(a: Appearance) {
    PREF.store(
        match a {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
        },
        Ordering::Relaxed,
    );
}

pub(crate) fn prefs_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/Clipper/appearance")
}

/// Startup: read the saved choice (`CLIPPER_THEME=light|dark|system` overrides it in debug
/// builds) and apply it.
pub fn init(cx: &mut App) {
    // Dark only for this release (the saved choice is kept for when light returns);
    // CLIPPER_THEME=light|system still switches it in debug builds.
    let _saved = std::fs::read_to_string(prefs_path()).map(|s| Appearance::parse(&s)).unwrap_or(Appearance::System);
    #[cfg(debug_assertions)]
    let chosen = std::env::var("CLIPPER_THEME").map(|s| Appearance::parse(&s)).unwrap_or(Appearance::Dark);
    #[cfg(not(debug_assertions))]
    let chosen = Appearance::Dark;
    store(chosen);
    read_reduce_motion(cx);
    load_font(cx);
    apply(cx);
}

static FONT_OK: AtomicBool = AtomicBool::new(false);

/// Registers the bundled Inter at 400, 500, 600 and 700, and its tighter cut for headings at
/// 500, 600 and 700 (SIL OFL 1.1, see Credits; static instances of the variable font). If
/// they can't load, the system sans is used.
fn load_font(cx: &mut App) {
    let faces: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Inter-Bold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-Medium.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-SemiBold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/InterDisplay-Bold.ttf")),
    ];
    FONT_OK.store(cx.text_system().add_fonts(faces).is_ok(), Ordering::Relaxed);
}

/// The UI font family in use.
pub fn font() -> &'static str {
    if FONT_OK.load(Ordering::Relaxed) { FONT } else { FONT_FALLBACK }
}

/// The font for headings: the UI font with its letters set tighter.
pub fn display() -> &'static str {
    if FONT_OK.load(Ordering::Relaxed) { FONT_DISPLAY } else { FONT_FALLBACK }
}

/// The user picked an appearance: save it and repaint.
#[allow(dead_code)] // for the light theme's return
pub fn set_preference(a: Appearance, cx: &mut App) {
    store(a);
    let path = prefs_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, a.key());
    apply(cx);
}

/// macOS switched light/dark: follow it when the choice is System.
pub fn system_changed(cx: &mut App) {
    if preference() == Appearance::System {
        apply(cx);
    }
}

/// Resolve the choice to light or dark, set the window chrome to match, and map the palette
/// onto the kit's theme (through `Theme::update`, so component tokens pick it up).
pub fn apply(cx: &mut App) {
    let forced = match preference() {
        Appearance::System => 0,
        Appearance::Light => 1,
        Appearance::Dark => 2,
    };
    if FORCED.swap(forced, Ordering::Relaxed) != forced {
        cx.set_window_appearance(match forced {
            1 => Some(WindowAppearance::Light),
            2 => Some(WindowAppearance::Dark),
            _ => None,
        });
    }
    let light = match forced {
        1 => true,
        2 => false,
        _ => matches!(cx.window_appearance(), WindowAppearance::Light | WindowAppearance::VibrantLight),
    };
    LIGHT_ON.store(light, Ordering::Relaxed);
    let p = palette();
    let c = |hex: u32| -> Hsla { rgb(hex).into() };
    Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(R_CONTROL);
        theme.radius_lg = px(R_PANEL);
        theme.shadow = false;
        theme.font_family = font().into();
        theme.font_size = px(T14);
        theme.focus_ring = true;
        let t = &mut theme.colors;
        t.background = c(p.void);
        t.foreground = c(p.text);
        t.border = c(p.line);
        t.input = c(p.line_strong);
        t.ring = c(p.accent);
        t.muted = c(p.raised);
        t.muted_foreground = c(p.text_soft);
        // Primary (buttons, progress, checkbox) = the accent, with dark ink on it.
        t.primary = c(p.accent);
        t.primary_hover = c(p.accent_soft);
        t.primary_active = alpha(p.accent, 0.85);
        t.primary_foreground = c(p.on_accent);
        t.secondary = gpui_kit::transparent_black();
        t.secondary_hover = c(p.raised);
        t.secondary_active = c(p.pressed);
        t.secondary_foreground = c(p.text);
        t.accent = c(p.raised);
        t.accent_foreground = c(p.text);
        t.popover = c(p.surface);
        t.popover_foreground = c(p.text);
        t.list = c(p.surface);
        t.list_hover = c(p.raised);
        t.list_active = c(p.raised);
        t.list_active_border = c(p.line);
        t.button_primary = c(p.accent);
        t.button_primary_hover = c(p.accent_soft);
        t.button_primary_active = alpha(p.accent, 0.85);
        t.button_primary_foreground = c(p.on_accent);
        t.button_secondary = gpui_kit::transparent_black();
        t.button_secondary_hover = c(p.raised);
        t.button_secondary_active = c(p.pressed);
        t.button_secondary_foreground = c(p.text);
        // Danger: destructive confirms, a deep fill with light text (never the accent, which
        // is the primary action).
        t.button_danger = c(p.warning_bg);
        t.button_danger_hover = c(p.hero_line);
        t.button_danger_active = c(p.hero);
        t.button_danger_foreground = c(p.hero_chip_text);
        t.danger = c(p.error);
        t.danger_foreground = c(p.on_accent);
        t.success = c(p.success);
        t.warning = c(p.warning);
        t.slider_bar = c(p.accent);
        t.slider_thumb = c(WHITE);
        t.switch = c(p.line_strong);
        t.switch_thumb = c(p.on_accent);
        t.progress_bar = c(p.accent);
        t.tab_bar = c(p.card);
        t.tab_bar_segmented = c(p.card);
        t.tab = c(p.card);
        t.tab_active = c(PAPER);
        t.tab_foreground = c(p.text_soft);
        t.tab_active_foreground = c(INK);
        t.scrollbar_thumb = c(p.line_strong);
        t.scrollbar_thumb_hover = c(p.text_faint);
    });
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(c: u32) -> f64 {
        let ch = |v: u32| {
            let s = v as f64 / 255.0;
            if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c >> 16 & 255) + 0.7152 * ch(c >> 8 & 255) + 0.0722 * ch(c & 255)
    }

    fn ratio(a: u32, b: u32) -> f64 {
        let (x, y) = (lum(a).max(lum(b)), lum(a).min(lum(b)));
        (x + 0.05) / (y + 0.05)
    }

    /// WCAG AA: every text color 4.5:1 on every surface it sits on, dark ink on the accent,
    /// the accent as text on dark, and the hero band's text on its brown.
    #[test]
    fn dark_theme_meets_contrast() {
        let p = &DARK;
        for surface in [p.void, p.surface, p.card, p.raised] {
            for (name, t) in [("text", p.text), ("soft", p.text_soft), ("accent", p.accent), ("accent-soft", p.accent_soft), ("error", p.error), ("warning", p.warning), ("success", p.success)] {
                assert!(ratio(t, surface) >= 4.5, "{name} on {surface:06x}: {:.2}", ratio(t, surface));
            }
        }
        // Placeholders sit on the page and on cards.
        for surface in [p.void, p.card] {
            assert!(ratio(p.text_faint, surface) >= 4.5, "faint on {surface:06x}: {:.2}", ratio(p.text_faint, surface));
        }
        for t in [WHITE, p.hero_text, p.hero_faint, p.accent_soft] {
            assert!(ratio(t, p.hero) >= 4.5, "{t:06x} on the hero: {:.2}", ratio(t, p.hero));
        }
        assert!(ratio(p.hero_chip_text, p.hero_chip) >= 4.5, "hero chip");
        assert!(ratio(p.on_accent, p.accent) >= 4.5, "ink on the accent {:.2}", ratio(p.on_accent, p.accent));
        assert!(ratio(p.on_accent, p.accent_soft) >= 4.5, "ink on the hovered accent");
        assert!(ratio(p.accent_deep, WHITE) >= 4.5, "accent on a white tile {:.2}", ratio(p.accent_deep, WHITE));
        assert!(ratio(INK, PAPER) >= 4.5 && ratio(PAPER_SOFT, PAPER_PRESSED) >= 4.5, "the light pill");
        assert!(ratio(p.rec, p.void) >= 3.0, "recording dot");
    }

    /// Neutrals carry no hue: R, G and B within a few steps of each other (no plum, olive
    /// or lime tint in the chrome).
    #[test]
    fn neutrals_are_untinted() {
        let p = &DARK;
        for c in [p.void, p.surface, p.card, p.raised, p.pressed, p.line, p.line_strong, p.text, p.text_soft, p.text_faint] {
            let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            assert_eq!(hi, lo, "{c:06x} is tinted");
        }
    }

    /// The island holds 7:1 for its text, its dimmed text, and script lines at the lowest
    /// dimmed-line opacity the settings allow.
    #[test]
    fn island_text_is_7_to_1() {
        assert!(ratio(island::TEXT, island::BG) >= 7.0);
        assert!(ratio(island::TEXT_DIM, island::BG) >= 7.0, "{:.2}", ratio(island::TEXT_DIM, island::BG));
        let a = crate::teleprompter::DIM_MIN as f64;
        let mix = |sh: u32| ((island::TEXT >> sh & 255) as f64 * a + (island::BG >> sh & 255) as f64 * (1.0 - a)).round() as u32;
        let dimmed = mix(16) << 16 | mix(8) << 8 | mix(0);
        assert!(ratio(dimmed, island::BG) >= 7.0, "dimmed lines {:.2}", ratio(dimmed, island::BG));
        for c in [island::HOVER, island::PRESSED] {
            assert!(ratio(island::TEXT, c) >= 7.0, "text on {c:06x}");
        }
        assert!(ratio(DARK.rec, island::BG) >= 3.0, "recording dot");
    }

    /// The design's fixed hexes.
    #[test]
    fn palette_matches_the_spec() {
        let p = &DARK;
        assert_eq!((p.void, p.card, p.raised, p.line, p.line_strong), (0x161616, 0x222222, 0x262626, 0x262626, 0x3a3a3a));
        assert_eq!((p.text, p.text_soft), (0xf5f5f5, 0xa3a3a3));
        assert_eq!((p.accent, p.accent_soft, p.on_accent), (0xff6039, 0xff8566, 0x161616));
        assert_eq!((p.hero, p.hero_line, p.hero_chip), (0x3a1c13, 0x6b3a2b, 0x5a2a1c));
    }

    #[test]
    fn appearance_round_trips() {
        for a in Appearance::ALL {
            assert_eq!(Appearance::parse(a.key()), a);
        }
        assert_eq!(Appearance::parse("garbage"), Appearance::System);
    }
}
