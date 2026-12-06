//! macOS ImageIO through its C API: the system encoders (HEIC, and for Convert AVIF, GIF, BMP
//! and ICO; no HEVC or AV1 encoder is bundled) and a decoder for whatever the `image` crate
//! can't read (HEIC, AVIF, GIF, BMP, odd TIFFs). Decoding draws into an sRGB bitmap, so ImageIO
//! does the color conversion and the EXIF turn.

use anyhow::{Result, anyhow};
use image::RgbaImage;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: Ref;
    fn CFRelease(cf: Ref);
    fn CFDataCreate(alloc: Ref, bytes: *const u8, len: isize) -> Ref;
    fn CFDataCreateMutable(alloc: Ref, cap: isize) -> Ref;
    fn CFDataGetLength(d: Ref) -> isize;
    fn CFDataGetBytePtr(d: Ref) -> *const u8;
    fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, enc: u32) -> Ref;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, size: isize, enc: u32) -> bool;
    fn CFDictionaryCreate(alloc: Ref, keys: *const Ref, values: *const Ref, n: isize, kcb: *const c_void, vcb: *const c_void) -> Ref;
    fn CFDictionaryGetValue(d: Ref, key: Ref) -> Ref;
    fn CFNumberCreate(alloc: Ref, ty: isize, val: *const c_void) -> Ref;
    fn CFNumberGetValue(n: Ref, ty: isize, out: *mut c_void) -> bool;
    fn CFArrayGetCount(a: Ref) -> isize;
    fn CFArrayGetValueAtIndex(a: Ref, i: isize) -> Ref;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: Ref;
    fn CGColorSpaceCreateWithName(name: Ref) -> Ref;
    fn CGColorSpaceRelease(cs: Ref);
    fn CGDataProviderCreateWithCFData(data: Ref) -> Ref;
    fn CGDataProviderRelease(p: Ref);
    fn CGImageCreate(w: usize, h: usize, bpc: usize, bpp: usize, bpr: usize, cs: Ref, info: u32, provider: Ref, decode: *const f64, interpolate: bool, intent: i32) -> Ref;
    fn CGImageRelease(i: Ref);
    fn CGImageGetWidth(i: Ref) -> usize;
    fn CGImageGetHeight(i: Ref) -> usize;
    fn CGBitmapContextCreate(data: *mut c_void, w: usize, h: usize, bpc: usize, bpr: usize, cs: Ref, info: u32) -> Ref;
    fn CGContextDrawImage(c: Ref, rect: CGRect, image: Ref);
    fn CGContextRelease(c: Ref);
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageDestinationLossyCompressionQuality: Ref;
    static kCGImageSourceCreateThumbnailFromImageAlways: Ref;
    static kCGImageSourceCreateThumbnailWithTransform: Ref;
    static kCGImageSourceThumbnailMaxPixelSize: Ref;
    static kCGImagePropertyPixelWidth: Ref;
    static kCGImagePropertyPixelHeight: Ref;
    fn CGImageDestinationCopyTypeIdentifiers() -> Ref;
    fn CGImageDestinationCreateWithData(data: Ref, ty: Ref, count: usize, opts: Ref) -> Ref;
    fn CGImageDestinationAddImage(d: Ref, image: Ref, props: Ref);
    fn CGImageDestinationFinalize(d: Ref) -> bool;
    fn CGImageSourceCreateWithData(data: Ref, opts: Ref) -> Ref;
    fn CGImageSourceGetCount(src: Ref) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(src: Ref, i: usize, opts: Ref) -> Ref;
    fn CGImageSourceCreateThumbnailAtIndex(src: Ref, i: usize, opts: Ref) -> Ref;
}

const UTF8: u32 = 0x0800_0100;
const NUMBER_F64: isize = 13;
const NUMBER_I64: isize = 4;
/// kCGImageAlphaLast (straight RGBA), kCGImageAlphaNoneSkipLast, kCGImageAlphaPremultipliedLast.
const ALPHA_LAST: u32 = 3;
const NONE_SKIP_LAST: u32 = 5;
const PREMULTIPLIED_LAST: u32 = 1;

/// Releases a CoreFoundation object when dropped.
struct Owned(Ref);

impl Owned {
    fn new(r: Ref) -> Option<Self> {
        (!r.is_null()).then_some(Self(r))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

fn cfstr(s: &str) -> Owned {
    let c = std::ffi::CString::new(s).unwrap();
    Owned::new(unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) }).expect("CFString")
}

