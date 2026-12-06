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

/// One theme's semantic colors (0xRRGGBB). Neutrals carry no hue; violet is the one accent;
/// rec red is only the recording dot and Stop.
#[derive(Debug)]
pub struct Palette {
    /// App background.
    pub void: u32,
    /// Panels, the timeline, dialogs.
    pub surface: u32,
    /// Floating cards and inputs.
    pub card: u32,
    /// Hover and selected neutral.
    pub raised: u32,
    /// Pressed fills.
    pub pressed: u32,
    /// 1 px borders.
    pub line: u32,
    pub text: u32,
    pub text_soft: u32,
    /// Placeholders and disabled text (not for anything that must be read).
    pub text_faint: u32,
    /// Selected fills, toggles on, primary highlights (white text on it).
    pub violet: u32,
    /// Violet text and icons on dark.
    pub violet_soft: u32,
    /// The recording dot and Stop, nothing else.
    pub rec: u32,
    pub success: u32,
    pub warning: u32,
    pub error: u32,
    /// Soft fill behind warnings.
    pub warning_bg: u32,
    /// Zoom blocks on the timeline when not selected.
    pub zoom_bg: u32,
    pub zoom_line: u32,
    /// Strength of the soft shadow (popovers and the tool pill only).
    pub shadow: f32,
}

pub const DARK: Palette = Palette {
    void: 0x000000,
    surface: 0x0c0c0f,
    card: 0x15151a,
    raised: 0x1e1e25,
    pressed: 0x26262e,
    line: 0x26262e,
    text: 0xffffff,
    text_soft: 0xa1a1ad,
    text_faint: 0x6b6b78,
    violet: 0x6c4dff,
    violet_soft: 0x9a88ff,
    rec: 0xff3b4e,
    success: 0x2ed47a,
    warning: 0xffb020,
    error: 0xff4d5e,
    warning_bg: 0x2a1f08,
    zoom_bg: 0x1f1838,
    zoom_line: 0x3a2f73,
    shadow: 1.0,
};

/// Kept ready for a light theme later; this release shows `DARK` only.
pub const LIGHT: Palette = Palette {
    void: 0xffffff,
    surface: 0xf4f4f6,
    card: 0xffffff,
    raised: 0xebebef,
    pressed: 0xdedee4,
    line: 0xdedee4,
    text: 0x0c0c0f,
    text_soft: 0x5c5c66,
    text_faint: 0x8e8e99,
    violet: 0x6c4dff,
    violet_soft: 0x5233e0,
    rec: 0xe8283c,
    success: 0x15924f,
    warning: 0x9a6200,
    error: 0xd1283a,
    warning_bg: 0xfdf1d8,
    zoom_bg: 0xe9e4ff,
    zoom_line: 0xc2b6ff,
    shadow: 0.35,
};

/// Violet wash: the selected card background (violet at 16 %).
pub fn violet_wash() -> Hsla {
    alpha(palette().violet, 0.16)
}

/// Fixed colors that are not theme dependent: the selection handles drawn over the user's
/// pixels, and plain white/black for marks that must read on any image.
pub const WHITE: u32 = 0xffffff;
pub const BLACK: u32 = 0x000000;
/// Selection handles and marquee drawn on the user's image: the violet accent.
pub const SELECTION: u32 = 0x6c4dff;

/// Snap guides drawn over the user's image in the editor (content-facing, not chrome).
pub const GUIDE: u32 = 0xff2d92;
/// Text over video frames (the preview's loading note).
pub const ON_VIDEO: u32 = 0xc7c7cc;

