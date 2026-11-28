//! The Compressor: re-encodes a picture smaller, never larger, never over the original.
//!
//! - Input: the file's pixels, upright and in sRGB; an edited screenshot is used as rendered
//!   (redactions baked in), so nothing hidden comes back.
//! - PNG to PNG without changes asked for: a lossless oxipng pass over the file itself (exact
//!   pixels, any bit depth). "Reduce colors" quantizes to 256 colors first.
//! - JPG: progressive, optimized Huffman tables, chroma subsampling picked by quality, an sRGB
//!   profile kept. WebP: lossy with the slider, or lossless. Transparency kept unless turned
//!   off (or JPG, which has none: flattened onto white).
//! - Never larger: if the result isn't smaller than the input, the input bytes are kept
//!   ("Already optimized"). For an edited screenshot the input is its render, losslessly
//!   encoded, never the original file (which still holds what was redacted).

use super::codec::{self, Format, Meta, Options, PngLevel};
use super::decode::{self, Source};
use anyhow::{Result, anyhow};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Output {
    #[default]
    Same,
    Jpg,
    Png,
    Webp,
}

impl Output {
    pub const ALL: [Output; 4] = [Output::Same, Output::Jpg, Output::Png, Output::Webp];
    pub fn label(self) -> &'static str {
        match self {
            Output::Same => "Same",
            Output::Jpg => "JPG",
            Output::Png => "PNG",
            Output::Webp => "WebP",
        }
    }
}

/// Long-side limits offered; 0 = original size.
pub const MAX_DIMS: [u32; 5] = [0, 4096, 2560, 1920, 1280];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(default)]
pub struct Settings {
    pub output: Output,
    /// 1..=100 (JPG, lossy WebP, HEIC).
    pub quality: u8,
    /// Longest side in pixels; 0 = keep.
    pub max_dim: u32,
    pub strip_metadata: bool,
    pub keep_transparency: bool,
    /// PNG: up to 256 colors.
    pub reduce_colors: bool,
    pub webp_lossless: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { output: Output::Same, quality: 80, max_dim: 0, strip_metadata: true, keep_transparency: true, reduce_colors: false, webp_lossless: false }
    }
}

impl Settings {
    /// The format a source becomes.
    pub fn format_for(&self, source: Source) -> Format {
        match self.output {
            Output::Jpg => Format::Jpg,
            Output::Png => Format::Png,
            Output::Webp => Format::Webp,
            Output::Same => match source {
                Source::Jpg => Format::Jpg,
                Source::Webp => Format::Webp,
                Source::Tiff => Format::Tiff,
                Source::Heic if Format::Heic.unavailable().is_none() => Format::Heic,
                Source::Heic => Format::Jpg,
                Source::Png | Source::Other => Format::Png,
            },
        }
    }

    /// Whether the quality slider does anything for this format.
    pub fn uses_quality(&self, format: Format) -> bool {
        match format {
            Format::Jpg | Format::Heic => true,
            Format::Webp => !self.webp_lossless,
            _ => false,
        }
    }
}

/// Why the slider is off, shown under it.
pub fn lossless_note(format: Format, s: &Settings) -> Option<&'static str> {
    match format {
        Format::Png if !s.reduce_colors => Some("PNG is lossless. Use Reduce colors for a smaller file."),
        Format::Png => Some("PNG is lossless; Reduce colors makes it smaller."),
        Format::Tiff => Some("TIFF is lossless here: it is recompressed with Deflate."),
        Format::Webp if s.webp_lossless => Some("Lossless WebP keeps every pixel."),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    /// What to write: the new file, or the input's bytes when already optimized.
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    /// The size compared against (the file, or an edited screenshot's lossless render).
    pub before: u64,
    pub after: u64,
    pub already_optimized: bool,
    /// Output size in pixels.
    #[cfg_attr(not(test), allow(dead_code))]
    pub size: (u32, u32),
}

impl Outcome {
    /// 0..=100.
    pub fn percent_saved(&self) -> f32 {
        if self.before == 0 { 0.0 } else { (1.0 - self.after as f32 / self.before as f32).max(0.0) * 100.0 }
    }
}

fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Whether a WebP file is lossless (VP8L).
fn webp_lossless(bytes: &[u8]) -> bool {
    bytes.windows(4).take(64).any(|w| w == b"VP8L")
}

/// Compresses one file. `cancel` is polled between steps.
pub fn compress_file(path: &Path, s: &Settings, cancel: &dyn Fn() -> bool) -> Result<Outcome> {
    let bytes = std::fs::read(path).map_err(|e| anyhow!("Could not read {}: {e}", path.display()))?;
    if crate::editor::load_doc(path).is_some() {
        // Edited: the render is the input (the original file still has what was redacted).
        let render = crate::editor::baked(path)?;
        let source = Source::Png;
        let baseline = codec::png(&render, PngLevel::Fast, false, &Meta::default())?;
        return compress_pixels(render, source, None, Meta::default(), &baseline, "png", s, cancel);
    }
    let ext: &'static str = match ext_of(path).as_str() {
        "jpg" | "jpeg" => "jpg",
        "webp" => "webp",
        "tif" | "tiff" => "tiff",
        "heic" | "heif" => "heic",
        _ => "png",
    };
    compress_bytes(&bytes, ext, s, cancel)
}

/// Compresses an encoded picture whose file extension is `ext`.
pub fn compress_bytes(bytes: &[u8], ext: &'static str, s: &Settings, cancel: &dyn Fn() -> bool) -> Result<Outcome> {
    let d = decode::load_bytes(bytes)?;
    if cancel() {
        return Err(anyhow!(super::CANCELLED));
    }
    let format = s.format_for(d.source);
    let size = d.rgba.dimensions();
    let needs_resize = s.max_dim > 0 && size.0.max(size.1) > s.max_dim;
    let flatten = !s.keep_transparency && d.has_alpha();
    // PNG → PNG with nothing asked for that changes pixels: optimize the file itself.
    if format == Format::Png && d.source == Source::Png && !s.reduce_colors && !needs_resize && !flatten && !d.converted && d.orientation == 1 {
        let mut opts = oxipng::Options::from_preset(png_preset(size.0, size.1));
        opts.optimize_alpha = true;
        opts.strip = if s.strip_metadata { oxipng::StripChunks::Safe } else { oxipng::StripChunks::None };
        let out = oxipng::optimize_from_memory(bytes, &opts).map_err(|e| anyhow!("PNG: {e}"))?;
        return Ok(finish(out, "png", bytes, ext, size));
    }
    let meta = Meta { icc: d.icc.clone(), exif: if s.strip_metadata { None } else { d.exif.clone() } };
    let mut s2 = *s;
    // Lossless WebP stays lossless when kept as WebP.
    if s.output == Output::Same && d.source == Source::Webp && webp_lossless(bytes) {
        s2.webp_lossless = true;
    }
    compress_pixels(d.rgba, d.source, Some(format), meta, bytes, ext, &s2, cancel)
}

#[allow(clippy::too_many_arguments)]
fn compress_pixels(mut img: RgbaImage, source: Source, format: Option<Format>, meta: Meta, baseline: &[u8], baseline_ext: &'static str, s: &Settings, cancel: &dyn Fn() -> bool) -> Result<Outcome> {
    let format = format.unwrap_or_else(|| s.format_for(source));
    if s.max_dim > 0 && img.width().max(img.height()) > s.max_dim {
        let (w, h) = super::resize::fit_long_side(img.width(), img.height(), s.max_dim);
        img = super::resize::rgba(&img, w, h);
    }
    if cancel() {
        return Err(anyhow!(super::CANCELLED));
    }
    if !s.keep_transparency && codec::has_alpha(&img) {
        img = codec::flatten_rgba(&img, [255, 255, 255]);
    }
    let o = Options {
        quality: s.quality.clamp(1, 100),
        png_level: if png_preset(img.width(), img.height()) == 0 { PngLevel::Fast } else { PngLevel::Balanced },
        reduce_colors: s.reduce_colors,
        webp_lossless: s.webp_lossless,
        tiff: codec::TiffCompression::Deflate,
        dpi: 72,
        matte: [255, 255, 255],
    };
    let size = img.dimensions();
    let out = codec::encode(&img, format, &o, &meta)?;
    Ok(finish(out, format.ext(), baseline, baseline_ext, size))
}

