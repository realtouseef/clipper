//! Convert: a picture to another format (PNG ⇄ JPG ⇄ WebP ⇄ HEIC ⇄ AVIF ⇄ GIF ⇄ TIFF ⇄ BMP,
//! or an icon or a one-page PDF).
//!
//! - Input: the file's pixels, upright and in sRGB; an edited screenshot as rendered
//!   (redactions baked in), so nothing hidden comes back.
//! - A file already in the target format is left alone (`Outcome::already`), unless it was
//!   edited: then its render is written.
//! - PNG, JPG, WebP, HEIC, TIFF and PDF use the shared encoders (`codec`); AVIF, GIF, BMP and
//!   ICO the system's (ImageIO), offered only where this Mac can write them.
//! - Transparency is kept where the format can hold it; elsewhere (JPG, BMP, and AVIF or HEIC
//!   when the system encoder drops it) it is flattened onto the chosen matte.
//! - Nothing is overwritten: `photo.png` becomes `photo.webp`, or `photo-2.webp` when taken.

use super::codec::{self, Format, Meta, Options, PngLevel};
use super::{decode, imageio, resize};
use anyhow::{Result, anyhow};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Target {
    Png,
    Jpg,
    #[default]
    Webp,
    Heic,
    Avif,
    Gif,
    Tiff,
    Bmp,
    Ico,
    Pdf,
}

/// The largest side an icon (ICO) can have.
pub const ICON_MAX: u32 = 256;
/// The square sizes the system's icon encoder writes.
const ICON_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, ICON_MAX];

impl Target {
    pub const ALL: [Target; 10] = [Target::Png, Target::Jpg, Target::Webp, Target::Heic, Target::Avif, Target::Gif, Target::Tiff, Target::Bmp, Target::Ico, Target::Pdf];