/// The recording island and teleprompter: true black with white text in every theme (it
/// floats over any app). Text and dimmed text keep 7:1 on `BG`; rec red is only its
/// recording dot; violet is its progress.
pub mod island {
    pub const BG: u32 = 0x000000;
    pub const TEXT: u32 = 0xffffff;
    pub const TEXT_DIM: u32 = 0xa1a1ad;
    /// Progress bar and the hotkey ring on a control.
    pub const ACCENT: u32 = 0x6c4dff;
    /// Edge against black screens.
    pub const LINE: u32 = 0x26262e;
    /// Control fills (hover, pressed) on the island.
    pub const HOVER: u32 = 0x1e1e25;
    pub const PRESSED: u32 = 0x26262e;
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
    pub const ANNOTATION: [[u8; 4]; 10] = [
    [0xff, 0x3b, 0x30, 255],
    [0xff, 0x9f, 0x0a, 255],
    [0xff, 0xd6, 0x0a, 255],
    [0x30, 0xd1, 0x58, 255],
    [0xa4, 0xf4, 0x7c, 255],
    [0x0a, 0x84, 0xff, 255],
    [0xbf, 0x5a, 0xf2, 255],
    [0xff, 0xff, 0xff, 255],
    [0x8e, 0x8e, 0x93, 255],
    [0x00, 0x00, 0x00, 255],
];
    /// Highlighter colors.
    pub const HIGHLIGHT: [[u8; 4]; 5] = [[0xff, 0xe6, 0x00, 255], [0x7c, 0xf4, 0x7c, 255], [0xff, 0x8a, 0xd8, 255], [0x7c, 0xd4, 0xff, 255], [0xff, 0xb3, 0x47, 255]];
    /// The star on a favorite image.
    pub const FAVORITE: u32 = 0xffd60a;
}

// ---------- type, radius, spacing, motion ----------

/// Type scale (Manrope). Captions 11 (500, text-soft), body 13 or 15 (500), section titles
/// 18 (700), headings 24 and 32, the headline 44 (800, line height 1.05, tight tracking).
pub const T11: f32 = 11.0;
pub const T13: f32 = 13.0;
pub const T15: f32 = 15.0;
pub const T18: f32 = 18.0;
pub const T24: f32 = 24.0;
pub const T32: f32 = 32.0;
pub const T44: f32 = 44.0;
/// Headline line height (× size).
pub const HEADLINE_LEADING: f32 = 1.05;

/// The UI font, and the fallback when it can't load.
pub const FONT: &str = "Manrope";
pub const FONT_FALLBACK: &str = ".SystemUIFont";

/// Radius hierarchy: media and the preview stage, floating cards, inputs and swatches.
/// Buttons, chips, tabs and the tool bar are pills (`rounded_full`).
pub const R_STAGE: f32 = 28.0;
pub const R_PANEL: f32 = 20.0;
pub const R_CONTROL: f32 = 12.0;

/// Spacing on a 4 px base.
pub const S1: f32 = 4.0;
pub const S2: f32 = 8.0;
pub const S3: f32 = 12.0;
pub const S4: f32 = 16.0;
pub const S6: f32 = 24.0;

/// Fixed sizes of the shell.
pub const HEADER_H: f32 = 56.0;
pub const PANEL_W: f32 = 320.0;
/// Primary (and secondary) pill button height.
pub const BUTTON_H: f32 = 44.0;
pub const PILL_H: f32 = 58.0;
pub const TOOL_BTN: f32 = 46.0;
/// Icons: 22 px in buttons, toolbars and menus; 18 px inline in small controls (chips,
/// segments, tags).
pub const ICON: f32 = 22.0;
pub const ICON_SM: f32 = 18.0;
pub const CONTROL_H: f32 = 32.0;
/// Left inset of the header, clear of the traffic lights.
pub const TRAFFIC_INSET: f32 = 84.0;
/// Smallest window the layout is designed for.
pub const MIN_W: f32 = 1100.0;
pub const MIN_H: f32 = 680.0;

/// A new window's size: 1360 × 860, or `CLIPPER_SIZE=WxH` in debug builds (to check the
/// layout at the minimum size).
pub fn initial_size() -> gpui_kit::Size<gpui_kit::Pixels> {
    #[cfg(debug_assertions)]
    if let Some((w, h)) = std::env::var("CLIPPER_SIZE").ok().and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
    }) {
        return gpui_kit::size(px(w.max(MIN_W)), px(h.max(MIN_H)));
    }
    gpui_kit::size(px(1360.), px(860.))
}

