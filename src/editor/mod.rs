//! Screenshot editor: document model, history, renderer and the editor window.

pub mod canvas;
pub mod doc;
pub mod export;
pub mod merge;
pub mod panel;
pub mod render;
pub mod spline;
pub mod stickers;
pub mod text;
pub mod view;

use anyhow::{Result, anyhow};
use doc::Document;
use gpui_kit::{App, ClipboardItem, Image, ImageFormat};
use image::RgbaImage;
use std::path::Path;

/// The shareable image for a screenshot: its edits rendered (redactions baked in) when it
/// has a project file, else the original.
pub fn baked(original: &Path) -> Result<RgbaImage> {
    let base = crate::imaging::decode::load(original).map_err(|e| anyhow!("Could not open {}: {e}", original.display()))?.rgba;
    match load_doc(original) {
        Some(doc) => Ok(render::render(&doc, &base, 1.0, &render::Cache::default())),
        None => Ok(base),
    }
}

/// The project file next to an original, if there is one.
pub fn load_doc(original: &Path) -> Option<Document> {
    let s = std::fs::read_to_string(Document::sidecar_path(original)).ok()?;
    Document::from_json(&s).ok()
}

/// What Copy puts on the clipboard for a screenshot, as PNG bytes. Blocking: run it off the
/// main thread. An unedited PNG goes as its own bytes (no decode, no re-encode, its color
/// profile kept); anything else is rendered (redactions baked in) and written in one quick
/// pass.
pub fn clipboard_png(original: &Path) -> Result<Vec<u8>> {
    use crate::imaging::{codec, decode};
    if !Document::sidecar_path(original).exists() {
        let bytes = std::fs::read(original).map_err(|e| anyhow!("Could not open {}: {e}", original.display()))?;
        if decode::Source::sniff(&bytes) == decode::Source::Png {
            return Ok(bytes);
        }
        let img = decode::load_bytes(&bytes).map_err(|e| anyhow!("Could not open {}: {e}", original.display()))?.rgba;
        return codec::png_quick(&img);
    }
    codec::png_quick(&baked(original)?)
}

/// Puts PNG bytes on the clipboard.
pub fn put_png(bytes: Vec<u8>, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, bytes)));
}

/// The one icon set: Lucide outline icons (ISC, `assets/icons/editor/LICENSE-LUCIDE`), drawn
/// at 22 px with a bold 2.5 px stroke.
pub mod icons {
    use gpui_kit::component::Icon;
    macro_rules! icons {
        ($($name:ident => $file:literal),* $(,)?) => {
            $(pub fn $name() -> Icon { Icon::default().data(include_bytes!(concat!("../../assets/icons/editor/", $file, ".svg"))) })*
        };
    }
    icons! {
        select => "mouse-pointer-2", arrow => "move-up-right", line => "minus", rect => "square",
        round_rect => "square-round-corner", ellipse => "circle", text => "type", highlighter => "highlighter",
        step => "list-ordered", pen => "pen-line", sticker => "sticker", crop => "crop", redact => "blur", background => "wallpaper", undo => "undo-2", redo => "redo-2", copy => "copy",
        save => "save", export => "upload", download => "download", zoom_in => "zoom-in", zoom_out => "zoom-out",
        rotate_left => "rotate-ccw", rotate_right => "rotate-cw", flip_h => "flip-horizontal-2",
        flip_v => "flip-vertical-2", lock => "lock", unlock => "lock-open", trash => "trash",
        front => "bring-to-front", back => "send-to-back", duplicate => "copy-plus", edit => "pencil",
        camera => "camera", emoji => "smile", monitor => "display", zoom => "zoom-in", folder => "folder-open",
        forward => "layers-arrow-up", backward => "layers-arrow-down", image => "image",
        merge => "images", callout => "callout", add_image => "image-plus", check => "check",
        back_arrow => "chevron-left", more => "ellipsis", plus => "plus", search => "search", help => "circle-help", settings => "settings",
        panel_right => "panel-right", collapse => "chevrons-down-up", expand => "chevrons-up-down", import => "import", record => "circle-dot",
        film => "film", pause => "pause", stop => "square-stop",
        scissors => "scissors", text_smaller => "text-smaller", text_larger => "text-size",
        mic => "mic", chevron_down => "chevron-down", chevron_up => "chevron-up", circle_check => "circle-check",
        close => "x", convert => "convert",
        library => "library", screenshot => "screenshot", corners => "corners", tools => "hammer", script => "script",
        go => "arrow-up-right", person => "person", cutout => "cutout", compress => "compress", document => "document",
        file => "file", mic_off => "mic-off", video => "video", video_off => "video-off",
        click => "click", captions => "captions",
        width => "width", clock => "clock", star => "star", alert => "alert", compare => "compare",
        arrow_curved => "arrow-curved", arrow_straight => "arrow-straight", arrow_elbow => "arrow-elbow", arrow_sketch => "arrow-sketch",
        dots => "drag-dots", step_back => "chevrons-left", step_forward => "chevrons-right", play_solid => "play-solid", stop_solid => "stop-solid",
    }
}