    pub fn label(self) -> &'static str {
        match self {
            Target::Png => "PNG",
            Target::Jpg => "JPG",
            Target::Webp => "WebP",
            Target::Heic => "HEIC",
            Target::Avif => "AVIF",
            Target::Gif => "GIF",
            Target::Tiff => "TIFF",
            Target::Bmp => "BMP",
            Target::Ico => "ICO",
            Target::Pdf => "PDF",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Target::Png => "png",
            Target::Jpg => "jpg",
            Target::Webp => "webp",
            Target::Heic => "heic",
            Target::Avif => "avif",
            Target::Gif => "gif",
            Target::Tiff => "tiff",
            Target::Bmp => "bmp",
            Target::Ico => "ico",
            Target::Pdf => "pdf",
        }
    }

    /// One line on what the format is good for.
    pub fn about(self) -> &'static str {
        match self {
            Target::Png => "Lossless, keeps transparency. Best for screenshots and graphics.",
            Target::Jpg => "Small photos that open everywhere. No transparency.",
            Target::Webp => "Small files for the web, keeps transparency.",
            Target::Heic => "Apple's photo format: about half the size of JPG.",
            Target::Avif => "The smallest files for photos, in newer browsers and apps.",
            Target::Gif => "Up to 256 colors. Fine for simple graphics, poor for photos.",
            Target::Tiff => "Lossless, for print and photo editing apps.",
            Target::Bmp => "Uncompressed, for old Windows apps. Large files.",
            Target::Ico => "A square Windows or website icon, up to 256 px.",
            Target::Pdf => "One page per picture, at full quality.",
        }
    }

    /// The system type for the formats ImageIO writes.
    fn uti(self) -> Option<&'static str> {
        match self {
            Target::Avif => Some("public.avif"),
            Target::Gif => Some("com.compuserve.gif"),
            Target::Bmp => Some("com.microsoft.bmp"),
            Target::Ico => Some("com.microsoft.ico"),
            _ => None,
        }
    }

    /// The shared encoder for the rest.
    fn format(self) -> Option<Format> {
        match self {
            Target::Png => Some(Format::Png),
            Target::Jpg => Some(Format::Jpg),
            Target::Webp => Some(Format::Webp),
            Target::Heic => Some(Format::Heic),
            Target::Tiff => Some(Format::Tiff),
            Target::Pdf => Some(Format::Pdf),
            _ => None,
        }
    }

    /// Why this format can't be written on this Mac, if it can't.
    pub fn unavailable(self) -> Option<&'static str> {
        if let Some(f) = self.format() {
            return f.unavailable();
        }
        let uti = self.uti()?;
        (!imageio::writable(uti)).then_some("Saving this format needs a newer version of macOS.")
    }

    /// Whether the written file keeps transparency.
    pub fn keeps_alpha(self) -> bool {
        match self {
            Target::Bmp => false,
            Target::Gif | Target::Ico => true,
            Target::Avif => imageio::keeps_alpha("public.avif"),
            _ => self.format().is_some_and(Format::keeps_alpha),
        }
    }

    /// Why the quality slider is off for this format.
    pub fn quality_note(self, s: &Settings) -> Option<&'static str> {
        match self {
            Target::Png | Target::Tiff | Target::Bmp | Target::Ico | Target::Pdf => Some("Lossless: every pixel is kept, so there's no quality to pick."),
            Target::Gif => Some("GIF has no quality setting: it keeps up to 256 colors."),
            Target::Webp if s.webp_lossless => Some("Lossless WebP keeps every pixel."),
            _ => None,
        }
    }

    /// Whether the quality slider applies.
    pub fn uses_quality(self, s: &Settings) -> bool {
        match self {
            Target::Jpg | Target::Heic | Target::Avif => true,
            Target::Webp => !s.webp_lossless,
            _ => false,
        }
    }

    /// The format a file already is, from its first bytes.
    pub fn of_bytes(bytes: &[u8]) -> Option<Target> {
        if bytes.starts_with(b"%PDF") {
            return Some(Target::Pdf);
        }
        if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
            return match &bytes[8..12] {
                b"avif" | b"avis" => Some(Target::Avif),
                b"heic" | b"heix" | b"hevc" | b"heim" | b"heis" | b"mif1" | b"msf1" => Some(Target::Heic),
                _ => None,
            };
        }
        match image::guess_format(bytes).ok()? {
            image::ImageFormat::Png => Some(Target::Png),
            image::ImageFormat::Jpeg => Some(Target::Jpg),
            image::ImageFormat::WebP => Some(Target::Webp),
            image::ImageFormat::Gif => Some(Target::Gif),
            image::ImageFormat::Tiff => Some(Target::Tiff),
            image::ImageFormat::Bmp => Some(Target::Bmp),
            image::ImageFormat::Ico => Some(Target::Ico),
            _ => None,
        }
    }
}

/// What transparent areas become where the format has no transparency.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Matte {
    #[default]
    White,
    Black,
}

impl Matte {
    pub const ALL: [Matte; 2] = [Matte::White, Matte::Black];
    pub fn label(self) -> &'static str {
        match self {
            Matte::White => "White",
            Matte::Black => "Black",
        }
    }
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Matte::White => [255, 255, 255],
            Matte::Black => [0, 0, 0],
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[serde(default)]
pub struct Settings {
    pub target: Target,
    /// 1..=100 (JPG, lossy WebP, HEIC, AVIF).
    pub quality: u8,
    pub webp_lossless: bool,
    pub matte: Matte,
    /// Leave out EXIF (camera, place, date). An sRGB profile is always kept.
    pub strip_metadata: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { target: Target::Webp, quality: 85, webp_lossless: false, matte: Matte::White, strip_metadata: true }
    }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub target: Target,
    /// The new file (empty when `already`).
    pub bytes: Vec<u8>,
    /// The file was already in the target format: nothing to write.
    pub already: bool,
    pub before: u64,
    pub after: u64,
    /// Output size in pixels ((0, 0) when `already`).
    pub size: (u32, u32),
    /// Made to fit the format: an icon is square, at most 256 px.
    pub resized: bool,
}

