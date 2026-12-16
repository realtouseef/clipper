//! Redactions made in the screenshot editor stay hidden through every image tool: compress
//! (each output format, and the "never larger" fallback), Export (every format), Convert
//! (every format, including "already in this format"), Copy (the clipboard's quick PNG),
//! background removal (the cutout pipeline), PDF export/merge and merging onto a board.

use crate::editor::doc::*;
use crate::imaging::{codec, compress, convert, decode, pdf};
use image::{GrayImage, RgbaImage};
use std::path::{Path, PathBuf};

const AREA: R = r(40.0, 40.0, 520.0, 220.0);

/// A picture with "account numbers" in it (dark text on white).
fn secret(w: u32, h: u32) -> RgbaImage {
    let mut base = RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    let t = crate::editor::text::rasterize(&"account 4242 4242 4242 4242\n".repeat(8), "", 30.0, 520, [0, 0, 0, 255], Align::Left).unwrap();
    image::imageops::overlay(&mut base, &t.image, 40, 40);
    base
}

/// An original file with a redaction saved in its project file.
fn redacted_file(dir: &Path, name: &str, effect: Effect, jpeg: bool) -> (PathBuf, RgbaImage) {
    let img = secret(800, 400);
    let path = dir.join(name);
    if jpeg {
        std::fs::write(&path, codec::jpg(&img, 95, [255; 3], &codec::Meta::default()).unwrap()).unwrap();
    } else {
        img.save(&path).unwrap();
    }
    let mut d = Document::new(name, (800, 400));
    d.add(Kind::Redact(Redact { area: Area::Rect(AREA), effect }));
    std::fs::write(Document::sidecar_path(&path), d.to_json()).unwrap();
    (path, img)
}

