//! The line drawings on the hero tiles and the logo: SVGs in ink on the tile's color, drawn
//! once at 2× and kept as GPU images.

use crate::theme as tk;
use gpui_kit::RenderImage;
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Size of a tile drawing.
pub const W: f32 = 122.0;
pub const H: f32 = 96.0;
/// Size of the logo: the cursor with a face, beside the app's name.
pub const LOGO_W: f32 = LOGO_H * 64.0 / 90.0;
pub const LOGO_H: f32 = 30.0;

macro_rules! drawings {
    ($($name:ident => $file:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Drawing { $($name),* }
        impl Drawing {
            #[cfg(test)]
            const ALL: &[Drawing] = &[$(Drawing::$name),*];
            fn svg(self) -> &'static str {
                match self { $(Drawing::$name => include_str!(concat!("../assets/art/", $file, ".svg"))),* }
            }
        }
    };
}
drawings! {
    Vertical => "vertical", Landscape => "landscape", Screenshot => "screenshot",
    FullScreen => "fullscreen", Region => "region", Teleprompter => "teleprompter",
    Mp4 => "mp4", Gif => "gif", Webp => "webp",
    Compress => "compress", Cutout => "cutout", Convert => "convert", Pdf => "pdf",
    Screen => "screen", Microphone => "microphone", Camera => "camera",
    Logo => "logo",
}

/// `svg` at `scale`, with white fills swapped for `fill` (the drawings mask with the color of
/// the tile they sit on).
fn render(svg: &str, scale: f32, fill: u32) -> image::RgbaImage {
    let svg = svg.replace("#FFFFFF", &format!("#{fill:06x}"));
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).expect("drawing parses");
    let (w, h) = (tree.size().width() * scale, tree.size().height() * scale);
    let mut pm = tiny_skia::Pixmap::new(w.round().max(1.0) as u32, h.round().max(1.0) as u32).expect("drawing size");
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    crate::editor::render::pixmap_to_image(&pm)
}

/// A drawing at 2×, on a white tile or (`selected`) an orange one.
pub fn image(d: Drawing, selected: bool) -> Arc<RenderImage> {
    static CACHE: OnceLock<Mutex<HashMap<(Drawing, bool), Arc<RenderImage>>>> = OnceLock::new();
    let fill = if selected { tk::DARK.accent } else { tk::WHITE };
    CACHE.get_or_init(Default::default).lock().unwrap().entry((d, selected)).or_insert_with(|| crate::canvas_preview::to_render_image(render(d.svg(), 2.0, fill))).clone()
}

/// A plain drawing of an app window: what the preview frames before there's footage.
pub fn mock_app() -> Arc<RenderImage> {
    crate::canvas_preview::to_render_image(render(include_str!("../assets/art/mock-app.svg"), 2.0, tk::WHITE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_drawing_renders_in_ink() {
        for &d in Drawing::ALL {
            let img = render(d.svg(), 2.0, tk::WHITE);
            let want = if d == Drawing::Logo { (43, 60) } else { (244, 192) };
            assert_eq!(img.dimensions(), want, "{d:?}");
            let ink = img.pixels().filter(|p| p[3] > 200 && p[0] < 40 && p[1] < 40).count();
            // The logo is orange; only its pupils and smile are ink.
            assert!(ink > if d == Drawing::Logo { 30 } else { 50 }, "{d:?}: {ink}");
        }
    }
}
