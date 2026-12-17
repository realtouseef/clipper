//! Encoding the rendered document, through the shared encoders (`crate::imaging::codec`).
//! Exports carry pixels only by default: no EXIF, no text chunks, no embedded thumbnail, so
//! nothing of the original survives under a redaction. With metadata kept, the original's
//! EXIF is copied without its thumbnail and maker notes (`imaging::exif::scrub`).

use crate::imaging::codec::{self, Meta};
use anyhow::Result;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use crate::imaging::codec::{Format, PngLevel, TiffCompression};

/// The Export dialog's choices, remembered between runs (`image-export.json`).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub format: Format,
    /// JPG, lossy WebP, HEIC and PDF quality, 1..=100.
    pub quality: u8,
    /// 1 or 2.
    pub scale: u8,
    /// No EXIF in the file (the default). Off: the original's EXIF is copied, minus its
    /// orientation, thumbnail and maker notes.
    pub strip_metadata: bool,
    pub png_level: PngLevel,
    pub webp_lossless: bool,
    pub tiff: TiffCompression,
    /// TIFF resolution tag and PDF page size, at 1×.
    pub dpi: u32,
    /// What JPG (and HEIC without alpha support) fills transparency with.
    pub matte: [u8; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Png,
            quality: 90,
            scale: 1,
            strip_metadata: true,
            png_level: PngLevel::Balanced,
            webp_lossless: false,
            tiff: TiffCompression::Lzw,
            dpi: 144,
            matte: [255, 255, 255],
        }
    }
}

pub const DPI_CHOICES: [u32; 3] = [72, 144, 300];
pub const MATTES: [[u8; 3]; 3] = [[255, 255, 255], [0, 0, 0], [242, 242, 244]];

pub(crate) fn prefs_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Library/Application Support/Clipper/image-export.json")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(prefs_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let p = prefs_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, serde_json::to_string_pretty(self).unwrap_or_default());
    }

    /// The format to write: HEIC falls back to PNG on a Mac that can't write it.
    pub fn effective_format(&self) -> Format {
        if self.format.unavailable().is_some() { Format::Png } else { self.format }
    }

    pub fn options(&self) -> codec::Options {
        codec::Options {
            quality: self.quality.clamp(1, 100),
            png_level: self.png_level,
            reduce_colors: false,
            webp_lossless: self.webp_lossless,
            tiff: self.tiff,
            dpi: self.dpi.max(1) * self.scale.clamp(1, 2) as u32,
            matte: self.matte,
        }
    }
}

/// Encodes with default options for `format` at `quality` (Copy uses PNG).
pub fn encode(img: &RgbaImage, format: Format, quality: u8) -> Result<Vec<u8>> {
    codec::encode(img, format, &codec::Options { quality, ..Settings::default().options() }, &Meta::default())
}

/// Encodes with the dialog's settings.
pub fn encode_with(img: &RgbaImage, s: &Settings, meta: &Meta) -> Result<Vec<u8>> {
    codec::encode(img, s.effective_format(), &s.options(), meta)
}

/// What to write back when metadata isn't stripped: the original's EXIF (scrubbed) for a
/// single screenshot; nothing for a merged board.
pub fn metadata(original: &Path, s: &Settings, board: bool) -> Meta {
    if s.strip_metadata || board {
        return Meta::default();
    }
    let (icc, exif) = crate::imaging::decode::metadata(original);
    Meta { icc, exif }
}

/// `<name>_edited_<timestamp>.<ext>` in `dir`, made unique with `-2`, `-3`… if taken.
pub fn output_path(dir: &Path, name: &str, stamp: &str, format: Format) -> PathBuf {
    codec::unique_path(dir, &format!("{name}_edited_{stamp}"), format.ext())
}

#[cfg(test)]
mod tests {
    use super::super::doc::*;
    use super::super::render::{Cache, render};
    use super::*;

    /// PNG chunk types in a file.
    fn png_chunks(data: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        let mut i = 8;
        while i + 8 <= data.len() {
            let len = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
            out.push(String::from_utf8_lossy(&data[i + 4..i + 8]).to_string());
            i += 12 + len;
        }
        out
    }