/// The text under the redaction must not come back: inside the area, almost none of the
/// original's dark pixels survive, and the area differs from the original on average.
fn assert_hidden(original: &RgbaImage, out: &RgbaImage, what: &str) {
    let out = if out.dimensions() == original.dimensions() { out.clone() } else { crate::imaging::resize::rgba(out, original.width(), original.height()) };
    let inner = AREA.inflate(-6.0);
    let (mut ink, mut kept, mut diff, mut n) = (0u32, 0u32, 0.0f64, 0.0f64);
    for y in inner.y as u32..inner.bottom() as u32 {
        for x in inner.x as u32..inner.right() as u32 {
            let (o, e) = (original.get_pixel(x, y), out.get_pixel(x, y));
            let dv = (0..3).map(|k| (o[k] as f64 - e[k] as f64).abs()).sum::<f64>() / 3.0;
            diff += dv;
            n += 1.0;
            if o[0] < 60 {
                ink += 1;
                if dv < 10.0 && e[3] > 0 {
                    kept += 1;
                }
            }
        }
    }
    assert!(ink > 1000, "{what}: test picture has no text?");
    assert!(diff / n > 15.0, "{what}: the area barely changed (mean diff {:.1})", diff / n);
    assert!(kept * 50 < ink, "{what}: {kept} of {ink} text pixels survived");
}

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("clipper-redact-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// A red solid fill: unlike black it can't pass for the text it covers.
const EFFECTS: [Effect; 3] = [Effect::Blur(2.0), Effect::Pixelate(2.0), Effect::Solid([200, 30, 30, 255])];

#[test]
fn compress_never_brings_redacted_pixels_back() {
    let dir = tmp("compress");
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        for jpeg in [false, true] {
            let name = format!("shot{k}.{}", if jpeg { "jpg" } else { "png" });
            let (path, original) = redacted_file(&dir, &name, effect, jpeg);
            let file_bytes = std::fs::read(&path).unwrap();
            for output in compress::Output::ALL {
                for quality in [100u8, 40] {
                    let s = compress::Settings { output, quality, ..compress::Settings::default() };
                    let out = compress::compress_file(&path, &s, &|| false).unwrap();
                    // Even "already optimized" must never hand back the original file.
                    assert_ne!(out.bytes, file_bytes, "{name} {output:?}: the original file came back");
                    let back = decode::load_bytes(&out.bytes).unwrap().rgba;
                    assert_hidden(&original, &back, &format!("compress {name} {output:?} q{quality}"));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn convert_never_brings_redacted_pixels_back() {
    let dir = tmp("convert-tool");
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        for jpeg in [false, true] {
            let name = format!("shot{k}.{}", if jpeg { "jpg" } else { "png" });
            let (path, original) = redacted_file(&dir, &name, effect, jpeg);
            for target in convert::Target::ALL.into_iter().filter(|t| t.unavailable().is_none()) {
                let out = convert::convert_file(&path, &convert::Settings { target, ..Default::default() }, &|| false).unwrap();
                // Even PNG to PNG (or JPG to JPG): the render is written, never the file.
                assert!(!out.already, "{name} {target:?}: the edited file was left as it is");
                let back = match target {
                    convert::Target::Pdf => pdf::read::images(&out.bytes).remove(0),
                    // 800 × 400 becomes 256 × 128 in the middle of a 256 px square.
                    convert::Target::Ico => image::imageops::crop_imm(&decode::load_bytes(&out.bytes).unwrap().rgba, 0, 64, 256, 128).to_image(),
                    _ => decode::load_bytes(&out.bytes).unwrap().rgba,
                };
                assert_hidden(&original, &back, &format!("convert {name} to {target:?}"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn copy_keeps_redactions_and_passes_plain_pngs_through() {
    let dir = tmp("copy");
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        for jpeg in [false, true] {
            let (path, original) = redacted_file(&dir, &format!("shot{k}.{}", if jpeg { "jpg" } else { "png" }), effect, jpeg);
            let bytes = crate::editor::clipboard_png(&path).unwrap();
            assert_eq!(decode::Source::sniff(&bytes), decode::Source::Png);
            assert_ne!(bytes, std::fs::read(&path).unwrap(), "{effect:?}: the original file was copied");
            let back = decode::load_bytes(&bytes).unwrap().rgba;
            assert_eq!(back, crate::editor::baked(&path).unwrap(), "{effect:?}: Copy must be the render, losslessly");
            assert_hidden(&original, &back, &format!("copy {effect:?}"));
        }
    }
    // No project file: a PNG goes as its own bytes; another format becomes a PNG of it.
    let plain = dir.join("plain.png");
    secret(800, 400).save(&plain).unwrap();
    assert_eq!(crate::editor::clipboard_png(&plain).unwrap(), std::fs::read(&plain).unwrap());
    let jpg = dir.join("plain.jpg");
    std::fs::write(&jpg, codec::jpg(&secret(800, 400), 95, [255; 3], &codec::Meta::default()).unwrap()).unwrap();
    let bytes = crate::editor::clipboard_png(&jpg).unwrap();
    assert_eq!(decode::load_bytes(&bytes).unwrap().rgba, decode::load(&jpg).unwrap().rgba);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_export_format_keeps_redactions() {
    let dir = tmp("convert");
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        let (path, original) = redacted_file(&dir, &format!("shot{k}.png"), effect, false);
        // The Export dialog encodes the render (what `baked` returns).
        let render = crate::editor::baked(&path).unwrap();
        for f in codec::Format::ALL {
            if f.unavailable().is_some() {
                continue;
            }
            let bytes = codec::encode(&render, f, &codec::Options::default(), &codec::Meta::default()).unwrap();
            let back = if f == codec::Format::Pdf { pdf::read::images(&bytes).remove(0) } else { decode::load_bytes(&bytes).unwrap().rgba };
            assert_hidden(&original, &back, &format!("export {f:?} {effect:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn background_removal_starts_from_the_redacted_render() {
    let dir = tmp("cutout");
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        let (path, original) = redacted_file(&dir, &format!("shot{k}.png"), effect, false);
        // What the tools load is the render.
        assert_hidden(&original, &super::load_pixels(&path).unwrap(), "load_pixels");
        // A mask that keeps everything, and one whose soft edge runs through the redaction
        // (color spill unmixing reads neighbors there).
        let full = GrayImage::from_pixel(800, 400, image::Luma([255]));
        let edge = GrayImage::from_fn(800, 400, |x, _| image::Luma([(x as f32 / 800.0 * 255.0) as u8]));
        for (mask, spill) in [(&full, false), (&full, true), (&edge, true)] {
            let (cut, _) = super::render_cutout(&path, mask, &[], &crate::bgremove::refine::Edge { spill, ..Default::default() }, &super::Backdrop::Color([255, 255, 255])).unwrap();
            assert_hidden(&original, &cut, &format!("cutout {effect:?} spill {spill}"));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pdf_merge_uses_the_render_not_the_file() {
    let dir = tmp("pdf");
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        for jpeg in [false, true] {
            let (path, original) = redacted_file(&dir, &format!("shot{k}.{}", if jpeg { "jpg" } else { "png" }), effect, jpeg);
            // An edited JPEG is never passed through as-is (that would be the original).
            assert!(matches!(pdf::Source::from_file(&path).unwrap(), pdf::Source::Pixels { .. }));
            for quality in [100u8, 60] {
                let dest = dir.join(format!("out{k}-{jpeg}-{quality}.pdf"));
                let setup = pdf::Setup { quality, size: pdf::PageSize::A4, ..pdf::Setup::default() };
                assert_eq!(pdf::merge_files(&[path.clone()], &setup, &dest, &|_| true).unwrap(), 1);
                let back = pdf::read::images(&std::fs::read(&dest).unwrap()).remove(0);
                assert_hidden(&original, &back, &format!("pdf {effect:?} jpeg {jpeg} q{quality}"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merging_never_brings_redacted_pixels_back() {
    let dir = tmp("merge");
    let mut originals = Vec::new();
    let mut paths = Vec::new();
    for (k, effect) in EFFECTS.into_iter().enumerate() {
        let (path, original) = redacted_file(&dir, &format!("shot{k}.png"), effect, k == 1);
        paths.push(path);
        originals.push(original);
    }
    let board = crate::editor::view::new_merge(&paths, &dir).unwrap();
    // The board's layers are copies on disk: each has to be the render, not the original.
    let doc = crate::editor::load_doc(&board).unwrap();
    let layers: Vec<PathBuf> = doc.images().into_iter().map(|o| match &o.kind { Kind::Image(i) => i.src.clone(), _ => unreachable!() }).collect();
    assert_eq!(layers.len(), paths.len());
    for (layer, original) in layers.iter().zip(&originals) {
        assert_hidden(original, &decode::load(layer).unwrap().rgba, &format!("merge {}", layer.display()));
    }
    let _ = std::fs::remove_dir_all(&dir);
}
