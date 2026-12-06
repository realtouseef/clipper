//! One encoder per format, shared by the screenshot editor's Export and the Compressor.
//!
//! Everything starts from upright sRGB RGBA pixels (`decode`), so nothing of an original file
//! is copied through: no EXIF, XMP, text chunks or thumbnails, unless `Meta` hands them in
//! (only when the user turned metadata stripping off; an sRGB profile is the one exception
//! and is kept, since it only says what the colors mean).

use super::imageio;
use anyhow::{Result, anyhow};
use image::RgbaImage;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Format {
    #[default]
    Png,
    Jpg,
    Heic,
    Tiff,
    Pdf,
    Webp,
}

impl Format {
    pub const ALL: [Format; 6] = [Format::Png, Format::Jpg, Format::Heic, Format::Tiff, Format::Pdf, Format::Webp];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpg => "jpg",
            Format::Heic => "heic",
            Format::Tiff => "tiff",
            Format::Pdf => "pdf",
            Format::Webp => "webp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpg => "JPG",
            Format::Heic => "HEIC",
            Format::Tiff => "TIFF",
            Format::Pdf => "PDF",
            Format::Webp => "WebP",
        }
    }

    /// Why this format can't be written here, if it can't.
    pub fn unavailable(self) -> Option<&'static str> {
        (self == Format::Heic && !imageio::heic_writable()).then_some("HEIC saving needs system support that is not available on this computer.")
    }

    /// Whether the encoder keeps transparency.
    pub fn keeps_alpha(self) -> bool {
        match self {
            Format::Png | Format::Tiff | Format::Webp | Format::Pdf => true,
            Format::Jpg => false,
            Format::Heic => imageio::heic_keeps_alpha(),
        }
    }
}

/// PNG compression effort (the pixels are identical at every level).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum PngLevel {
    Fast,
    #[default]
    Balanced,
    Smallest,
}

impl PngLevel {
    pub const ALL: [PngLevel; 3] = [PngLevel::Fast, PngLevel::Balanced, PngLevel::Smallest];
    pub fn label(self) -> &'static str {
        match self {
            PngLevel::Fast => "Fast",
            PngLevel::Balanced => "Balanced",
            PngLevel::Smallest => "Smallest",
        }
    }
    fn preset(self) -> u8 {
        match self {
            PngLevel::Fast => 0,
            PngLevel::Balanced => 2,
            PngLevel::Smallest => 4,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum TiffCompression {
    None,
    #[default]
    Lzw,
    Deflate,
}

impl TiffCompression {
    pub const ALL: [TiffCompression; 3] = [TiffCompression::None, TiffCompression::Lzw, TiffCompression::Deflate];
    pub fn label(self) -> &'static str {
        match self {
            TiffCompression::None => "None",
            TiffCompression::Lzw => "LZW",
            TiffCompression::Deflate => "Deflate",
        }
    }
}

/// Encoder settings. Each format reads the fields it uses.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default)]
pub struct Options {
    /// 1..=100: JPG, lossy WebP, HEIC, and the JPEG pictures inside a PDF.
    pub quality: u8,
    pub png_level: PngLevel,
    /// PNG: up to 256 colors (lossy, much smaller for screenshots).
    pub reduce_colors: bool,
    pub webp_lossless: bool,
    pub tiff: TiffCompression,
    /// Pixels per inch: the TIFF resolution tag and a PDF page's size.
    pub dpi: u32,
    /// What transparency is flattened onto where it can't be kept (JPG; HEIC without alpha).
    pub matte: [u8; 3],
}

impl Default for Options {
    fn default() -> Self {
        Self { quality: 80, png_level: PngLevel::Balanced, reduce_colors: false, webp_lossless: false, tiff: TiffCompression::Lzw, dpi: 144, matte: [255, 255, 255] }
    }
}

/// Metadata to write back (empty when stripping, which is the default).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    /// An sRGB ICC profile (JPG, PNG and TIFF embed it).
    pub icc: Option<Vec<u8>>,
    /// An EXIF block (TIFF structure, orientation already 1): JPG and PNG.
    pub exif: Option<Vec<u8>>,
}

