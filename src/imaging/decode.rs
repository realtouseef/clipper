//! Reading a picture for the image tools: upright (EXIF orientation applied), in sRGB
//! (another embedded profile converted), straight 8-bit RGBA. PNG, JPEG, WebP and TIFF go
//! through the `image` crate; HEIC and anything else it can't read go through ImageIO.

use super::{exif, icc, imageio};
use anyhow::{Result, anyhow};
use image::{DynamicImage, ImageDecoder, RgbaImage};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Png,
    Jpg,
    Webp,
    Tiff,
    Heic,
    Other,
}

impl Source {
    pub fn sniff(bytes: &[u8]) -> Source {
        if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && [b"heic", b"heix", b"hevc", b"heim", b"heis", b"mif1", b"msf1", b"avif"].iter().any(|b| &bytes[8..12] == *b) {
            return Source::Heic;
        }
        match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => Source::Png,
            Ok(image::ImageFormat::Jpeg) => Source::Jpg,
            Ok(image::ImageFormat::WebP) => Source::Webp,
            Ok(image::ImageFormat::Tiff) => Source::Tiff,
            _ => Source::Other,
        }
    }
}

pub struct Decoded {
    /// Upright, sRGB, straight alpha.
    pub rgba: RgbaImage,
    pub source: Source,
    /// The embedded profile, kept only when it is sRGB (it can be embedded again as-is).
    pub icc: Option<Vec<u8>>,
    /// The EXIF block scrubbed: orientation 1, no thumbnail or maker notes (written back only
    /// when metadata isn't stripped).
    pub exif: Option<Vec<u8>>,
    /// Converted from another color profile.
    pub converted: bool,
    /// The EXIF orientation that was applied (1 = none).
    pub orientation: u16,
}

impl Decoded {
    pub fn has_alpha(&self) -> bool {
        super::has_alpha(&self.rgba)
    }
}

pub fn load(path: &Path) -> Result<Decoded> {
    let bytes = std::fs::read(path).map_err(|e| anyhow!("Could not read {}: {e}", path.display()))?;
    load_bytes(&bytes)
}

pub fn load_bytes(bytes: &[u8]) -> Result<Decoded> {
    let source = Source::sniff(bytes);
    if source != Source::Heic && source != Source::Other {
        match with_image_crate(bytes, source) {
            Ok(d) => return Ok(d),
            // A TIFF flavour (or a damaged file) the crate can't read: ImageIO may.
            Err(e) if source == Source::Tiff => log_fallback(&e),
            Err(e) => return Err(e),
        }
    }
    let rgba = imageio::decode(bytes).map_err(|_| anyhow!("This file isn't a picture Clipper can read"))?;
    Ok(Decoded { rgba, source, icc: None, exif: None, converted: false, orientation: 1 })
}

fn log_fallback(e: &anyhow::Error) {
    if cfg!(debug_assertions) {
        eprintln!("image crate could not decode ({e}); trying ImageIO");
    }
}

fn with_image_crate(bytes: &[u8], source: Source) -> Result<Decoded> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    let profile = decoder.icc_profile().ok().flatten();
    let raw_exif = decoder.exif_metadata().ok().flatten();
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let mut rgba = img.into_rgba8();
    let mut converted = false;
    let mut keep_icc = None;
    if let Some(p) = profile {
        if icc::is_srgb(&p) {
            keep_icc = Some(p);
        } else {
            converted = icc::to_srgb(&mut rgba, &p);
        }
    }
    let exif = raw_exif.map(|e| exif::scrub(&e));
    let code = match orientation {
        image::metadata::Orientation::NoTransforms => 1,
        image::metadata::Orientation::FlipHorizontal => 2,
        image::metadata::Orientation::Rotate180 => 3,
        image::metadata::Orientation::FlipVertical => 4,
        image::metadata::Orientation::Rotate90FlipH => 5,
        image::metadata::Orientation::Rotate90 => 6,
        image::metadata::Orientation::Rotate270FlipH => 7,
        image::metadata::Orientation::Rotate270 => 8,
    };
    Ok(Decoded { rgba, source, icc: keep_icc, exif, converted, orientation: code })
}