/// Encodes upright sRGB pixels as `s.target`.
pub fn encode(img: &RgbaImage, s: &Settings, meta: &Meta) -> Result<Vec<u8>> {
    if img.width() == 0 || img.height() == 0 {
        return Err(anyhow!("The picture is empty"));
    }
    if let Some(why) = s.target.unavailable() {
        return Err(anyhow!(why));
    }
    let matte = s.matte.rgb();
    if let Some(format) = s.target.format() {
        // A PDF page holds the picture losslessly; PNG at the balanced effort.
        let quality = if s.target == Target::Pdf { 100 } else { s.quality };
        let o = Options { quality, png_level: PngLevel::Balanced, webp_lossless: s.webp_lossless, matte, ..Options::default() };
        return codec::encode(img, format, &o, meta);
    }
    let uti = s.target.uti().expect("every target has an encoder");
    let flat;
    let img = if !s.target.keeps_alpha() && codec::has_alpha(img) {
        flat = codec::flatten_rgba(img, matte);
        &flat
    } else {
        img
    };
    imageio::encode(img, uti, s.quality)
}

/// An icon: the picture (scaled down to `ICON_MAX` if bigger) centered on a transparent
/// square of the next icon size up.
pub fn icon_canvas(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (fw, fh) = if w.max(h) <= ICON_MAX { (w, h) } else { resize::fit_long_side(w, h, ICON_MAX) };
    let side = ICON_SIZES.into_iter().find(|&s| s >= fw.max(fh)).unwrap_or(ICON_MAX);
    let mut canvas = RgbaImage::new(side, side);
    let fitted = if (fw, fh) == (w, h) { img.clone() } else { resize::rgba(img, fw, fh) };
    image::imageops::replace(&mut canvas, &fitted, ((side - fw) / 2) as i64, ((side - fh) / 2) as i64);
    canvas
}

/// Converts one file. `cancel` is polled between steps.
pub fn convert_file(path: &Path, s: &Settings, cancel: &dyn Fn() -> bool) -> Result<Outcome> {
    let bytes = std::fs::read(path).map_err(|e| anyhow!("Could not read {}: {e}", path.display()))?;
    let before = bytes.len() as u64;
    let edited = crate::editor::load_doc(path).is_some();
    if !edited && Target::of_bytes(&bytes) == Some(s.target) {
        return Ok(Outcome { target: s.target, bytes: Vec::new(), already: true, before, after: before, size: (0, 0), resized: false });
    }
    let (img, meta) = if edited {
        // The render: the original file still has what was redacted.
        (crate::editor::baked(path)?, Meta::default())
    } else {
        let decode::Decoded { rgba, icc, exif, .. } = decode::load_bytes(&bytes)?;
        (rgba, Meta { icc, exif: if s.strip_metadata { None } else { exif } })
    };
    if cancel() {
        return Err(anyhow!(super::CANCELLED));
    }
    let (img, resized) = if s.target == Target::Ico {
        let icon = icon_canvas(&img);
        let changed = icon.dimensions() != img.dimensions();
        (icon, changed)
    } else {
        (img, false)
    };
    let out = encode(&img, s, &meta)?;
    Ok(Outcome { target: s.target, after: out.len() as u64, bytes: out, already: false, before, size: img.dimensions(), resized })
}

/// Where the converted file goes: the same name with the new extension, in `dir`, never
/// over an existing file.
pub fn output_path(original: &Path, dir: &Path, target: Target) -> PathBuf {
    let stem = original.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    codec::unique_path(dir, stem, target.ext())
}