pub fn has_alpha(img: &RgbaImage) -> bool {
    img.as_raw().chunks_exact(4).any(|p| p[3] < 255)
}

/// Composites onto `matte` (straight alpha), dropping the alpha channel.
pub fn flatten(img: &RgbaImage, matte: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(img.as_raw().len() / 4 * 3);
    for p in img.as_raw().chunks_exact(4) {
        let a = p[3] as u32;
        for c in 0..3 {
            out.push(((p[c] as u32 * a + matte[c] as u32 * (255 - a) + 127) / 255) as u8);
        }
    }
    out
}

/// The same picture as RGBA, flattened onto `matte` (alpha 255 everywhere).
pub fn flatten_rgba(img: &RgbaImage, matte: [u8; 3]) -> RgbaImage {
    let rgb = flatten(img, matte);
    let mut out = Vec::with_capacity(img.as_raw().len());
    for p in rgb.chunks_exact(3) {
        out.extend_from_slice(&[p[0], p[1], p[2], 255]);
    }
    RgbaImage::from_raw(img.width(), img.height(), out).expect("same size")
}

/// Whether a transparent picture loses its transparency in `format` (the dialog shows a note).
pub fn flattens(format: Format, img_has_alpha: bool) -> bool {
    img_has_alpha && !format.keeps_alpha()
}

/// Encodes `img` as `format`.
pub fn encode(img: &RgbaImage, format: Format, o: &Options, meta: &Meta) -> Result<Vec<u8>> {
    if img.width() == 0 || img.height() == 0 {
        return Err(anyhow!("The picture is empty"));
    }
    match format {
        Format::Png => png(img, o.png_level, o.reduce_colors, meta),
        Format::Jpg => jpg(img, o.quality, o.matte, meta),
        Format::Webp => webp(img, o.quality, o.webp_lossless),
        Format::Tiff => tiff(img, o.tiff, o.dpi, meta),
        Format::Heic => {
            if imageio::heic_keeps_alpha() || !has_alpha(img) {
                imageio::encode_heic(img, o.quality)
            } else {
                imageio::encode_heic(&flatten_rgba(img, o.matte), o.quality)
            }
        }
        Format::Pdf => super::pdf::single(img, o),
    }
}

/// The encoded size of `img`: exact for pictures up to 3 MP, else from eight full-width bands
/// spread over the picture and scaled up (`false` = an estimate). Live estimates use this.
pub fn estimate(img: &RgbaImage, format: Format, o: &Options, meta: &Meta) -> Result<(u64, bool)> {
    const LIMIT: u64 = 3_000_000;
    let (w, h) = img.dimensions();
    if w as u64 * h as u64 <= LIMIT {
        return Ok((encode(img, format, o, meta)?.len() as u64, true));
    }
    let band = ((LIMIT / w as u64 / 8) as u32).clamp(16, (h / 8).max(16));
    let bands = 8u32.min(h / band.max(1)).max(1);
    let mut sample = RgbaImage::new(w, band * bands);
    for k in 0..bands {
        let y0 = (h - band) * k / (bands - 1).max(1);
        let rows = image::imageops::crop_imm(img, 0, y0, w, band).to_image();
        image::imageops::replace(&mut sample, &rows, 0, (k * band) as i64);
    }
    let n = encode(&sample, format, o, meta)?.len() as f64;
    Ok(((n * h as f64 / sample.height() as f64) as u64, false))
}

/// "1.4 MB", "820 KB".
pub fn human_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} bytes")
    }
}

// ---------- PNG ----------

/// Above this many pixels PNG is written by a streaming encoder (adaptive filters, zlib)
/// instead of oxipng, whose filter trials hold several full copies of the picture: an 8000 px
/// picture stays within memory. Still lossless.
const PNG_STREAM_PIXELS: u64 = 20_000_000;

