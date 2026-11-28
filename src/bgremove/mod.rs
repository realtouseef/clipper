//! Background removal: a subject mask from a local model, refined at full resolution, applied
//! non-destructively (the mask lives apart from the picture, which is never changed).
//!
//! Engines (behind the `Masker` trait, same output contract):
//! - Standard: U²-Netp (Apache-2.0), 4.6 MB, 320 px input. Fast on the CPU.
//! - Higher quality: BiRefNet general lite (MIT), 224 MB, 1024 px input.
//! - Apple: Vision's subject lifting (macOS 14+), built into the system, nothing to download.
//!
//! Models are downloaded on demand through the model manager (`crate::models`: resume,
//! SHA256 check, delete) and never bundled. Inference runs locally; no network.
//! RMBG models are not used: their license is non-commercial.

pub mod onnx;
pub mod refine;
pub mod vision;

use crate::models::Model;
use anyhow::{Result, anyhow};
use image::{GrayImage, RgbaImage};
use refine::Confidence;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[cfg(test)]
const REMBG: &str = "https://github.com/danielgatis/rembg/releases/download/v0.0.0/";

/// U²-Netp: the small U²-Net (Qin et al. 2020), Apache-2.0. ONNX export hosted by rembg (MIT).
pub const STANDARD_MODEL: Model = Model {
    id: "u2netp",
    name: "Standard (U²-Netp)",
    file: "u2netp.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/u2netp.onnx",
    sha256: "309c8469258dda742793dce0ebea8e6dd393174f89934733ecc8b14c76f4ddd8",
    size: 4574861,
    ram_mb: 300,
    english_only: false,
};

/// BiRefNet general lite (Zheng et al. 2024, Swin-T backbone), MIT. ONNX export hosted by rembg.
pub const HIGH_MODEL: Model = Model {
    id: "birefnet-lite",
    name: "Higher quality (BiRefNet lite)",
    file: "birefnet-general-lite.onnx",
    url: "https://github.com/danielgatis/rembg/releases/download/v0.0.0/BiRefNet-general-bb_swin_v1_tiny-epoch_232.onnx",
    sha256: "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333",
    size: 224005088,
    ram_mb: 1500,
    english_only: false,
};

/// How to feed a model.
pub struct Spec {
    pub label: &'static str,
    pub model: &'static Model,
    /// Square input size in pixels.
    pub input: u32,
    pub mean: [f32; 3],
    pub std: [f32; 3],
    /// The model outputs logits (apply a sigmoid).
    pub sigmoid: bool,
}

const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

pub static STANDARD: Spec = Spec { label: "Standard", model: &STANDARD_MODEL, input: 320, mean: IMAGENET_MEAN, std: IMAGENET_STD, sigmoid: false };
pub static HIGH: Spec = Spec { label: "Higher quality", model: &HIGH_MODEL, input: 1024, mean: IMAGENET_MEAN, std: IMAGENET_STD, sigmoid: true };

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Engine {
    #[default]
    Standard,
    HighQuality,
    Apple,
}

impl Engine {
    pub const ALL: [Engine; 3] = [Engine::Standard, Engine::HighQuality, Engine::Apple];

    pub fn label(self) -> &'static str {
        match self {
            Engine::Standard => "Standard",
            Engine::HighQuality => "Higher quality",
            Engine::Apple => "Apple Vision",
        }
    }

    pub fn detail(self) -> String {
        match self {
            Engine::Standard => format!("U²-Netp, {}, about {} MB of memory. Fast.", STANDARD_MODEL.size_label(), STANDARD_MODEL.ram_mb),
            Engine::HighQuality => format!("BiRefNet lite, {}, about {:.1} GB of memory. Finer hair and edges, slower.", HIGH_MODEL.size_label(), HIGH_MODEL.ram_mb as f32 / 1000.0),
            Engine::Apple => "Built into macOS. Nothing to download.".into(),
        }
    }

    pub fn model(self) -> Option<&'static Model> {
        match self {
            Engine::Standard => Some(&STANDARD_MODEL),
            Engine::HighQuality => Some(&HIGH_MODEL),
            Engine::Apple => None,
        }
    }

    /// Ready to run: its model is installed (Apple: the helper exists).
    pub fn ready(self) -> bool {
        match self.model() {
            Some(m) => m.installed(),
            None => vision::available(),
        }
    }

    fn masker(self) -> Box<dyn Masker> {
        match self {
            Engine::Standard => Box::new(OnnxMasker(&STANDARD)),
            Engine::HighQuality => Box::new(OnnxMasker(&HIGH)),
            Engine::Apple => Box::new(vision::VisionMasker),
        }
    }
}