/// The metadata worth keeping when the user turns stripping off, without decoding pixels:
/// an sRGB profile, and the EXIF block scrubbed (orientation 1, no thumbnail or maker notes).
pub fn metadata(path: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let Some(mut decoder) = image::ImageReader::open(path).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.into_decoder().ok()) else {
        return (None, None);
    };
    let icc = decoder.icc_profile().ok().flatten().filter(|p| icc::is_srgb(p));
    let exif = decoder.exif_metadata().ok().flatten().map(|e| exif::scrub(&e));
    (icc, exif)
}

/// The extensions the tools accept (GIF, BMP and AVIF are read through ImageIO; a GIF's first
/// frame).
pub const EXTENSIONS: [&str; 11] = ["png", "jpg", "jpeg", "webp", "tif", "tiff", "heic", "heif", "avif", "gif", "bmp"];

pub fn accepted(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jpeg_encoder::{ColorType, Encoder};

    /// A 30×20 JPEG whose left third is red, with an EXIF orientation tag.
    fn jpeg_with_orientation(o: u16) -> Vec<u8> {
        let (w, h) = (30u16, 20u16);
        let mut rgb = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                rgb.extend_from_slice(if x < 10 { &[255, 0, 0] } else { &[0, 0, 255] });
            }
        }
        let mut out = Vec::new();
        let mut enc = Encoder::new(&mut out, 95);
        enc.add_exif_metadata(&exif::with_orientation(o, false)).unwrap();
        enc.encode(&rgb, w, h, ColorType::Rgb).unwrap();
        out
    }

    #[test]
    fn exif_orientation_is_applied_then_reset() {
        // 1: as stored. 6: rotate 90° clockwise to view (the red third ends up on top).
        // 3: rotate 180° (red ends up on the right). 8: rotate 270° (red at the bottom).
        let red = |p: &image::Rgba<u8>| p[0] > 200 && p[2] < 60;
        let d = load_bytes(&jpeg_with_orientation(1)).unwrap();
        assert_eq!(d.rgba.dimensions(), (30, 20));
        assert!(red(d.rgba.get_pixel(2, 10)));
        let d = load_bytes(&jpeg_with_orientation(6)).unwrap();
        assert_eq!(d.rgba.dimensions(), (20, 30));
        assert_eq!(d.orientation, 6);
        assert!(red(d.rgba.get_pixel(10, 2)), "{:?}", d.rgba.get_pixel(10, 2));
        assert!(!red(d.rgba.get_pixel(10, 27)));
        let d = load_bytes(&jpeg_with_orientation(3)).unwrap();
        assert!(red(d.rgba.get_pixel(27, 10)));
        let d = load_bytes(&jpeg_with_orientation(8)).unwrap();
        assert_eq!(d.rgba.dimensions(), (20, 30));
        assert!(red(d.rgba.get_pixel(10, 27)));
        // The kept EXIF says "upright" now, so nothing turns it twice.
        assert_eq!(exif::orientation(d.exif.as_ref().unwrap()), Some(1));
    }

    #[test]
    fn sniffs_heic_and_rejects_junk() {
        let mut heic = vec![0, 0, 0, 24];
        heic.extend_from_slice(b"ftypheic");
        assert_eq!(Source::sniff(&heic), Source::Heic);
        assert!(load_bytes(b"definitely not an image").is_err());
        assert!(accepted(Path::new("a/B.HEIC")) && accepted(Path::new("x.tiff")));
        // Read through ImageIO for Convert (a GIF's first frame).
        assert!(accepted(Path::new("x.gif")) && accepted(Path::new("x.BMP")) && accepted(Path::new("x.avif")));
        assert!(!accepted(Path::new("x.svg")) && !accepted(Path::new("x.mp4")) && !accepted(Path::new("noext")));
    }
}