pub fn png(img: &RgbaImage, level: PngLevel, reduce_colors: bool, meta: &Meta) -> Result<Vec<u8>> {
    use oxipng::{BitDepth, ColorType, RawImage, RGBA8};
    let (w, h) = img.dimensions();
    if w as u64 * h as u64 > PNG_STREAM_PIXELS && !reduce_colors {
        return png_stream(img, level, meta);
    }
    let mut raw = if reduce_colors && let Some((palette, indices)) = quantize(img) {
        let palette = palette.into_iter().map(|c| RGBA8::new(c[0], c[1], c[2], c[3])).collect();
        RawImage::new(w, h, ColorType::Indexed { palette }, BitDepth::Eight, indices)
    } else {
        RawImage::new(w, h, ColorType::RGBA, BitDepth::Eight, img.as_raw().clone())
    }
    .map_err(|e| anyhow!("PNG: {e}"))?;
    if let Some(icc) = &meta.icc {
        raw.add_icc_profile(icc);
    }
    if let Some(exif) = &meta.exif {
        raw.add_png_chunk(*b"eXIf", exif.clone());
    }
    let mut opts = oxipng::Options::from_preset(level.preset());
    // The color under fully transparent pixels can't be seen: let it compress (and drop
    // whatever was hidden there).
    opts.optimize_alpha = true;
    opts.strip = oxipng::StripChunks::None;
    raw.create_optimized_png(&opts).map_err(|e| anyhow!("PNG: {e}"))
}

fn png_stream(img: &RgbaImage, level: PngLevel, meta: &Meta) -> Result<Vec<u8>> {
    let (w, h) = img.dimensions();
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        let alpha = has_alpha(img);
        enc.set_color(if alpha { png::ColorType::Rgba } else { png::ColorType::Rgb });
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(match level {
            PngLevel::Fast => png::Compression::Fast,
            PngLevel::Balanced => png::Compression::Balanced,
            PngLevel::Smallest => png::Compression::High,
        });
        enc.set_filter(png::Filter::Adaptive);
        let mut writer = enc.write_header().map_err(|e| anyhow!("PNG: {e}"))?;
        if let Some(icc) = &meta.icc {
            let mut chunk = b"ICC Profile\0\0".to_vec();
            chunk.extend_from_slice(&miniz_oxide::deflate::compress_to_vec_zlib(icc, 6));
            writer.write_chunk(png::chunk::ChunkType(*b"iCCP"), &chunk).map_err(|e| anyhow!("PNG: {e}"))?;
        }
        if let Some(exif) = &meta.exif {
            writer.write_chunk(png::chunk::ChunkType(*b"eXIf"), exif).map_err(|e| anyhow!("PNG: {e}"))?;
        }
        let mut stream = writer.stream_writer().map_err(|e| anyhow!("PNG: {e}"))?;
        let row = w as usize * 4;
        let mut buf = Vec::with_capacity(w as usize * 4);
        for line in img.as_raw().chunks(row) {
            buf.clear();
            if alpha {
                // Fully transparent pixels: nothing hidden under them.
                for p in line.chunks_exact(4) {
                    buf.extend_from_slice(if p[3] == 0 { &[0, 0, 0, 0] } else { p });
                }
            } else {
                for p in line.chunks_exact(4) {
                    buf.extend_from_slice(&p[..3]);
                }
            }
            std::io::Write::write_all(&mut stream, &buf)?;
        }
        stream.finish().map_err(|e| anyhow!("PNG: {e}"))?;
    }
    Ok(out)
}

/// A PNG for the clipboard: lossless, written in one quick pass (no optimizer trials). A
/// pasted picture is re-encoded by whatever receives it, so a smaller file buys nothing and
/// the optimizer's seconds on a Retina screenshot were what made Copy feel slow.
pub fn png_quick(img: &RgbaImage) -> Result<Vec<u8>> {
    if img.width() == 0 || img.height() == 0 {
        return Err(anyhow!("The picture is empty"));
    }
    png_stream(img, PngLevel::Fast, &Meta::default())
}