fn dict(pairs: &[(Ref, Ref)]) -> Owned {
    let keys: Vec<Ref> = pairs.iter().map(|p| p.0).collect();
    let values: Vec<Ref> = pairs.iter().map(|p| p.1).collect();
    unsafe {
        Owned::new(CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as isize,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        ))
        .expect("CFDictionary")
    }
}

fn number_f64(v: f64) -> Owned {
    Owned::new(unsafe { CFNumberCreate(std::ptr::null(), NUMBER_F64, &v as *const f64 as *const c_void) }).expect("CFNumber")
}

fn number_i64(v: i64) -> Owned {
    Owned::new(unsafe { CFNumberCreate(std::ptr::null(), NUMBER_I64, &v as *const i64 as *const c_void) }).expect("CFNumber")
}

/// Whether this Mac can write HEIC (`CLIPPER_NO_HEIC=1` pretends it can't, in debug builds).
pub fn heic_writable() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("CLIPPER_NO_HEIC").is_some() {
        return false;
    }
    writable("public.heic")
}

/// Whether the system can write the type `uti` (e.g. `public.avif`); the list is read once.
pub fn writable(uti: &str) -> bool {
    static TYPES: OnceLock<Vec<String>> = OnceLock::new();
    TYPES
        .get_or_init(|| unsafe {
            let Some(list) = Owned::new(CGImageDestinationCopyTypeIdentifiers()) else { return Vec::new() };
            (0..CFArrayGetCount(list.0))
                .filter_map(|i| {
                    let s = CFArrayGetValueAtIndex(list.0, i);
                    let mut buf = [0 as c_char; 128];
                    CFStringGetCString(s, buf.as_mut_ptr(), buf.len() as isize, UTF8).then(|| std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
                })
                .collect()
        })
        .iter()
        .any(|t| t == uti)
}

/// Whether the system HEIC encoder keeps transparency (probed once: a half-transparent
/// picture is encoded and read back).
pub fn heic_keeps_alpha() -> bool {
    heic_writable() && keeps_alpha("public.heic")
}

/// Whether the system encoder for `uti` keeps transparency, probed once per type: a
/// half-transparent picture is encoded and read back.
pub fn keeps_alpha(uti: &str) -> bool {
    static KEEPS: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = KEEPS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(k) = cache.lock().ok().and_then(|c| c.get(uti).copied()) {
        return k;
    }
    let keeps = writable(uti) && {
        let img = RgbaImage::from_fn(32, 32, |x, _| image::Rgba([200, 30, 30, if x < 16 { 0 } else { 255 }]));
        write(&img, uti, 0.9, true).and_then(|bytes| decode(&bytes)).is_ok_and(|back| back.get_pixel(4, 16)[3] < 64 && back.get_pixel(28, 16)[3] > 192)
    };
    if let Ok(mut c) = cache.lock() {
        c.insert(uti.to_string(), keeps);
    }
    keeps
}

/// Any type the system can write (`writable`), at `quality` (1..=100, for the lossy ones).
/// Transparency is written when the picture has any; flatten first where it isn't kept.
pub fn encode(img: &RgbaImage, uti: &str, quality: u8) -> Result<Vec<u8>> {
    if !writable(uti) {
        return Err(anyhow!("Saving this format needs system support that is not available on this computer."));
    }
    let alpha = img.pixels().any(|p| p[3] < 255);
    write(img, uti, quality.clamp(1, 100) as f64 / 100.0, alpha)
}

/// HEIC at `quality` (1..=100). The pixels must already be flattened when the encoder
/// doesn't keep alpha (`heic_keeps_alpha`).
pub fn encode_heic(img: &RgbaImage, quality: u8) -> Result<Vec<u8>> {
    if !heic_writable() {
        return Err(anyhow!("HEIC saving needs system support that is not available on this computer."));
    }
    let alpha = img.pixels().any(|p| p[3] < 255);
    write(img, "public.heic", quality.clamp(1, 100) as f64 / 100.0, alpha)
}

fn write(img: &RgbaImage, uti: &str, quality: f64, alpha: bool) -> Result<Vec<u8>> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    unsafe {
        let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let data = Owned::new(CFDataCreate(std::ptr::null(), img.as_raw().as_ptr(), img.as_raw().len() as isize)).ok_or_else(|| anyhow!("out of memory"))?;
        let provider = CGDataProviderCreateWithCFData(data.0);
        let image = CGImageCreate(w, h, 8, 32, w * 4, cs, if alpha { ALPHA_LAST } else { NONE_SKIP_LAST }, provider, std::ptr::null(), false, 0);
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(cs);
        if image.is_null() {
            return Err(anyhow!("Could not prepare the picture for encoding"));
        }
        let out = Owned::new(CFDataCreateMutable(std::ptr::null(), 0)).ok_or_else(|| anyhow!("out of memory"))?;
        let ty = cfstr(uti);
        let Some(dest) = Owned::new(CGImageDestinationCreateWithData(out.0, ty.0, 1, std::ptr::null())) else {
            CGImageRelease(image);
            return Err(anyhow!("Saving this format needs system support that is not available on this computer."));
        };
        let q = number_f64(quality);
        let props = dict(&[(kCGImageDestinationLossyCompressionQuality, q.0)]);
        CGImageDestinationAddImage(dest.0, image, props.0);
        let ok = CGImageDestinationFinalize(dest.0);
        CGImageRelease(image);
        if !ok {
            return Err(anyhow!("The system encoder could not write this picture"));
        }
        let len = CFDataGetLength(out.0) as usize;
        Ok(std::slice::from_raw_parts(CFDataGetBytePtr(out.0), len).to_vec())
    }
}