/// oxipng effort by size: big pictures get the quick preset (on a 12 MP photo it is 4–5×
/// faster for a file ~4% larger), so a batch keeps moving.
fn png_preset(w: u32, h: u32) -> u8 {
    if w as u64 * h as u64 > 6_000_000 { 0 } else { 2 }
}

/// Picks the smaller of the result and the input ("Already optimized" when it's the input).
fn finish(out: Vec<u8>, ext: &'static str, input: &[u8], input_ext: &'static str, size: (u32, u32)) -> Outcome {
    let before = input.len() as u64;
    if out.len() as u64 >= before {
        return Outcome { bytes: input.to_vec(), ext: input_ext, before, after: before, already_optimized: true, size };
    }
    Outcome { after: out.len() as u64, bytes: out, ext, before, already_optimized: false, size }
}

/// `<stem>_compressed.<ext>` in `dir` (never the original's path).
pub fn output_path(original: &Path, dir: &Path, ext: &str) -> PathBuf {
    let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    codec::unique_path(dir, &format!("{stem}_compressed"), ext)
}

/// Writes the outcome next to the original (or into `dir`). Never overwrites anything.
pub fn save(original: &Path, out: &Outcome, dir: Option<&Path>) -> Result<PathBuf> {
    let dir = dir.map(Path::to_path_buf).or_else(|| original.parent().map(Path::to_path_buf)).unwrap_or_default();
    let dest = output_path(original, &dir, out.ext);
    debug_assert_ne!(dest, original);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &out.bytes))
        .map_err(|e| anyhow!("Could not write {}: {e}", dest.display()))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> bool {
        false
    }

    fn photo(w: u32, h: u32) -> RgbaImage {
        let mut seed = 99u32;
        RgbaImage::from_fn(w, h, |x, y| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = ((seed >> 26) as i32) - 32;
            let c = |v: i32| (v + n / 4).clamp(0, 255) as u8;
            image::Rgba([c((x * 255 / w) as i32), c((y * 255 / h) as i32), c(((x + y) * 128 / (w + h)) as i32 + 60), 255])
        })
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clipper-compress-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn png_optimizer_is_lossless() {
        // A screenshot-like PNG written without effort (fast, unfiltered).
        let img = RgbaImage::from_fn(300, 200, |x, y| if (x / 20 + y / 20) % 2 == 0 { image::Rgba([240, 240, 245, 255]) } else { image::Rgba([30, 80, (x % 255) as u8, 255]) });
        let mut raw = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(&mut raw, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::NoFilter)
            .write_image(img.as_raw(), 300, 200, image::ExtendedColorType::Rgba8)
            .unwrap();
        let out = compress_bytes(&raw, "png", &Settings::default(), &none).unwrap();
        assert!(!out.already_optimized && out.after < out.before, "{} vs {}", out.after, out.before);
        assert_eq!(out.ext, "png");
        assert_eq!(decode::load_bytes(&out.bytes).unwrap().rgba, img, "pixels must be identical");
    }

    #[test]
    fn never_larger_already_optimized() {
        // A tiny, already optimal JPEG asked to become a high quality JPEG.
        let img = photo(64, 64);
        let small = codec::jpg(&img, 30, [255; 3], &Meta::default()).unwrap();
        let out = compress_bytes(&small, "jpg", &Settings { quality: 100, ..Settings::default() }, &none).unwrap();
        assert!(out.already_optimized);
        assert_eq!(out.bytes, small, "the input's bytes are kept");
        assert_eq!(out.after, out.before);
        assert_eq!(out.percent_saved(), 0.0);
        // And a PNG that oxipng can't shrink further stays as it is.
        let best = codec::png(&photo(50, 50), PngLevel::Smallest, false, &Meta::default()).unwrap();
        let again = compress_bytes(&best, "png", &Settings::default(), &none).unwrap();
        assert!(again.after <= again.before);
    }

    #[test]
    fn jpeg_quality_resize_flatten_and_formats() {
        let img = photo(800, 600);
        let big = codec::jpg(&img, 98, [255; 3], &Meta::default()).unwrap();
        let lo = compress_bytes(&big, "jpg", &Settings { quality: 40, ..Settings::default() }, &none).unwrap();
        let hi = compress_bytes(&big, "jpg", &Settings { quality: 80, ..Settings::default() }, &none).unwrap();
        assert!(lo.after <= hi.after && hi.after < big.len() as u64);
        // Max dimension.
        let r = compress_bytes(&big, "jpg", &Settings { max_dim: 400, ..Settings::default() }, &none).unwrap();
        assert_eq!(r.size, (400, 300));
        assert_eq!(decode::load_bytes(&r.bytes).unwrap().rgba.dimensions(), (400, 300));
        // To WebP.
        let w = compress_bytes(&big, "jpg", &Settings { output: Output::Webp, ..Settings::default() }, &none).unwrap();
        assert_eq!(w.ext, "webp");
        assert_eq!(&w.bytes[0..4], b"RIFF");
        // Transparency off: a transparent PNG to PNG comes out opaque on white.
        let mut t = photo(100, 100);
        for p in t.pixels_mut().take(5000) {
            p[3] = 0;
        }
        let png = codec::png(&t, PngLevel::Fast, false, &Meta::default()).unwrap();
        let flat = compress_bytes(&png, "png", &Settings { keep_transparency: false, reduce_colors: true, ..Settings::default() }, &none).unwrap();
        let back = decode::load_bytes(&flat.bytes).unwrap().rgba;
        assert!(back.pixels().all(|p| p[3] == 255));
        assert!(back.get_pixel(0, 0)[0] > 240);
        // Slider note for lossless output.
        assert!(lossless_note(Format::Png, &Settings::default()).unwrap().contains("Reduce colors"));
        assert!(lossless_note(Format::Jpg, &Settings::default()).is_none());
    }

    #[test]
    fn saves_new_files_and_never_touches_the_original() {
        let dir = tmp("save");
        let orig = dir.join("shot.jpg");
        let bytes = codec::jpg(&photo(400, 300), 97, [255; 3], &Meta::default()).unwrap();
        std::fs::write(&orig, &bytes).unwrap();
        let out = compress_file(&orig, &Settings::default(), &none).unwrap();
        let a = save(&orig, &out, None).unwrap();
        let b = save(&orig, &out, None).unwrap();
        assert_eq!(a.file_name().unwrap(), "shot_compressed.jpg");
        assert_eq!(b.file_name().unwrap(), "shot_compressed-2.jpg");
        assert_eq!(std::fs::read(&orig).unwrap(), bytes, "original unchanged");
        // Into a chosen folder.
        let other = dir.join("out");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(save(&orig, &out, Some(&other)).unwrap().parent().unwrap(), other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn metadata_stripped_by_default_and_orientation_applied() {
        let img = photo(60, 40);
        let mut enc_out = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut enc_out, 98);
        enc.add_exif_metadata(&super::super::exif::with_orientation(6, true)).unwrap();
        enc.encode(&codec::flatten(&img, [0; 3]), 60, 40, jpeg_encoder::ColorType::Rgb).unwrap();
        let out = compress_bytes(&enc_out, "jpg", &Settings::default(), &none).unwrap();
        assert!(!out.bytes.windows(4).any(|w| w == b"Exif"));
        // Turned upright: 40×60 now, with nothing left to turn it again.
        assert_eq!(out.size, (40, 60));
        let kept = compress_bytes(&enc_out, "jpg", &Settings { strip_metadata: false, ..Settings::default() }, &none).unwrap();
        let back = decode::load_bytes(&kept.bytes).unwrap();
        assert_eq!(back.rgba.dimensions(), (40, 60), "kept EXIF says upright");
    }

    #[test]
    fn cancel_stops() {
        let bytes = codec::jpg(&photo(100, 100), 90, [255; 3], &Meta::default()).unwrap();
        let err = compress_bytes(&bytes, "jpg", &Settings::default(), &|| true).unwrap_err();
        assert_eq!(err.to_string(), super::super::CANCELLED);
    }

    use image::ImageEncoder;
}