/// Up to 256 colors (with alpha) with Floyd-Steinberg dithering. `None` when the picture
/// already has 256 colors or fewer (the lossless optimizer makes a palette by itself).
pub fn quantize(img: &RgbaImage) -> Option<(Vec<[u8; 4]>, Vec<u8>)> {
    use exoquant::{Color, Remapper, SimpleColorSpace, ditherer, optimizer::Optimizer};
    let pixels: Vec<Color> = img.as_raw().chunks_exact(4).map(|p| if p[3] == 0 { Color::new(0, 0, 0, 0) } else { Color::new(p[0], p[1], p[2], p[3]) }).collect();
    {
        let mut seen = std::collections::HashSet::new();
        if pixels.iter().all(|c| {
            seen.insert((c.r, c.g, c.b, c.a));
            seen.len() <= 256
        }) {
            return None;
        }
    }
    // The palette comes from a sample on big pictures (it's the slow part); every pixel is
    // remapped.
    let step = (pixels.len() / 1_000_000).max(1);
    let histogram: exoquant::Histogram = pixels.iter().step_by(step).cloned().collect();
    let space = SimpleColorSpace::default();
    let optimizer = exoquant::optimizer::KMeans;
    let palette = exoquant::Quantizer::create_palette(&histogram, &space, 256);
    let palette = optimizer.optimize_palette(&space, &palette, &histogram, 4);
    let ditherer = ditherer::FloydSteinberg::new();
    let remapper = Remapper::new(&palette, &space, &ditherer);
    // Rows in bands of 64, in parallel (dither error doesn't cross a band edge; invisible).
    use rayon::prelude::*;
    let w = img.width() as usize;
    let indices: Vec<u8> = pixels.par_chunks(w * 64).flat_map_iter(|band| remapper.remap(band, w)).collect();
    Some((palette.iter().map(|c| [c.r, c.g, c.b, c.a]).collect(), indices))
}

// ---------- JPG ----------

pub fn jpg(img: &RgbaImage, quality: u8, matte: [u8; 3], meta: &Meta) -> Result<Vec<u8>> {
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
    let (w, h) = img.dimensions();
    if w > 65535 || h > 65535 {
        return Err(anyhow!("JPG can't be wider or taller than 65535 pixels"));
    }
    let q = quality.clamp(1, 100);
    let rgb = flatten(img, matte);
    let mut out = Vec::new();
    let mut enc = Encoder::new(&mut out, q);
    enc.set_progressive(true);
    enc.set_optimized_huffman_tables(true);
    // Auto: full color resolution at high quality (crisp colored text), 4:2:0 below.
    enc.set_sampling_factor(if q >= 90 { SamplingFactor::R_4_4_4 } else { SamplingFactor::R_4_2_0 });
    if let Some(icc) = &meta.icc {
        enc.add_icc_profile(icc).map_err(|e| anyhow!("JPG: {e}"))?;
    }
    if let Some(exif) = &meta.exif
        && exif.len() <= 65_000
    {
        enc.add_exif_metadata(exif).map_err(|e| anyhow!("JPG: {e}"))?;
    }
    enc.encode(&rgb, w as u16, h as u16, ColorType::Rgb).map_err(|e| anyhow!("JPG: {e}"))?;
    Ok(out)
}

// ---------- WebP ----------

pub fn webp(img: &RgbaImage, quality: u8, lossless: bool) -> Result<Vec<u8>> {
    let (w, h) = img.dimensions();
    if w > 16383 || h > 16383 {
        return Err(anyhow!("WebP can't be wider or taller than 16383 pixels"));
    }
    unsafe {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let len = if lossless {
            libwebp_sys::WebPEncodeLosslessRGBA(img.as_raw().as_ptr(), w as i32, h as i32, (w * 4) as i32, &mut ptr)
        } else {
            libwebp_sys::WebPEncodeRGBA(img.as_raw().as_ptr(), w as i32, h as i32, (w * 4) as i32, quality.clamp(1, 100) as f32, &mut ptr)
        };
        if len == 0 || ptr.is_null() {
            return Err(anyhow!("WebP encoding failed"));
        }
        let out = std::slice::from_raw_parts(ptr, len).to_vec();
        libwebp_sys::WebPFree(ptr as *mut std::ffi::c_void);
        Ok(out)
    }
}

// ---------- TIFF ----------