/// A raw subject mask: `w`×`h` values in 0..1 (any size; it is refined to the picture's).
pub struct Raw {
    pub p: Vec<f32>,
    pub w: u32,
    pub h: u32,
    pub confidence: Confidence,
}

/// Something that finds the subject of a picture. ONNX models and Apple Vision implement it.
pub trait Masker: Send + Sync {
    fn mask(&self, img: &RgbaImage) -> Result<Raw>;
}

struct OnnxMasker(&'static Spec);

impl Masker for OnnxMasker {
    fn mask(&self, img: &RgbaImage) -> Result<Raw> {
        let mut p = onnx::predict(img, self.0)?;
        let confidence = refine::confidence(&p);
        // Stretch the range (as the models' reference code does), unless nothing was found:
        // stretching noise would invent a subject.
        if !confidence.low() {
            refine::normalize(&mut p);
        }
        Ok(Raw { p, w: self.0.input, h: self.0.input, confidence })
    }
}

/// The result for one picture: the refined full-resolution mask (before edge controls and
/// brushes, which are applied on top and can be changed any time).
#[derive(Clone)]
pub struct Cutout {
    pub mask: GrayImage,
    pub low_confidence: bool,
}

pub const LOW_CONFIDENCE_NOTE: &str = "No clear subject found. Try the higher quality model or paint the mask by hand.";

/// Finds the subject of `img` with `engine` and refines the mask to full resolution.
pub fn remove(img: &RgbaImage, engine: Engine) -> Result<Cutout> {
    if img.width() == 0 || img.height() == 0 {
        return Err(anyhow!("The picture is empty"));
    }
    let raw = engine.masker().mask(img)?;
    let mask = refine::guided_upsample(img, &raw.p, raw.w, raw.h);
    Ok(Cutout { mask, low_confidence: raw.confidence.low() })
}

/// Output format for cutouts.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum CutFormat {
    #[default]
    Png,
    Webp,
}

impl CutFormat {
    pub const ALL: [CutFormat; 2] = [CutFormat::Png, CutFormat::Webp];
    pub fn label(self) -> &'static str {
        match self {
            CutFormat::Png => "PNG",
            CutFormat::Webp => "WebP",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            CutFormat::Png => "png",
            CutFormat::Webp => "webp",
        }
    }
    pub fn encode(self, img: &RgbaImage) -> Result<Vec<u8>> {
        use crate::imaging::codec;
        match self {
            CutFormat::Png => codec::png(img, codec::PngLevel::Fast, false, &codec::Meta::default()),
            CutFormat::Webp => codec::webp(img, 92, false),
        }
    }
}

/// Writes `<stem>_nobg.<ext>` into `dir`, and with `mask` also `<stem>_nobg_mask.png` (new
/// files; the original is never touched). Returns the cutout's path and the mask's, if written.
pub fn save(original: &Path, dir: &Path, cut: &RgbaImage, mask: Option<&GrayImage>, format: CutFormat) -> Result<(PathBuf, Option<PathBuf>)> {
    let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    let dest = crate::imaging::codec::unique_path(dir, &format!("{stem}_nobg"), format.ext());
    let write = |p: &Path, bytes: &[u8]| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(p)
            .and_then(|mut f| std::io::Write::write_all(&mut f, bytes))
            .map_err(|e| anyhow!("Could not write {}: {e}", p.display()))
    };
    write(&dest, &format.encode(cut)?)?;
    let Some(mask) = mask else { return Ok((dest, None)) };
    let mask_stem = format!("{}_mask", dest.file_stem().and_then(|s| s.to_str()).unwrap_or("image_nobg"));
    let mask_path = crate::imaging::codec::unique_path(dir, &mask_stem, "png");
    let mut mask_png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut mask_png).write_image(mask.as_raw(), mask.width(), mask.height(), image::ExtendedColorType::L8)?;
    write(&mask_path, &mask_png)?;
    Ok((dest, Some(mask_path)))
}

