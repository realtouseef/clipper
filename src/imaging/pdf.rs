//! PDF output with pdf-writer (MIT/Apache-2.0): one picture per page, for the Export dialog's
//! PDF and "Merge into one PDF".
//!
//! - Page size: the picture at a DPI ("Fit to image"), or A4/Letter with a margin, the picture
//!   fit inside or filling the area (clipped), portrait/landscape per picture or fixed.
//! - Pictures: a JPEG file is embedded as-is (its metadata segments removed) when the quality
//!   is 100 or it isn't downsampled; anything with transparency is embedded losslessly (Flate
//!   with a soft mask); other pictures are JPEG at the quality, or lossless at 100. Pictures
//!   much sharper than the page needs (over 300 DPI on A4/Letter) are downsampled below 100.
//! - Metadata: a title only (no author, creator or producer). Optional page numbers in
//!   Helvetica (a standard font, nothing embedded).
//!
//! Geometry is in PDF points (1/72 inch), origin at the bottom left.

use super::codec;
use anyhow::{Result, anyhow};
use image::RgbaImage;
use pdf_writer::{Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MM: f32 = 72.0 / 25.4;
pub const A4: (f32, f32) = (210.0 * MM, 297.0 * MM);
pub const LETTER: (f32, f32) = (612.0, 792.0);
/// Above this on A4/Letter (and below quality 100) pictures are downsampled.
pub const MAX_DPI: f32 = 300.0;
/// The size above which the merge card warns.
pub const WARN_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PageSize {
    #[default]
    FitImage,
    A4,
    Letter,
}

impl PageSize {
    pub const ALL: [PageSize; 3] = [PageSize::FitImage, PageSize::A4, PageSize::Letter];
    pub fn label(self) -> &'static str {
        match self {
            PageSize::FitImage => "Fit to image",
            PageSize::A4 => "A4",
            PageSize::Letter => "Letter",
        }
    }
    /// Portrait size in points.
    fn portrait(self) -> Option<(f32, f32)> {
        match self {
            PageSize::FitImage => None,
            PageSize::A4 => Some(A4),
            PageSize::Letter => Some(LETTER),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Orientation {
    /// Landscape for wide pictures, portrait otherwise.
    #[default]
    Auto,
    Portrait,
    Landscape,
}

impl Orientation {
    pub const ALL: [Orientation; 3] = [Orientation::Auto, Orientation::Portrait, Orientation::Landscape];
    pub fn label(self) -> &'static str {
        match self {
            Orientation::Auto => "Auto",
            Orientation::Portrait => "Portrait",
            Orientation::Landscape => "Landscape",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Fit {
    /// The whole picture, letterboxed inside the margins.
    #[default]
    Inside,
    /// Covers the area inside the margins (cropped by it).
    Fill,
}

impl Fit {
    pub const ALL: [Fit; 2] = [Fit::Inside, Fit::Fill];
    pub fn label(self) -> &'static str {
        match self {
            Fit::Inside => "Fit inside",
            Fit::Fill => "Fill",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Setup {
    pub size: PageSize,
    pub orientation: Orientation,
    /// 0..=24 mm (A4 and Letter).
    pub margin_mm: f32,
    pub fit: Fit,
    /// Pixels per inch for "Fit to image".
    pub dpi: u32,
    /// 1..=100.
    pub quality: u8,
    pub page_numbers: bool,
    /// Empty: "Clippy export <date>".
    pub title: String,
}

impl Default for Setup {
    fn default() -> Self {
        Self { size: PageSize::FitImage, orientation: Orientation::Auto, margin_mm: 12.0, fit: Fit::Inside, dpi: 144, quality: 85, page_numbers: false, title: String::new() }
    }
}

pub fn default_title() -> String {
    let stamp = crate::recorder::stamp();
    format!("Clippy export {}-{}-{}", &stamp.get(0..4).unwrap_or(""), &stamp.get(4..6).unwrap_or(""), &stamp.get(6..8).unwrap_or(""))
}

/// Pixels to points at `dpi`.
pub fn px_to_pt(px: f32, dpi: u32) -> f32 {
    px * 72.0 / dpi.max(1) as f32
}

/// Where a picture goes on its page.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placement {
    /// Page size in points.
    pub page: (f32, f32),
    /// The picture's rectangle (may reach past `clip` when filling).
    pub image: (f32, f32, f32, f32),
    /// The area inside the margins.
    pub clip: (f32, f32, f32, f32),
}

impl Placement {
    /// The picture's resolution on the page, in pixels per inch (horizontal).
    pub fn dpi(&self, px_w: u32) -> f32 {
        px_w as f32 * 72.0 / self.image.2.max(1e-3)
    }
}

/// Page geometry for a `w`×`h` px picture.
pub fn place(setup: &Setup, w: u32, h: u32) -> Placement {
    let (wf, hf) = (w.max(1) as f32, h.max(1) as f32);
    let Some((pw, ph)) = setup.size.portrait() else {
        let (a, b) = (px_to_pt(wf, setup.dpi), px_to_pt(hf, setup.dpi));
        return Placement { page: (a, b), image: (0.0, 0.0, a, b), clip: (0.0, 0.0, a, b) };
    };
    let landscape = match setup.orientation {
        Orientation::Auto => wf > hf,
        Orientation::Portrait => false,
        Orientation::Landscape => true,
    };
    let (pw, ph) = if landscape { (ph, pw) } else { (pw, ph) };
    let m = setup.margin_mm.clamp(0.0, 24.0) * MM;
    let (aw, ah) = ((pw - 2.0 * m).max(1.0), (ph - 2.0 * m).max(1.0));
    let k = match setup.fit {
        Fit::Inside => (aw / wf).min(ah / hf),
        Fit::Fill => (aw / wf).max(ah / hf),
    };
    let (iw, ih) = (wf * k, hf * k);
    Placement { page: (pw, ph), image: (m + (aw - iw) / 2.0, m + (ah - ih) / 2.0, iw, ih), clip: (m, m, aw, ah) }
}

/// A picture to put on a page.
pub enum Source {
    /// A JPEG file used as-is: its bytes, size and whether it is grayscale.
    Jpeg { data: Vec<u8>, w: u32, h: u32, gray: bool },
    /// Pixels; `from_jpeg` says the original was a photo (JPEG even at quality 100).
    Pixels { img: RgbaImage, from_jpeg: bool },
}

impl Source {
    pub fn size(&self) -> (u32, u32) {
        match self {
            Source::Jpeg { w, h, .. } => (*w, *h),
            Source::Pixels { img, .. } => img.dimensions(),
        }
    }

    /// A picture file for merging. Edited screenshots use their render (redactions baked in);
    /// a plain, upright, RGB or gray JPEG is kept as-is; anything else is decoded.
    pub fn from_file(path: &Path) -> Result<Source> {
        let bytes = std::fs::read(path).map_err(|e| anyhow!("Could not read {}: {e}", path.display()))?;
        let edited = crate::editor::load_doc(path).is_some();
        if !edited && let Some(info) = jpeg_info(&bytes) {
            let upright = super::decode::load_bytes(&bytes).map(|d| d.orientation == 1).unwrap_or(false);
            if upright && info.precision == 8 && (info.components == 1 || info.components == 3) {
                return Ok(Source::Jpeg { data: strip_jpeg_metadata(&bytes), w: info.w, h: info.h, gray: info.components == 1 });
            }
        }
        let img = if edited { crate::editor::baked(path)? } else { super::decode::load_bytes(&bytes)?.rgba };
        Ok(Source::Pixels { img, from_jpeg: jpeg_info(&bytes).is_some() })
    }
}

pub struct JpegInfo {
    pub w: u32,
    pub h: u32,
    pub components: u8,
    pub precision: u8,
}

/// Size and components from a JPEG's frame header (baseline, extended or progressive).
pub fn jpeg_info(b: &[u8]) -> Option<JpegInfo> {
    if b.get(0..2)? != [0xff, 0xd8] {
        return None;
    }
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xff {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xff {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(marker, 0xc0 | 0xc1 | 0xc2) {
            let s = b.get(i + 4..i + 10)?;
            return Some(JpegInfo { precision: s[0], h: u16::from_be_bytes([s[1], s[2]]) as u32, w: u16::from_be_bytes([s[3], s[4]]) as u32, components: s[5] });
        }
        if matches!(marker, 0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xda) {
            return None; // lossless/arithmetic (not for PDF), or scan data before a frame
        }
        i += 2 + len;
    }
    None
}

/// The JPEG without EXIF/XMP/ICC/comments (APP1–APP13, APP15, COM); JFIF and Adobe
/// segments stay (they say how to read the colors). The compressed data is untouched.
pub fn strip_jpeg_metadata(b: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    let mut i = 2;
    while i + 4 <= b.len() && b[i] == 0xff {
        let marker = b[i + 1];
        if marker == 0xda {
            out.extend_from_slice(&b[i..]);
            return out;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        let end = (i + 2 + len).min(b.len());
        let drop = matches!(marker, 0xe1..=0xed | 0xef | 0xfe);
        if !drop {
            out.extend_from_slice(&b[i..end]);
        }
        i = end;
    }
    b.to_vec()
}

fn zlib(data: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(data, 6)
}

/// How a picture ends up in the file.
enum Embedded {
    Dct { data: Vec<u8>, w: u32, h: u32, gray: bool },
    Flate { rgb: Vec<u8>, alpha: Option<Vec<u8>>, w: u32, h: u32 },
}

fn embed(src: Source, place: &Placement, setup: &Setup) -> Result<Embedded> {
    let q = setup.quality.clamp(1, 100);
    let (w, h) = src.size();
    // Downsample on A4/Letter when sharper than the page needs (not at quality 100).
    let target = (q < 100 && setup.size != PageSize::FitImage && place.dpi(w) > MAX_DPI * 1.05).then(|| {
        let k = MAX_DPI / place.dpi(w);
        (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
    });
    let (img, from_jpeg) = match (src, target) {
        (Source::Jpeg { data, w, h, gray }, None) => return Ok(Embedded::Dct { data, w, h, gray }),
        (Source::Jpeg { data, .. }, Some(_)) => (super::decode::load_bytes(&data)?.rgba, true),
        (Source::Pixels { img, from_jpeg }, _) => (img, from_jpeg),
    };
    let img = match target {
        Some((tw, th)) => super::resize::rgba(&img, tw, th),
        None => img,
    };
    let (w, h) = img.dimensions();
    if codec::has_alpha(&img) {
        let rgb: Vec<u8> = img.as_raw().chunks_exact(4).flat_map(|p| if p[3] == 0 { [0, 0, 0] } else { [p[0], p[1], p[2]] }).collect();
        let alpha: Vec<u8> = img.as_raw().chunks_exact(4).map(|p| p[3]).collect();
        return Ok(Embedded::Flate { rgb: zlib(&rgb), alpha: Some(zlib(&alpha)), w, h });
    }
    if q < 100 || from_jpeg {
        let data = codec::jpg(&img, q, [255, 255, 255], &codec::Meta::default())?;
        return Ok(Embedded::Dct { data, w, h, gray: false });
    }
    Ok(Embedded::Flate { rgb: zlib(&codec::flatten(&img, [255, 255, 255])), alpha: None, w, h })
}

/// Builds the PDF: one page per picture, in order. `progress` gets the number of pages done
/// and returns false to cancel.
pub fn write(sources: Vec<Source>, setup: &Setup, progress: &dyn Fn(usize) -> bool) -> Result<Vec<u8>> {
    if sources.is_empty() {
        return Err(anyhow!("No pictures to put in the PDF"));
    }
    let n = sources.len();
    let mut pdf = Pdf::new();
    let catalog = Ref::new(1);
    let tree = Ref::new(2);
    let info = Ref::new(3);
    let font = Ref::new(4);
    // Per page: page, content, image, soft mask.
    let ids = |k: usize| (Ref::new(5 + k as i32 * 4), Ref::new(6 + k as i32 * 4), Ref::new(7 + k as i32 * 4), Ref::new(8 + k as i32 * 4));
    pdf.catalog(catalog).pages(tree);
    pdf.pages(tree).kids((0..n).map(|k| ids(k).0)).count(n as i32);
    let title = if setup.title.trim().is_empty() { default_title() } else { setup.title.trim().to_string() };
    pdf.document_info(info).title(TextStr(&title));
    if setup.page_numbers {
        pdf.type1_font(font).base_font(Name(b"Helvetica"));
    }
    let image_name = Name(b"Im0");
    for (k, src) in sources.into_iter().enumerate() {
        let (page_id, content_id, image_id, mask_id) = ids(k);
        let (w, h) = src.size();
        let at = place(setup, w, h);
        let embedded = embed(src, &at, setup)?;
        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, at.page.0, at.page.1));
        page.parent(tree);
        page.contents(content_id);
        let mut res = page.resources();
        res.x_objects().pair(image_name, image_id);
        if setup.page_numbers {
            res.fonts().pair(Name(b"F1"), font);
        }
        res.finish();
        page.finish();
        match embedded {
            Embedded::Dct { data, w, h, gray } => {
                let mut x = pdf.image_xobject(image_id, &data);
                x.filter(Filter::DctDecode);
                x.width(w as i32).height(h as i32).bits_per_component(8);
                if gray {
                    x.color_space().device_gray();
                } else {
                    x.color_space().device_rgb();
                }
            }
            Embedded::Flate { rgb, alpha, w, h } => {
                let mut x = pdf.image_xobject(image_id, &rgb);
                x.filter(Filter::FlateDecode);
                x.width(w as i32).height(h as i32).bits_per_component(8);
                x.color_space().device_rgb();
                if alpha.is_some() {
                    x.s_mask(mask_id);
                }
                x.finish();
                if let Some(a) = alpha {
                    let mut m = pdf.image_xobject(mask_id, &a);
                    m.filter(Filter::FlateDecode);
                    m.width(w as i32).height(h as i32).bits_per_component(8);
                    m.color_space().device_gray();
                }
            }
        }
        let mut c = Content::new();
        c.save_state();
        let (cx, cy, cw, ch) = at.clip;
        if setup.fit == Fit::Fill && setup.size != PageSize::FitImage {
            c.rect(cx, cy, cw, ch).clip_nonzero().end_path();
        }
        let (ix, iy, iw, ih) = at.image;
        c.transform([iw, 0.0, 0.0, ih, ix, iy]);
        c.x_object(image_name);
        c.restore_state();
        if setup.page_numbers {
            let label = format!("{}", k + 1);
            let size = 9.0;
            // Helvetica digits are 0.556 em wide.
            let tw = label.len() as f32 * 0.556 * size;
            let y = (setup.margin_mm.clamp(0.0, 24.0) * MM / 2.0 - size / 3.0).max(8.0);
            c.set_fill_gray(0.45);
            c.begin_text().set_font(Name(b"F1"), size).next_line(at.page.0 / 2.0 - tw / 2.0, y).show(Str(label.as_bytes())).end_text();
        }
        pdf.stream(content_id, &c.finish());
        if !progress(k + 1) {
            return Err(anyhow!(super::CANCELLED));
        }
    }
    Ok(pdf.finish())
}

/// One picture as a one-page PDF (the Export dialog): the page fits the picture at `o.dpi`.
pub fn single(img: &RgbaImage, o: &codec::Options) -> Result<Vec<u8>> {
    let setup = Setup { size: PageSize::FitImage, dpi: o.dpi.max(1), quality: o.quality, ..Setup::default() };
    write(vec![Source::Pixels { img: img.clone(), from_jpeg: false }], &setup, &|_| true)
}

/// Merges picture files into `dest` (pages in the given order). Returns the page count.
pub fn merge_files(paths: &[PathBuf], setup: &Setup, dest: &Path, progress: &dyn Fn(usize) -> bool) -> Result<usize> {
    let mut sources = Vec::with_capacity(paths.len());
    for p in paths {
        sources.push(Source::from_file(p)?);
    }
    let n = sources.len();
    let bytes = write(sources, setup, progress)?;
    std::fs::write(dest, bytes).map_err(|e| anyhow!("Could not write {}: {e}", dest.display()))?;
    Ok(n)
}

/// Test helper: a minimal reader for the PDFs written here (pages, media boxes, images).
#[cfg(test)]
pub mod read {
    use std::collections::HashMap;

    pub struct Obj {
        pub dict: String,
        pub stream: Option<Vec<u8>>,
    }

    pub fn objects(pdf: &[u8]) -> HashMap<i32, Obj> {
        let mut out = HashMap::new();
        let text = pdf;
        let mut i = 0;
        while let Some(at) = find(text, b" 0 obj", i) {
            // The object number runs back from `at`.
            let mut s = at;
            while s > 0 && text[s - 1].is_ascii_digit() {
                s -= 1;
            }
            let id: i32 = std::str::from_utf8(&text[s..at]).unwrap().parse().unwrap();
            let body_start = at + 6;
            let end = find(text, b"endobj", body_start).unwrap();
            let body = &text[body_start..end];
            let (dict, stream) = match find(body, b"stream", 0) {
                Some(k) if !body[..k].ends_with(b"end") => {
                    let dict = String::from_utf8_lossy(&body[..k]).to_string();
                    let len: usize = field(&dict, "/Length").unwrap().parse().unwrap();
                    let mut d = k + 6;
                    if body[d] == b'\r' {
                        d += 1;
                    }
                    if body[d] == b'\n' {
                        d += 1;
                    }
                    (dict, Some(body[d..d + len].to_vec()))
                }
                _ => (String::from_utf8_lossy(body).to_string(), None),
            };
            out.insert(id, Obj { dict, stream });
            i = end;
        }
        out
    }

    fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
        h.get(from..)?.windows(n.len()).position(|w| w == n).map(|p| p + from)
    }

    /// The token after `key` in a dictionary.
    pub fn field<'a>(dict: &'a str, key: &str) -> Option<&'a str> {
        let at = dict.find(&format!("{key} ")).or_else(|| dict.find(key))?;
        dict[at + key.len()..].split_whitespace().next().map(|t| t.trim_end_matches(">>").trim_end_matches('/'))
    }

    pub fn media_boxes(pdf: &[u8]) -> Vec<(f32, f32)> {
        let objs = objects(pdf);
        let mut pages: Vec<(i32, (f32, f32))> = objs
            .iter()
            .filter(|(_, o)| o.dict.contains("/Type /Page") && !o.dict.contains("/Type /Pages"))
            .map(|(id, o)| {
                let at = o.dict.find("/MediaBox [").unwrap() + 11;
                let nums: Vec<f32> = o.dict[at..].split(']').next().unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect();
                (*id, (nums[2] - nums[0], nums[3] - nums[1]))
            })
            .collect();
        pages.sort_by_key(|p| p.0);
        pages.into_iter().map(|p| p.1).collect()
    }

    /// Every image XObject (not soft masks), in object order: decoded RGBA.
    pub fn images(pdf: &[u8]) -> Vec<image::RgbaImage> {
        let objs = objects(pdf);
        let mut ids: Vec<&i32> = objs.keys().collect();
        ids.sort();
        let mut out = Vec::new();
        for id in ids {
            let o = &objs[id];
            if !o.dict.contains("/Subtype /Image") || o.dict.contains("/DeviceGray") && objs.values().any(|p| p.dict.contains(&format!("/SMask {id} 0 R"))) {
                continue;
            }
            let w: u32 = field(&o.dict, "/Width").unwrap().parse().unwrap();
            let h: u32 = field(&o.dict, "/Height").unwrap().parse().unwrap();
            let data = o.stream.as_ref().unwrap();
            let mut img = if o.dict.contains("/DCTDecode") {
                image::load_from_memory(data).unwrap().to_rgba8()
            } else {
                let raw = miniz_oxide::inflate::decompress_to_vec_zlib(data).unwrap();
                let gray = o.dict.contains("/DeviceGray");
                image::RgbaImage::from_fn(w, h, |x, y| {
                    let i = (y * w + x) as usize;
                    if gray { image::Rgba([raw[i], raw[i], raw[i], 255]) } else { image::Rgba([raw[i * 3], raw[i * 3 + 1], raw[i * 3 + 2], 255]) }
                })
            };
            if let Some(m) = field(&o.dict, "/SMask") {
                let mid: i32 = m.parse().unwrap();
                let a = miniz_oxide::inflate::decompress_to_vec_zlib(objs[&mid].stream.as_ref().unwrap()).unwrap();
                for (i, p) in img.pixels_mut().enumerate() {
                    p[3] = a[i];
                }
            }
            out.push(img);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn px_to_points_at_dpi() {
        assert!(close(px_to_pt(144.0, 144), 72.0));
        assert!(close(px_to_pt(300.0, 300), 72.0));
        assert!(close(px_to_pt(1000.0, 72), 1000.0));
        let p = place(&Setup { dpi: 144, ..Setup::default() }, 2880, 1800);
        assert!(close(p.page.0, 1440.0) && close(p.page.1, 900.0));
        assert_eq!(p.image, (0.0, 0.0, p.page.0, p.page.1));
    }

    #[test]
    fn fit_and_fill_on_paper() {
        let base = Setup { size: PageSize::A4, margin_mm: 10.0, ..Setup::default() };
        // A wide picture on auto orientation: landscape A4.
        let p = place(&base, 2000, 1000);
        assert!(close(p.page.0, A4.1) && close(p.page.1, A4.0));
        let m = 10.0 * MM;
        let (aw, ah) = (A4.1 - 2.0 * m, A4.0 - 2.0 * m);
        // Fit inside: full width, centered vertically, aspect kept.
        assert!(close(p.image.2, aw) && close(p.image.3, aw / 2.0));
        assert!(close(p.image.0, m) && close(p.image.1, m + (ah - aw / 2.0) / 2.0));
        // Fill: full height, wider than the area, centered (clipped by the margins).
        let f = place(&Setup { fit: Fit::Fill, ..base.clone() }, 2000, 1000);
        assert!(close(f.image.3, ah) && close(f.image.2, ah * 2.0));
        assert!(close(f.image.0 + f.image.2 / 2.0, A4.1 / 2.0));
        assert_eq!(f.clip, (m, m, aw, ah));
        // Fixed portrait keeps portrait for a wide picture.
        let pp = place(&Setup { orientation: Orientation::Portrait, ..base.clone() }, 2000, 1000);
        assert!(close(pp.page.0, A4.0));
        // Letter, no margin, tall picture: portrait, full height.
        let l = place(&Setup { size: PageSize::Letter, margin_mm: 0.0, ..Setup::default() }, 500, 1000);
        assert!(close(l.page.0, 612.0) && close(l.page.1, 792.0));
        assert!(close(l.image.3, 792.0) && close(l.image.2, 396.0));
        // Margins are clamped to 24 mm.
        let big = place(&Setup { size: PageSize::A4, margin_mm: 90.0, ..Setup::default() }, 100, 100);
        assert!(close(big.clip.0, 24.0 * MM));
    }

    fn picture(w: u32, h: u32, alpha: bool) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x * 255 / w) as u8, (y * 255 / h) as u8, 90, if alpha && x < w / 3 { 0 } else { 255 }]))
    }

    #[test]
    fn merge_has_pages_in_order_with_sizes() {
        let setup = Setup { size: PageSize::A4, margin_mm: 12.0, quality: 100, ..Setup::default() };
        let srcs = vec![
            Source::Pixels { img: picture(300, 200, false), from_jpeg: false },
            Source::Pixels { img: picture(100, 400, true), from_jpeg: false },
            Source::Pixels { img: picture(50, 50, false), from_jpeg: false },
        ];
        let bytes = write(srcs, &setup, &|_| true).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let boxes = read::media_boxes(&bytes);
        assert_eq!(boxes.len(), 3);
        assert!(close(boxes[0].0, A4.1), "wide first page is landscape: {boxes:?}");
        assert!(close(boxes[1].0, A4.0) && close(boxes[2].0, A4.0));
        // Pictures come back exactly (quality 100: lossless), in order, alpha included.
        let imgs = read::images(&bytes);
        assert_eq!(imgs.len(), 3);
        assert_eq!(imgs[0], picture(300, 200, false));
        let a = picture(100, 400, true);
        for (p, q) in a.pixels().zip(imgs[1].pixels()) {
            assert_eq!(p[3], q[3]);
            if p[3] > 0 {
                assert_eq!(p.0, q.0);
            }
        }
        assert_eq!(imgs[2].dimensions(), (50, 50));
        let objs = read::objects(&bytes);
        assert!(objs.values().any(|o| o.dict.contains("/Count 3")));
        // Title only: no author/creator/producer.
        let info = objs.values().find(|o| o.dict.contains("/Title")).unwrap();
        assert!(info.dict.contains("Clippy export"));
        for k in ["/Author", "/Creator", "/Producer"] {
            assert!(!String::from_utf8_lossy(&bytes).contains(k), "{k}");
        }
    }

    #[test]
    fn jpegs_pass_through_and_metadata_goes() {
        // A JPEG with an EXIF block: embedded byte-for-byte except the EXIF segment.
        let img = picture(64, 48, false);
        let exif = super::super::exif::with_orientation(1, true);
        let jpg = codec::jpg(&img, 80, [255; 3], &codec::Meta { icc: None, exif: Some(exif) }).unwrap();
        assert!(jpg.windows(4).any(|w| w == b"Exif"));
        let stripped = strip_jpeg_metadata(&jpg);
        assert!(!stripped.windows(4).any(|w| w == b"Exif"));
        assert_eq!(image::load_from_memory(&stripped).unwrap().to_rgba8(), image::load_from_memory(&jpg).unwrap().to_rgba8());
        let info = jpeg_info(&jpg).unwrap();
        assert_eq!((info.w, info.h, info.components), (64, 48, 3));
        let bytes = write(vec![Source::Jpeg { data: stripped.clone(), w: 64, h: 48, gray: false }], &Setup::default(), &|_| true).unwrap();
        let objs = read::objects(&bytes);
        let x = objs.values().find(|o| o.dict.contains("/Subtype /Image")).unwrap();
        assert_eq!(x.stream.as_deref(), Some(&stripped[..]));
    }

    #[test]
    fn quality_shrinks_and_big_pictures_downsample_on_paper() {
        let photo = RgbaImage::from_fn(1200, 900, |x, y| image::Rgba([((x * 7 + y * 3) % 256) as u8, ((x ^ y) % 256) as u8, ((x * y) % 251) as u8, 255]));
        let mut last = 0;
        for q in [20u8, 50, 80, 95] {
            let n = write(vec![Source::Pixels { img: photo.clone(), from_jpeg: false }], &Setup { quality: q, ..Setup::default() }, &|_| true).unwrap().len();
            assert!(n >= last, "q{q}: {n} < {last}");
            last = n;
        }
        // 3000 px across a portrait A4 (~8 inches wide) is ~380 DPI: downsampled to 300 below
        // quality 100, kept at 100.
        let wide = RgbaImage::from_pixel(3000, 1000, image::Rgba([200, 10, 10, 255]));
        let s = Setup { size: PageSize::A4, orientation: Orientation::Portrait, margin_mm: 0.0, quality: 80, ..Setup::default() };
        let small = read::images(&write(vec![Source::Pixels { img: wide.clone(), from_jpeg: false }], &s, &|_| true).unwrap());
        assert!((small[0].width() as f32 - A4.0 / 72.0 * 300.0).abs() < 3.0, "{}", small[0].width());
        let full = read::images(&write(vec![Source::Pixels { img: wide, from_jpeg: false }], &Setup { quality: 100, ..s }, &|_| true).unwrap());
        assert_eq!(full[0].width(), 3000);
    }

    #[test]
    fn page_numbers_and_cancel() {
        let srcs = || vec![Source::Pixels { img: picture(20, 20, false), from_jpeg: false }, Source::Pixels { img: picture(20, 20, false), from_jpeg: false }];
        let bytes = write(srcs(), &Setup { page_numbers: true, ..Setup::default() }, &|_| true).unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("/Helvetica"));
        let err = write(srcs(), &Setup::default(), &|done| done < 1).unwrap_err();
        assert_eq!(err.to_string(), super::super::CANCELLED);
    }

    /// The system's PDF renderer (CoreGraphics, behind Preview) opens the file.
    #[test]
    fn opens_in_the_system_renderer() {
        if std::process::Command::new("sips").arg("--help").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("clipper-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("t.pdf");
        let srcs = vec![Source::Pixels { img: picture(200, 100, true), from_jpeg: false }, Source::Pixels { img: picture(100, 200, false), from_jpeg: false }];
        std::fs::write(&pdf, write(srcs, &Setup { size: PageSize::Letter, page_numbers: true, quality: 70, ..Setup::default() }, &|_| true).unwrap()).unwrap();
        let png = dir.join("t.png");
        let out = std::process::Command::new("sips").args(["-s", "format", "png"]).arg(&pdf).arg("--out").arg(&png).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let page = image::open(&png).unwrap();
        // Letter landscape (the first picture is wide) at the renderer's 72 DPI.
        assert_eq!((page.width(), page.height()), (792, 612));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