pub fn tiff(img: &RgbaImage, compression: TiffCompression, dpi: u32, meta: &Meta) -> Result<Vec<u8>> {
    use tiff::encoder::{Compression, DeflateLevel, Predictor, Rational, TiffEncoder, colortype};
    use tiff::tags::{ResolutionUnit, Tag};
    let (w, h) = img.dimensions();
    let mut out = std::io::Cursor::new(Vec::new());
    let (c, predict) = match compression {
        TiffCompression::None => (Compression::Uncompressed, false),
        TiffCompression::Lzw => (Compression::Lzw, true),
        TiffCompression::Deflate => (Compression::Deflate(DeflateLevel::Balanced), true),
    };
    let mut enc = TiffEncoder::new(&mut out).map_err(|e| anyhow!("TIFF: {e}"))?.with_compression(c);
    if predict {
        enc = enc.with_predictor(Predictor::Horizontal);
    }
    let res = Rational { n: dpi.max(1), d: 1 };
    macro_rules! write_tiff {
        ($ct:ty, $data:expr) => {{
            let mut image = enc.new_image::<$ct>(w, h).map_err(|e| anyhow!("TIFF: {e}"))?;
            image.resolution(ResolutionUnit::Inch, res);
            if let Some(icc) = &meta.icc {
                image.encoder().write_tag(Tag::IccProfile, &icc[..]).map_err(|e| anyhow!("TIFF: {e}"))?;
            }
            image.write_data($data).map_err(|e| anyhow!("TIFF: {e}"))?;
        }};
    }
    if has_alpha(img) {
        write_tiff!(colortype::RGBA8, img.as_raw());
    } else {
        write_tiff!(colortype::RGB8, &flatten(img, [0, 0, 0]));
    }
    Ok(out.into_inner())
}

/// `<stem><suffix>.<ext>` in `dir`, made unique with `-2`, `-3`… if taken.
pub fn unique_path(dir: &std::path::Path, stem: &str, ext: &str) -> std::path::PathBuf {
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    path
}

#[cfg(test)]
mod tests {
    use super::super::decode;
    use super::*;