use image::ImageEncoder;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_checksums_and_names() {
        for m in [&STANDARD_MODEL, &HIGH_MODEL] {
            assert_eq!(m.sha256.len(), 64);
            assert!(m.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(m.url.starts_with(REMBG));
            assert!(m.size > 1_000_000);
        }
        assert!(STANDARD_MODEL.url.ends_with("u2netp.onnx"));
        assert!(Engine::Apple.model().is_none());
    }

    /// Downloaded models are exactly the files the catalog names (SHA256).
    #[test]
    fn installed_models_match_their_checksums() {
        use sha2::{Digest, Sha256};
        for m in [&STANDARD_MODEL, &HIGH_MODEL] {
            if !m.installed() {
                eprintln!("{} not installed: skipped", m.id);
                continue;
            }
            let bytes = std::fs::read(m.path()).unwrap();
            let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(sum, m.sha256, "{}", m.id);
        }
    }

    /// A sticker (with its own transparency) laid over a photo: the ground truth is the
    /// sticker's alpha.
    fn sticker_on_photo(svg: &str, w: u32, h: u32) -> (RgbaImage, GrayImage) {
        use resvg::{tiny_skia, usvg};
        let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap();
        let side = w.min(h) as f32 * 0.6;
        let k = side / tree.size().width().max(tree.size().height());
        let mut pm = tiny_skia::Pixmap::new(w, h).unwrap();
        let (ox, oy) = ((w as f32 - tree.size().width() * k) / 2.0, (h as f32 - tree.size().height() * k) / 2.0);
        resvg::render(&tree, tiny_skia::Transform::from_scale(k, k).post_translate(ox, oy), &mut pm.as_mut());
        let sticker = RgbaImage::from_fn(w, h, |x, y| {
            let c = pm.pixel(x, y).unwrap().demultiply();
            image::Rgba([c.red(), c.green(), c.blue(), c.alpha()])
        });
        let photo = image::open(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/backgrounds/16-sky.jpg")).unwrap().to_rgba8();
        let mut img = image::imageops::resize(&photo, w, h, image::imageops::FilterType::Triangle);
        image::imageops::overlay(&mut img, &sticker, 0, 0);
        let truth = GrayImage::from_fn(w, h, |x, y| image::Luma([sticker.get_pixel(x, y)[3]]));
        (img, truth)
    }

    fn iou(a: &GrayImage, b: &GrayImage) -> f32 {
        let (mut i, mut u) = (0u64, 0u64);
        for (p, q) in a.pixels().zip(b.pixels()) {
            let (x, y) = (p[0] > 127, q[0] > 127);
            i += (x && y) as u64;
            u += (x || y) as u64;
        }
        i as f32 / u.max(1) as f32
    }

    /// End to end with every engine that is ready on this Mac (models installed). Runs offline.
    #[test]
    fn cuts_out_objects_and_screenshots() {
        let stickers = [include_str!("../../assets/stickers/react-thumbs-up.svg"), include_str!("../../assets/stickers/shape-heart.svg"), include_str!("../../assets/stickers/badge-star.svg")];
        // A screenshot: a light app window with text-like bars over a wallpaper.
        let wall = image::open(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/backgrounds/27-moss.jpg")).unwrap().to_rgba8();
        let mut shot = image::imageops::resize(&wall, 1440, 900, image::imageops::FilterType::Triangle);
        let mut shot_truth = GrayImage::new(1440, 900);
        for y in 200..700u32 {
            for x in 360..1080u32 {
                let bar = y > 260 && (y / 24) % 2 == 0 && x > 400 && x < 400 + (y * 37 % 500);
                shot.put_pixel(x, y, if y < 236 { image::Rgba([230, 230, 235, 255]) } else if bar { image::Rgba([60, 60, 70, 255]) } else { image::Rgba([250, 250, 252, 255]) });
                shot_truth.put_pixel(x, y, image::Luma([255]));
            }
        }
        let mut scores = Vec::new();
        for engine in Engine::ALL {
            if !engine.ready() {
                eprintln!("{engine:?} not ready: skipped");
                continue;
            }
            for (k, svg) in stickers.iter().enumerate() {
                let (img, truth) = sticker_on_photo(svg, 1200, 900);
                let t = std::time::Instant::now();
                let cut = remove(&img, engine).unwrap();
                let score = iou(&cut.mask, &truth);
                eprintln!("{engine:?} sticker {k}: IoU {score:.3}, {:?}, low confidence {}", t.elapsed(), cut.low_confidence);
                if let Some(dir) = std::env::var_os("CLIPPER_KEEP") {
                    let c = refine::compose(&img, &cut.mask, true, None);
                    let _ = c.save(std::path::Path::new(&dir).join(format!("cut-{engine:?}-{k}.png")));
                    let _ = img.save(std::path::Path::new(&dir).join(format!("in-{k}.png")));
                }
                scores.push((engine, k, score));
                assert!(!cut.low_confidence);
            }
            let cut = remove(&shot, engine).unwrap();
            let score = iou(&cut.mask, &shot_truth);
            eprintln!("{engine:?} screenshot: IoU {score:.3}, low confidence {}", cut.low_confidence);
            if let Some(dir) = std::env::var_os("CLIPPER_KEEP") {
                let _ = refine::compose(&shot, &cut.mask, true, None).save(std::path::Path::new(&dir).join(format!("cut-{engine:?}-shot.png")));
            }
            assert!(score > 0.8, "{engine:?} screenshot IoU {score}");
        }
        // Every engine gets the plain cases right; the badge on bright clouds is hard for the
        // small model (it keeps some clouds), so the bar there is the best engine's.
        for (engine, k, score) in &scores {
            if *k < 2 {
                assert!(*score > 0.9, "{engine:?} sticker {k}: IoU {score}");
            }
        }
        if let Some(best) = scores.iter().filter(|s| s.1 == 2).map(|s| s.2).reduce(f32::max) {
            assert!(best > 0.85, "badge: best IoU {best}");
        }
    }

    /// A picture with nothing in it gets the honest "no clear subject" flag (and no invented
    /// cutout).
    #[test]
    fn flat_pictures_have_no_clear_subject() {
        let flat = RgbaImage::from_pixel(640, 480, image::Rgba([128, 128, 132, 255]));
        for engine in Engine::ALL {
            if !engine.ready() {
                continue;
            }
            let cut = remove(&flat, engine).unwrap();
            let kept = cut.mask.pixels().filter(|p| p[0] > 127).count();
            eprintln!("{engine:?} on a flat picture: low confidence {}, {kept} pixels kept", cut.low_confidence);
            assert!(cut.low_confidence || kept == 0, "{engine:?}");
        }
        // The flag itself, from raw outputs.
        assert!(refine::confidence(&[0.02; 400]).low());
        assert!(refine::confidence(&[0.5; 400]).low(), "all unsure");
        let mut clear = vec![0.01f32; 400];
        clear[100..200].fill(0.99);
        assert!(!refine::confidence(&clear).low());
    }

    #[test]
    fn saves_the_cutout_and_the_mask_only_when_asked() {
        let dir = std::env::temp_dir().join(format!("clipper-nobg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let orig = dir.join("cat.jpg");
        std::fs::write(&orig, b"original").unwrap();
        let cut = RgbaImage::from_fn(20, 10, |x, _| image::Rgba([200, 10, 10, if x < 10 { 0 } else { 255 }]));
        let mask = GrayImage::from_fn(20, 10, |x, _| image::Luma([if x < 10 { 0 } else { 255 }]));
        for f in CutFormat::ALL {
            let (a, m) = save(&orig, &dir, &cut, Some(&mask), f).unwrap();
            assert_eq!(a.extension().unwrap(), f.ext());
            let back = crate::imaging::decode::load(&a).unwrap().rgba;
            assert_eq!(back.get_pixel(2, 2)[3], 0);
            assert_eq!(back.get_pixel(15, 2)[3], 255);
            assert_eq!(image::open(m.unwrap()).unwrap().to_luma8(), mask);
        }
        // Without a mask (the default): just the cutout, no _mask file.
        let before = std::fs::read_dir(&dir).unwrap().count();
        let (again, m) = save(&orig, &dir, &cut, None, CutFormat::Png).unwrap();
        assert_eq!(again.file_name().unwrap(), "cat_nobg-2.png");
        assert!(m.is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before + 1);
        assert_eq!(std::fs::read(&orig).unwrap(), b"original");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