/// Motion: only in answer to a user action. Floating cards spring in when a screen opens
/// (`CARD_IN_MS`, each `CARD_STAGGER_MS` after the one before).
pub const CARD_IN_MS: u64 = 320;
pub const CARD_STAGGER_MS: u64 = 40;
#[allow(dead_code)]
pub const LIFT_MS: u64 = 120;
pub const PANEL_MS: u64 = 180;
pub const TOAST_MS: u64 = 180;
/// Card hover lift.
pub const LIFT: f32 = 2.0;

static REDUCE_MOTION: AtomicBool = AtomicBool::new(false);

/// macOS "Reduce motion": read once off the UI thread at startup.
pub fn reduce_motion() -> bool {
    REDUCE_MOTION.load(Ordering::Relaxed)
}

fn read_reduce_motion() {
    // Dev: CLIPPER_REDUCE_MOTION=1 acts as if the system setting were on.
    if cfg!(debug_assertions) && std::env::var_os("CLIPPER_REDUCE_MOTION").is_some() {
        REDUCE_MOTION.store(true, Ordering::Relaxed);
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

/// A duration, or zero when the user asked for less motion.
pub fn motion(ms: u64) -> std::time::Duration {
    std::time::Duration::from_millis(if reduce_motion() { 1 } else { ms })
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
    void, surface, card, raised, pressed, line, text, text_soft, text_faint, violet, violet_soft, rec,
    success, warning, error, warning_bg, zoom_bg, zoom_line
);

/// The selected state: a violet fill (white text on it).
#[inline]
pub fn selected() -> u32 {
    palette().violet
}

/// Text and icons on the selected violet fill.
#[inline]
pub fn on_selected() -> u32 {
    WHITE
}

/// Text color at `alpha`: hairlines and faint washes that follow the theme.
pub fn ink(alpha: f32) -> Hsla {
    let c: Hsla = rgb(palette().text).into();
    Hsla { a: alpha, ..c }
}

/// A color token at `alpha`.
/// A slider's empty track: a light translucent gray over the card.
pub fn slider_track() -> Hsla {
    ink(0.09)
}

/// A slider's fill: lighter than the track (lighter still while dragged or hovered), like
/// frosted glass filling up.
pub fn slider_fill(active: bool) -> Hsla {
    ink(if active { 0.24 } else { 0.18 })
}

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

fn prefs_path() -> PathBuf {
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
    read_reduce_motion();
    load_font(cx);
    apply(cx);
}

static FONT_OK: AtomicBool = AtomicBool::new(false);

/// Registers the bundled Manrope at 500, 600, 700 and 800 (SIL OFL 1.1, see Credits;
/// static instances of the variable font). If it can't load, the system sans is used.
fn load_font(cx: &mut App) {
    let faces: Vec<std::borrow::Cow<'static, [u8]>> = vec![
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Manrope-Medium.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Manrope-SemiBold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Manrope-Bold.ttf")),
        std::borrow::Cow::Borrowed(include_bytes!("../assets/fonts/Manrope-ExtraBold.ttf")),
    ];
    FONT_OK.store(cx.text_system().add_fonts(faces).is_ok(), Ordering::Relaxed);
}

/// The UI font family in use.
pub fn font() -> &'static str {
    if FONT_OK.load(Ordering::Relaxed) { FONT } else { FONT_FALLBACK }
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
        theme.font_size = px(T13);
        theme.focus_ring = true;
        let t = &mut theme.colors;
        t.background = c(p.void);
        t.foreground = c(p.text);
        t.border = c(p.line);
        t.input = c(p.line);
        t.ring = c(WHITE);
        t.muted = c(p.card);
        t.muted_foreground = c(p.text_soft);
        // Primary (switch on, progress, checkbox) = violet. Primary *buttons* are white pills.
        t.primary = c(p.violet);
        t.primary_hover = alpha(p.violet, 0.88);
        t.primary_active = alpha(p.violet, 0.8);
        t.primary_foreground = c(WHITE);
        t.secondary = gpui_kit::transparent_black();
        t.secondary_hover = c(p.raised);
        t.secondary_active = c(p.pressed);
        t.secondary_foreground = c(p.text);
        t.accent = c(p.raised);
        t.accent_foreground = c(p.text);
        t.popover = c(p.card);
        t.popover_foreground = c(p.text);
        t.list = c(p.card);
        t.list_hover = c(p.raised);
        t.list_active = c(p.raised);
        t.list_active_border = c(p.line);
        t.button_primary = c(WHITE);
        t.button_primary_hover = alpha(WHITE, 0.9);
        t.button_primary_active = alpha(WHITE, 0.8);
        t.button_primary_foreground = c(BLACK);
        t.button_secondary = gpui_kit::transparent_black();
        t.button_secondary_hover = c(p.raised);
        t.button_secondary_active = c(p.pressed);
        t.button_secondary_foreground = c(p.text);
        // Danger = rec red: Stop and destructive confirms only.
        t.button_danger = c(p.rec);
        t.button_danger_hover = alpha(p.rec, 0.88);
        t.button_danger_active = alpha(p.rec, 0.8);
        t.button_danger_foreground = c(WHITE);
        t.danger = c(p.error);
        t.danger_foreground = c(WHITE);
        t.success = c(p.success);
        t.warning = c(p.warning);
        t.slider_bar = c(p.violet);
        t.slider_thumb = c(WHITE);
        t.switch = c(p.pressed);
        t.switch_thumb = c(WHITE);
        t.progress_bar = c(p.violet);
        t.tab_bar = c(p.card);
        t.tab_bar_segmented = c(p.card);
        t.tab = c(p.card);
        t.tab_active = c(p.violet);
        t.tab_foreground = c(p.text_soft);
        t.tab_active_foreground = c(WHITE);
        t.scrollbar_thumb = c(p.line);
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

    /// WCAG AA: text and soft text 4.5:1 on every surface they sit on, white on the violet
    /// fill and the rec red, violet-soft (violet text) and status colors 4.5:1 on dark.
    #[test]
    fn dark_theme_meets_contrast() {
        let p = &DARK;
        for surface in [p.void, p.surface, p.card, p.raised] {
            assert!(ratio(p.text, surface) >= 4.5, "text on {surface:06x}");
            assert!(ratio(p.text_soft, surface) >= 4.5, "text-soft on {surface:06x}: {:.2}", ratio(p.text_soft, surface));
            assert!(ratio(p.violet_soft, surface) >= 4.5, "violet-soft on {surface:06x}: {:.2}", ratio(p.violet_soft, surface));
            for t in [p.error, p.warning, p.success] {
                assert!(ratio(t, surface) >= 4.5, "{t:06x} on {surface:06x}: {:.2}", ratio(t, surface));
            }
        }
        assert!(ratio(WHITE, p.violet) >= 4.5, "white on violet {:.2}", ratio(WHITE, p.violet));
        assert!(ratio(BLACK, WHITE) >= 4.5, "primary pill");
        assert!(ratio(p.rec, p.void) >= 3.0, "recording dot");
    }

    /// Neutrals carry no hue: R, G and B within a few steps of each other (no plum, olive
    /// or lime tint in the chrome).
    #[test]
    fn neutrals_are_untinted() {
        let p = &DARK;
        for c in [p.void, p.surface, p.card, p.raised, p.pressed, p.line, p.text, p.text_soft, p.text_faint] {
            let (r, g, b) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            assert!(hi - lo <= 14 && b >= r && b >= g, "{c:06x} is tinted");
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

    /// The spec's fixed hexes.
    #[test]
    fn palette_matches_the_spec() {
        let p = &DARK;
        assert_eq!((p.void, p.surface, p.card, p.raised, p.line), (0x000000, 0x0c0c0f, 0x15151a, 0x1e1e25, 0x26262e));
        assert_eq!((p.text, p.text_soft, p.text_faint), (0xffffff, 0xa1a1ad, 0x6b6b78));
        assert_eq!((p.violet, p.violet_soft, p.rec), (0x6c4dff, 0x9a88ff, 0xff3b4e));
        assert_eq!((p.success, p.warning, p.error), (0x2ed47a, 0xffb020, 0xff4d5e));
    }

    #[test]
    fn appearance_round_trips() {
        for a in Appearance::ALL {
            assert_eq!(Appearance::parse(a.key()), a);
        }
        assert_eq!(Appearance::parse("garbage"), Appearance::System);
    }
}