    /// A photo-like picture: smooth gradients, edges and noise, so lossy encoders have work.
    pub fn photo(w: u32, h: u32, alpha: bool) -> RgbaImage {
        let mut seed = 12345u32;
        RgbaImage::from_fn(w, h, |x, y| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = (seed >> 24) as i32 % 24 - 12;
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let ring = (((fx - 0.5).powi(2) + (fy - 0.5).powi(2)).sqrt() * 30.0).sin();
            let c = |v: f32| (v.clamp(0.0, 255.0) as i32 + n).clamp(0, 255) as u8;
            let a = if alpha { if fx < 0.25 { 0 } else if fx < 0.35 { 128 } else { 255 } } else { 255 };
            image::Rgba([c(fx * 255.0), c(fy * 200.0 + ring * 40.0), c(128.0 + ring * 100.0), a])
        })
    }

    fn opts() -> Options {
        Options::default()
    }

    #[test]
    fn every_format_round_trips() {
        let img = photo(160, 120, false);
        for f in Format::ALL {
            if f.unavailable().is_some() || f == Format::Pdf {
                continue;
            }
            let o = Options { quality: 92, ..opts() };
            let bytes = encode(&img, f, &o, &Meta::default()).unwrap();
            let back = decode::load_bytes(&bytes).unwrap().rgba;
            assert_eq!(back.dimensions(), img.dimensions(), "{f:?}");
            let lossless = matches!(f, Format::Png | Format::Tiff);
            let max_diff = img.as_raw().iter().zip(back.as_raw()).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap();
            if lossless {
                assert_eq!(max_diff, 0, "{f:?} must be exact");
            } else {
                let mean: f64 = img.as_raw().iter().zip(back.as_raw()).map(|(a, b)| (*a as i32 - *b as i32).abs() as f64).sum::<f64>() / img.as_raw().len() as f64;
                assert!(mean < 8.0, "{f:?}: mean error {mean}");
            }
        }
        // Lossless WebP is exact too.
        let bytes = encode(&img, Format::Webp, &Options { webp_lossless: true, ..opts() }, &Meta::default()).unwrap();
        assert_eq!(decode::load_bytes(&bytes).unwrap().rgba, img);
    }

    #[test]
    fn alpha_is_kept_or_flattened_by_format() {
        let img = photo(80, 60, true);
        assert!(has_alpha(&img));
        // PNG, TIFF, lossless WebP: exact, alpha included.
        for (f, o) in [(Format::Png, opts()), (Format::Tiff, opts()), (Format::Webp, Options { webp_lossless: true, ..opts() })] {
            let back = decode::load_bytes(&encode(&img, f, &o, &Meta::default()).unwrap()).unwrap().rgba;
            for (a, b) in img.pixels().zip(back.pixels()) {
                assert_eq!(a[3], b[3], "{f:?} alpha");
                if a[3] > 0 {
                    assert_eq!(a.0, b.0, "{f:?} visible pixels");
                }
            }
        }
        // Lossy WebP keeps alpha (losslessly).
        let back = decode::load_bytes(&encode(&img, Format::Webp, &opts(), &Meta::default()).unwrap()).unwrap().rgba;
        assert_eq!(back.get_pixel(2, 2)[3], 0);
        assert_eq!(back.get_pixel(79, 2)[3], 255);
        // JPG flattens onto the matte: transparent pixels come out as the matte color.
        for matte in [[255, 255, 255], [10, 200, 30]] {
            assert!(flattens(Format::Jpg, true));
            let back = decode::load_bytes(&jpg(&img, 95, matte, &Meta::default()).unwrap()).unwrap().rgba;
            let p = back.get_pixel(5, 30);
            for c in 0..3 {
                assert!((p[c] as i32 - matte[c] as i32).abs() < 6, "{p:?} vs {matte:?}");
            }
            assert_eq!(p[3], 255);
        }
        // Half-transparent pixels blend half and half.
        let half = RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 128]));
        assert_eq!(flatten(&half, [255, 255, 255]), vec![127, 127, 127]);
        assert!(!flattens(Format::Png, true) && !flattens(Format::Jpg, false));
    }

    #[test]
    fn quality_is_monotonic_for_lossy_formats() {
        let img = photo(400, 300, false);
        let mut formats = vec![Format::Jpg, Format::Webp, Format::Pdf];
        if Format::Heic.unavailable().is_none() {
            formats.push(Format::Heic);
        }
        for f in formats {
            let mut last = 0usize;
            for q in [5u8, 20, 40, 60, 75, 85, 95] {
                let n = encode(&img, f, &Options { quality: q, ..opts() }, &Meta::default()).unwrap().len();
                assert!(n >= last, "{f:?}: q{q} gave {n} bytes, smaller than {last} at a lower quality");
                last = n;
            }
        }
    }

    #[test]
    fn png_levels_and_reduce_colors() {
        let img = photo(300, 200, true);
        let mut sizes = Vec::new();
        for level in PngLevel::ALL {
            let bytes = png(&img, level, false, &Meta::default()).unwrap();
            let back = decode::load_bytes(&bytes).unwrap().rgba;
            for (a, b) in img.pixels().zip(back.pixels()) {
                assert_eq!(a[3], b[3]);
                if a[3] > 0 {
                    assert_eq!(a.0, b.0, "{level:?} must be lossless");
                }
            }
            sizes.push(bytes.len());
        }
        assert!(sizes[2] <= sizes[0], "Smallest {} vs Fast {}", sizes[2], sizes[0]);
        // Reduce colors: smaller, at most 256 colors, still close.
        let small = png(&img, PngLevel::Balanced, true, &Meta::default()).unwrap();
        assert!(small.len() < sizes[1], "{} vs {}", small.len(), sizes[1]);
        let back = decode::load_bytes(&small).unwrap().rgba;
        let colors: std::collections::HashSet<[u8; 4]> = back.pixels().map(|p| p.0).collect();
        assert!(colors.len() <= 256);
        // A picture with few colors isn't quantized (nothing to gain, nothing changes).
        let flat = RgbaImage::from_fn(64, 64, |x, _| image::Rgba([(x % 4 * 60) as u8, 0, 0, 255]));
        assert!(quantize(&flat).is_none());
        assert_eq!(decode::load_bytes(&png(&flat, PngLevel::Fast, true, &Meta::default()).unwrap()).unwrap().rgba, flat);
    }

    #[test]
    fn big_pngs_stream_losslessly() {
        // Just over the streaming threshold (thin, so the test stays quick).
        let w = 20_100u32;
        let img = RgbaImage::from_fn(w, 1000, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 251) as u8, if x % 7 == 0 { 0 } else { 255 }]));
        let bytes = png(&img, PngLevel::Fast, false, &Meta::default()).unwrap();
        let back = decode::load_bytes(&bytes).unwrap().rgba;
        for (a, b) in img.pixels().zip(back.pixels()) {
            assert_eq!(a[3], b[3]);
            if a[3] > 0 {
                assert_eq!(a.0, b.0);
            }
        }
    }

    #[test]
    fn metadata_only_when_asked() {
        let img = photo(40, 30, false);
        let exif = super::super::exif::with_orientation(1, true);
        let p3ish = b"profile bytes".to_vec();
        // Stripped (default): no EXIF/ICC anywhere.
        let jpg_bytes = jpg(&img, 80, [255; 3], &Meta::default()).unwrap();
        assert!(!jpg_bytes.windows(4).any(|w| w == b"Exif"));
        let png_bytes = png(&img, PngLevel::Fast, false, &Meta::default()).unwrap();
        assert!(!png_bytes.windows(4).any(|w| w == b"eXIf" || w == b"iCCP" || w == b"tEXt"));
        // Kept: EXIF in JPG and PNG.
        let meta = Meta { icc: None, exif: Some(exif.clone()) };
        assert!(jpg(&img, 80, [255; 3], &meta).unwrap().windows(4).any(|w| w == b"Exif"));
        assert!(png(&img, PngLevel::Fast, false, &meta).unwrap().windows(4).any(|w| w == b"eXIf"));
        let _ = p3ish;
    }

    #[test]
    fn tiff_options() {
        let img = photo(120, 90, false);
        let mut sizes = Vec::new();
        for c in TiffCompression::ALL {
            let bytes = tiff(&img, c, 300, &Meta::default()).unwrap();
            assert_eq!(decode::load_bytes(&bytes).unwrap().rgba, img, "{c:?}");
            sizes.push(bytes.len());
            // The resolution tag says 300 per inch.
            let mut dec = tiff::decoder::Decoder::new(std::io::Cursor::new(&bytes)).unwrap();
            let x = dec.get_tag_u32_vec(tiff::tags::Tag::XResolution).unwrap();
            assert_eq!(x[0] / x[1].max(1), 300);
        }
        assert!(sizes[0] > sizes[1] && sizes[0] > sizes[2], "{sizes:?}");
    }

    #[test]
    fn estimates_are_close() {
        let big = photo(2400, 1600, false);
        let (est, exact) = estimate(&big, Format::Jpg, &opts(), &Meta::default()).unwrap();
        assert!(!exact);
        let real = encode(&big, Format::Jpg, &opts(), &Meta::default()).unwrap().len() as f64;
        assert!((est as f64 / real - 1.0).abs() < 0.25, "estimate {est} vs {real}");
        let small = photo(200, 100, false);
        let (n, exact) = estimate(&small, Format::Png, &opts(), &Meta::default()).unwrap();
        assert!(exact && n == encode(&small, Format::Png, &opts(), &Meta::default()).unwrap().len() as u64);
        assert_eq!(human_size(1_400_000), "1.4 MB");
        assert_eq!(human_size(820_000), "820 KB");
    }

    #[test]
    fn unique_names() {
        let dir = std::env::temp_dir().join(format!("clipper-unique-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = unique_path(&dir, "shot_compressed", "png");
        assert_eq!(a.file_name().unwrap(), "shot_compressed.png");
        std::fs::write(&a, b"x").unwrap();
        assert_eq!(unique_path(&dir, "shot_compressed", "png").file_name().unwrap(), "shot_compressed-2.png");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
