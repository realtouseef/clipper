//! Credits: the open-source data, fonts and icons bundled in the app, with their licenses.

use crate::theme as tk;
use crate::ui;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, FontWeight, TitlebarOptions, Window, WindowBounds, WindowOptions, div, point, px, rgb, size};

struct Entry {
    name: &'static str,
    what: &'static str,
    license: &'static str,
}

const ENTRIES: [Entry; 22] = [
    Entry { name: "Inter", what: "Interface font by Rasmus Andersson and The Inter Project Authors, SIL Open Font License 1.1", license: include_str!("../assets/fonts/Inter-OFL.txt") },
    Entry { name: "FFmpeg", what: "Video encoding (the bundled ffmpeg and ffprobe programs), GNU GPL v3; source links below", license: include_str!("../assets/licenses/FFmpeg.txt") },
    Entry { name: "uiGradients", what: "Gradient data kept for migrating old favorites (github.com/ghosh/uiGradients), MIT", license: include_str!("../assets/gradients/uiGradients-LICENSE.txt") },
    Entry { name: "WebGradients", what: "Gradient data kept for migrating old favorites (github.com/itmeo/webgradients), MIT", license: include_str!("../assets/gradients/WebGradients-LICENSE.txt") },
    Entry { name: "Noto Color Emoji", what: "Emoji font, SIL Open Font License 1.1", license: include_str!("../assets/fonts/NotoColorEmoji-LICENSE.txt") },
    Entry { name: "Poppins", what: "Caption and annotation font, SIL Open Font License 1.1", license: include_str!("../assets/fonts/OFL.txt") },
    Entry { name: "Lucide", what: "Icons, ISC License", license: include_str!("../assets/icons/editor/LICENSE-LUCIDE") },
    Entry { name: "Background removal models", what: "U²-Netp (Apache-2.0) and BiRefNet lite (MIT), downloaded on demand; ONNX exports hosted by rembg (MIT)", license: include_str!("../assets/licenses/models.txt") },
    Entry { name: "ONNX Runtime", what: "Runs the background removal models on this Mac (Microsoft), MIT", license: include_str!("../assets/licenses/onnxruntime.txt") },
    Entry { name: "ort", what: "Rust bindings for ONNX Runtime (pyke.io), MIT or Apache-2.0", license: include_str!("../assets/licenses/ort.txt") },
    Entry { name: "libwebp", what: "WebP encoding (Google), BSD 3-Clause", license: include_str!("../assets/licenses/libwebp.txt") },
    Entry { name: "oxipng", what: "Lossless PNG optimization, MIT", license: include_str!("../assets/licenses/oxipng.txt") },
    Entry { name: "libdeflate", what: "Fast DEFLATE compression inside oxipng, MIT (C library) and Apache-2.0 (bindings)", license: include_str!("../assets/licenses/libdeflate.txt") },
    Entry { name: "jpeg-encoder", what: "Progressive JPEG encoding, MIT or Apache-2.0. This software is based in part on the work of the Independent JPEG Group.", license: include_str!("../assets/licenses/jpeg-encoder.txt") },
    Entry { name: "tiff", what: "TIFF encoding (LZW, Deflate), MIT", license: include_str!("../assets/licenses/tiff.txt") },
    Entry { name: "pdf-writer", what: "PDF export and merge, MIT or Apache-2.0", license: include_str!("../assets/licenses/pdf-writer.txt") },
    Entry { name: "miniz_oxide", what: "Deflate for PDF pictures, MIT, Zlib or Apache-2.0", license: include_str!("../assets/licenses/miniz_oxide.txt") },
    Entry { name: "exoquant", what: "Color reduction for smaller PNGs, MIT", license: include_str!("../assets/licenses/exoquant.txt") },
    Entry { name: "qcms", what: "Color profile conversion to sRGB (Mozilla), MIT", license: include_str!("../assets/licenses/qcms.txt") },
    Entry { name: "fast_image_resize", what: "Resizing, MIT or Apache-2.0", license: include_str!("../assets/licenses/fast_image_resize.txt") },
    Entry { name: "Velopack", what: "Automatic updates, MIT", license: include_str!("../assets/licenses/velopack.txt") },
    Entry { name: "Rayon", what: "Parallel image work, MIT or Apache-2.0", license: include_str!("../assets/licenses/rayon.txt") },
];

struct Credits;

impl Render for Credits {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap(px(ui::S6)).px(px(ui::S6)).pt(px(52.)).pb(px(ui::S6));
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                // The mascot is ink: it needs its orange tile on a dark page.
                .child(
                    div().size(px(52.)).flex_none().rounded(px(tk::R_TILE)).bg(rgb(tk::accent())).flex().items_center().justify_center().child(gpui_kit::img(crate::mascot::image(80)).h(px(38.)).w(px(38. * crate::mascot::aspect()))),
                )
                .child(div().flex().flex_col().child(div().text_size(px(tk::T20)).font_weight(FontWeight::BOLD).child("Credits")).child(div().text_size(px(tk::T12)).text_color(rgb(tk::text_soft())).child("Clipper is made with these open-source works."))),
        );
        for e in &ENTRIES {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(ui::S2))
                    .child(div().text_size(px(tk::T14)).font_weight(FontWeight::SEMIBOLD).child(e.name))
                    .child(div().text_size(px(tk::T12)).text_color(rgb(tk::text_soft())).child(e.what))
                    .child(
                        div()
                            .p(px(ui::S3))
                            .rounded(px(10.))
                            .bg(rgb(tk::surface()))
                            .border_1()
                            .border_color(ui::hairline())
                            .text_size(px(tk::T12))
                            .line_height(px(17.))
                            .text_color(rgb(tk::text()))
                            .child(e.license.trim().to_string()),
                    ),
            );
        }
        div().id("credits").size_full().bg(rgb(tk::void())).text_color(rgb(tk::text())).overflow_y_scrollbar().child(col)
    }
}

pub fn open(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(620.), px(720.)), cx);
    let _ = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Credits".into()), appears_transparent: true, traffic_light_position: Some(point(px(18.), px(19.))) }),
            ..Default::default()
        },
        cx,
        |_, cx| cx.new(|_| Credits),
    );
}