    #[test]
    fn exported_files_hold_no_original_pixels_under_redactions() {
        // Text-like original.
        let mut base = RgbaImage::from_pixel(900, 400, image::Rgba([255, 255, 255, 255]));
        let t = super::super::text::rasterize(&"account 4242 4242 4242 4242\n".repeat(8), "", 30.0, 400, [0, 0, 0, 255], Align::Left).unwrap();
        image::imageops::overlay(&mut base, &t.image, 8, 8);
        let area = r(8.0, 8.0, 600.0, 250.0);
        for effect in [Effect::Blur(2.0), Effect::Pixelate(2.0), Effect::Solid([0, 0, 0, 255])] {
            let mut d = Document::new("a.png", (900, 400));
            d.add(Kind::Redact(Redact { area: Area::Rect(area), effect }));
            let out = render(&d, &base, 1.0, &Cache::default());
            for format in Format::ALL {
                if format.unavailable().is_some() {
                    continue;
                }
                let bytes = encode(&out, format, 90).unwrap();
                let back = if format == Format::Pdf {
                    crate::imaging::pdf::read::images(&bytes).remove(0)
                } else {
                    crate::imaging::decode::load_bytes(&bytes).unwrap().rgba
                };
                assert_eq!(back.dimensions(), base.dimensions());
                // Compare the redacted area with the original: it must differ beyond a
                // threshold wherever the original had text.
                let inner = area.inflate(-6.0);
                let (mut ink, mut close) = (0, 0);
                let mut diff = 0.0;
                let mut n = 0.0;
                for y in inner.y as u32..inner.bottom() as u32 {
                    for x in inner.x as u32..inner.right() as u32 {
                        let (o, e) = (base.get_pixel(x, y), back.get_pixel(x, y));
                        let dv = (0..3).map(|k| (o[k] as f32 - e[k] as f32).abs()).sum::<f32>() / 3.0;
                        diff += dv;
                        n += 1.0;
                        if o[0] < 60 {
                            ink += 1;
                            if dv < 8.0 && !matches!(effect, Effect::Solid(_)) {
                                close += 1;
                            }
                        }
                    }
                }
                assert!(diff / n > 20.0, "{effect:?} {format:?}: mean diff {}", diff / n);
                assert!(close * 50 < ink, "{effect:?} {format:?}: {close} of {ink} ink pixels kept");
            }
        }
    }

    #[test]
    fn exports_carry_no_metadata() {
        let img = RgbaImage::from_pixel(32, 32, image::Rgba([1, 2, 3, 255]));
        let png = encode(&img, Format::Png, 90).unwrap();
        // Pixel data only (a palette is pixel data).
        assert!(png_chunks(&png).iter().all(|c| ["IHDR", "PLTE", "tRNS", "IDAT", "IEND"].contains(&c.as_str())), "{:?}", png_chunks(&png));
        let jpg = encode(&img, Format::Jpg, 80).unwrap();
        // No APP1 (EXIF/XMP) segment.
        assert!(!jpg.windows(2).any(|w| w == [0xff, 0xe1]));
        let webp = encode(&img, Format::Webp, 80).unwrap();
        assert_eq!(&webp[0..4], b"RIFF");
        for chunk in [b"EXIF", b"XMP ", b"ICCP"] {
            assert!(!webp.windows(4).any(|w| w == chunk));
        }
        // TIFF and PDF: no EXIF, XMP or author anywhere.
        for f in [Format::Tiff, Format::Pdf] {
            let b = encode(&img, f, 80).unwrap();
            for needle in [&b"Exif"[..], b"xmpmeta", b"/Author", b"/Creator", b"/Producer"] {
                assert!(!b.windows(needle.len()).any(|w| w == needle), "{f:?}");
            }
        }
    }

    #[test]
    fn quality_and_names() {
        let mut img = RgbaImage::new(200, 200);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 7 % 255) as u8, (y * 13 % 255) as u8, ((x ^ y) % 255) as u8, 255]);
        }
        let lo = encode(&img, Format::Jpg, 20).unwrap().len();
        let hi = encode(&img, Format::Jpg, 95).unwrap().len();
        assert!(lo < hi);
        let lo = encode(&img, Format::Webp, 20).unwrap().len();
        let hi = encode(&img, Format::Webp, 95).unwrap().len();
        assert!(lo < hi);
        let dir = std::env::temp_dir().join(format!("clipper-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = output_path(&dir, "shot", "20261107-101010", Format::Png);
        assert_eq!(a.file_name().unwrap(), "shot_edited_20261107-101010.png");
        std::fs::write(&a, b"x").unwrap();
        assert_eq!(output_path(&dir, "shot", "20261107-101010", Format::Png).file_name().unwrap(), "shot_edited_20261107-101010-2.png");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