/// Writes the outcome next to the original (or into `dir`). Never overwrites anything.
pub fn save(original: &Path, out: &Outcome, dir: Option<&Path>) -> Result<PathBuf> {
    if out.already {
        return Err(anyhow!("It's already a {} file", out.target.label()));
    }
    let dir = dir.map(Path::to_path_buf).or_else(|| original.parent().map(Path::to_path_buf)).unwrap_or_default();
    let dest = output_path(original, &dir, out.target);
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

    /// A gradient with a transparent left quarter and a half-transparent strip.
    fn picture(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let a = if x < w / 4 { 0 } else if x < w / 2 { 128 } else { 255 };
            image::Rgba([(x * 255 / w) as u8, (y * 255 / h) as u8, 160, a])
        })
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clipper-convert-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn available() -> impl Iterator<Item = Target> {
        Target::ALL.into_iter().filter(|t| {
            let skip = t.unavailable().is_some();
            if skip {
                eprintln!("{t:?} isn't writable here: skipped");
            }
            !skip
        })
    }

    #[test]
    fn every_format_writes_a_file_of_that_format() {
        let dir = tmp("all");
        let src = dir.join("shot.png");
        picture(320, 200).save(&src).unwrap();
        for t in available() {
            let s = Settings { target: t, ..Settings::default() };
            let out = convert_file(&src, &s, &none).unwrap_or_else(|e| panic!("{t:?}: {e}"));
            if t == Target::Png {
                assert!(out.already && out.bytes.is_empty(), "PNG to PNG is left alone");
                continue;
            }
            assert!(!out.already);
            assert_eq!(Target::of_bytes(&out.bytes), Some(t), "{t:?}: wrong file type");
            assert_eq!(out.after, out.bytes.len() as u64);
            if t == Target::Pdf {
                continue;
            }
            if t == Target::Ico {
                // Square, the picture letterboxed on transparency (checked below).
                assert_eq!(out.size, (256, 256));
                continue;
            }
            let back = decode::load_bytes(&out.bytes).unwrap_or_else(|e| panic!("{t:?} doesn't read back: {e}")).rgba;
            assert_eq!(back.dimensions(), out.size, "{t:?}");
            // Opaque pixels keep their color (GIF has 256 colors, the rest are close).
            let tol = if t == Target::Gif { 40 } else { 24 };
            let (a, b) = (picture(320, 200).get_pixel(280, 100).0, back.get_pixel(280 * out.size.0 / 320, 100 * out.size.1 / 200).0);
            for c in 0..3 {
                assert!((a[c] as i32 - b[c] as i32).abs() <= tol, "{t:?}: {a:?} became {b:?}");
            }
            let clear = back.get_pixel(4, 100 * out.size.1 / 200).0;
            if t.keeps_alpha() {
                assert!(clear[3] < 64, "{t:?} lost the transparency: {clear:?}");
            } else {
                assert!(clear[3] == 255 && clear[0] > 230 && clear[1] > 230 && clear[2] > 230, "{t:?}: transparency should be white: {clear:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transparency_goes_onto_the_matte_where_it_cant_be_kept() {
        let img = picture(64, 32);
        for t in [Target::Jpg, Target::Bmp].into_iter().filter(|t| t.unavailable().is_none()) {
            let s = Settings { target: t, matte: Matte::Black, ..Settings::default() };
            let back = decode::load_bytes(&encode(&img, &s, &Meta::default()).unwrap()).unwrap().rgba;
            let p = back.get_pixel(2, 16).0;
            assert!(p[3] == 255 && p[0] < 24 && p[1] < 24 && p[2] < 24, "{t:?}: {p:?}");
        }
    }

    #[test]
    fn quality_sets_the_size_of_lossy_formats() {
        let img = RgbaImage::from_fn(256, 256, |x, y| image::Rgba([((x * 7) ^ (y * 13)) as u8, ((x * y) % 251) as u8, (x + y) as u8, 255]));
        for t in [Target::Jpg, Target::Webp, Target::Heic, Target::Avif].into_iter().filter(|t| t.unavailable().is_none()) {
            let size = |q| encode(&img, &Settings { target: t, quality: q, ..Settings::default() }, &Meta::default()).unwrap().len();
            assert!(size(30) < size(95), "{t:?}");
        }
        assert!(!Target::Webp.uses_quality(&Settings { webp_lossless: true, ..Settings::default() }));
        assert!(!Target::Png.uses_quality(&Settings::default()));
    }

    #[test]
    fn icons_are_scaled_to_fit() {
        if Target::Ico.unavailable().is_some() {
            return;
        }
        let dir = tmp("ico");
        let src = dir.join("big.png");
        picture(1000, 500).save(&src).unwrap();
        let out = convert_file(&src, &Settings { target: Target::Ico, ..Settings::default() }, &none).unwrap();
        assert!(out.resized);
        assert_eq!(out.size, (256, 256));
        // 256 × 128 in the middle; clear above and below; the picture's own transparency kept.
        let back = decode::load_bytes(&out.bytes).unwrap().rgba;
        assert_eq!(back.dimensions(), (256, 256));
        assert_eq!(back.get_pixel(200, 20)[3], 0, "letterbox");
        assert_eq!(back.get_pixel(200, 128)[3], 255, "picture");
        assert!(back.get_pixel(20, 128)[3] < 64, "the picture's transparent strip");
        // A small square picture goes to the next icon size up.
        assert_eq!(icon_canvas(&picture(40, 40)).dimensions(), (48, 48));
        assert_eq!(icon_canvas(&picture(16, 16)).dimensions(), (16, 16));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_already_in_the_format_is_left_alone() {
        let dir = tmp("already");
        let jpg = dir.join("photo.jpg");
        std::fs::write(&jpg, codec::jpg(&picture(64, 64), 90, [255; 3], &Meta::default()).unwrap()).unwrap();
        let s = Settings { target: Target::Jpg, ..Settings::default() };
        let out = convert_file(&jpg, &s, &none).unwrap();
        assert!(out.already);
        assert!(save(&jpg, &out, None).is_err(), "nothing to save");
        // The extension doesn't decide: a PNG named .jpg is converted.
        let fake = dir.join("really-png.jpg");
        picture(64, 64).save_with_format(&fake, image::ImageFormat::Png).unwrap();
        assert!(!convert_file(&fake, &s, &none).unwrap().already);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_never_overwrites() {
        let dir = tmp("save");
        let src = dir.join("photo.png");
        picture(64, 64).save(&src).unwrap();
        let original = std::fs::read(&src).unwrap();
        let s = Settings { target: Target::Jpg, ..Settings::default() };
        let out = convert_file(&src, &s, &none).unwrap();
        let a = save(&src, &out, None).unwrap();
        let b = save(&src, &out, None).unwrap();
        assert_eq!(a, dir.join("photo.jpg"));
        assert_eq!(b, dir.join("photo-2.jpg"));
        assert_eq!(std::fs::read(&src).unwrap(), original, "the original is untouched");
        // Into another folder.
        let other = dir.join("out");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(save(&src, &out, Some(&other)).unwrap(), other.join("photo.jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn photo_details_only_when_asked() {
        let dir = tmp("meta");
        // A JPEG with an EXIF block (orientation 1).
        let exif = super::super::exif::with_orientation(1, true);
        let src = dir.join("camera.jpg");
        std::fs::write(&src, codec::jpg(&picture(64, 64), 90, [255; 3], &Meta { icc: None, exif: Some(exif) }).unwrap()).unwrap();
        let has_exif = |bytes: &[u8]| bytes.windows(6).any(|w| w == b"Exif\0\0");
        let strip = convert_file(&src, &Settings { target: Target::Png, ..Settings::default() }, &none).unwrap();
        let keep = convert_file(&src, &Settings { target: Target::Png, strip_metadata: false, ..Settings::default() }, &none).unwrap();
        assert!(!strip.bytes.windows(4).any(|w| w == b"eXIf"));
        assert!(keep.bytes.windows(4).any(|w| w == b"eXIf"), "EXIF kept in the PNG");
        assert!(has_exif(&std::fs::read(&src).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_types_are_recognized() {
        let img = picture(16, 16);
        assert_eq!(Target::of_bytes(&codec::png(&img, PngLevel::Fast, false, &Meta::default()).unwrap()), Some(Target::Png));
        assert_eq!(Target::of_bytes(b"%PDF-1.7\n"), Some(Target::Pdf));
        assert_eq!(Target::of_bytes(b"\0\0\0\x1cftypavif\0\0\0\0"), Some(Target::Avif));
        assert_eq!(Target::of_bytes(b"\0\0\0\x18ftypheic\0\0\0\0"), Some(Target::Heic));
        assert_eq!(Target::of_bytes(b"GIF89a\x01\0\x01\0"), Some(Target::Gif));
        assert_eq!(Target::of_bytes(b"not a picture"), None);
    }
}