/// Any picture ImageIO can read, upright (EXIF orientation applied), in sRGB, straight alpha.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    unsafe {
        let data = Owned::new(CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)).ok_or_else(|| anyhow!("out of memory"))?;
        let src = Owned::new(CGImageSourceCreateWithData(data.0, std::ptr::null())).ok_or_else(|| anyhow!("Not a picture this Mac can read"))?;
        if CGImageSourceGetCount(src.0) == 0 {
            return Err(anyhow!("Not a picture this Mac can read"));
        }
        let props = Owned::new(CGImageSourceCopyPropertiesAtIndex(src.0, 0, std::ptr::null())).ok_or_else(|| anyhow!("Not a picture this Mac can read"))?;
        let dim = |key: Ref| {
            let n = CFDictionaryGetValue(props.0, key);
            let mut v: i64 = 0;
            if !n.is_null() {
                CFNumberGetValue(n, NUMBER_I64, &mut v as *mut i64 as *mut c_void);
            }
            v
        };
        let long = dim(kCGImagePropertyPixelWidth).max(dim(kCGImagePropertyPixelHeight)).max(1);
        let max = number_i64(long);
        let opts = dict(&[
            (kCGImageSourceCreateThumbnailFromImageAlways, kCFBooleanTrue),
            (kCGImageSourceCreateThumbnailWithTransform, kCFBooleanTrue),
            (kCGImageSourceThumbnailMaxPixelSize, max.0),
        ]);
        let image = CGImageSourceCreateThumbnailAtIndex(src.0, 0, opts.0);
        if image.is_null() {
            return Err(anyhow!("Could not decode this picture"));
        }
        let (w, h) = (CGImageGetWidth(image), CGImageGetHeight(image));
        let mut buf = vec![0u8; w * h * 4];
        let cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let ctx = CGBitmapContextCreate(buf.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, cs, PREMULTIPLIED_LAST);
        CGColorSpaceRelease(cs);
        if ctx.is_null() {
            CGImageRelease(image);
            return Err(anyhow!("Could not decode this picture"));
        }
        CGContextDrawImage(ctx, CGRect { x: 0.0, y: 0.0, w: w as f64, h: h as f64 }, image);
        CGContextRelease(ctx);
        CGImageRelease(image);
        for p in buf.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a > 0 && a < 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
                }
            }
        }
        RgbaImage::from_raw(w as u32, h as u32, buf).ok_or_else(|| anyhow!("Could not decode this picture"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heic_round_trip_when_supported() {
        if !heic_writable() {
            eprintln!("HEIC not writable here: skipped");
            return;
        }
        let img = RgbaImage::from_fn(64, 48, |x, y| image::Rgba([(x * 4) as u8, (y * 5) as u8, 128, 255]));
        let bytes = encode_heic(&img, 90).unwrap();
        assert!(bytes.windows(4).any(|w| w == b"ftyp"));
        let back = decode(&bytes).unwrap();
        assert_eq!(back.dimensions(), (64, 48));
        let (a, b) = (img.get_pixel(40, 30), back.get_pixel(40, 30));
        for c in 0..3 {
            assert!((a[c] as i32 - b[c] as i32).abs() < 12, "{a:?} vs {b:?}");
        }
    }
}
