//! Resizing with fast_image_resize (SIMD, alpha-aware): Lanczos for output, bilinear for
//! proxies and masks.

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::{GrayImage, RgbaImage};

/// The size that fits `(w, h)` inside `max` on its long side (never larger than the original).
pub fn fit_long_side(w: u32, h: u32, max: u32) -> (u32, u32) {
    let long = w.max(h);
    if max == 0 || long <= max {
        return (w, h);
    }
    let k = max as f64 / long as f64;
    (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
}

fn run(src: &[u8], (sw, sh): (u32, u32), (dw, dh): (u32, u32), px: PixelType, alg: ResizeAlg) -> Vec<u8> {
    let bpp = if px == PixelType::U8 { 1 } else { 4 };
    let Ok(src_img) = ImageRef::new(sw, sh, src, px) else {
        return vec![0; (dw * dh) as usize * bpp];
    };
    let mut dst = Image::new(dw, dh, px);
    let opts = ResizeOptions::new().resize_alg(alg);
    if Resizer::new().resize(&src_img, &mut dst, &opts).is_err() {
        return vec![0; (dw * dh) as usize * bpp];
    }
    dst.into_vec()
}

/// High-quality RGBA resize (Lanczos3, premultiplied so edges don't pick up the color under
/// transparent pixels).
pub fn rgba(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let buf = run(img.as_raw(), img.dimensions(), (w, h), PixelType::U8x4, ResizeAlg::Convolution(FilterType::Lanczos3));
    RgbaImage::from_raw(w, h, buf).unwrap_or_else(|| RgbaImage::new(w, h))
}

/// A fast RGBA resize for previews and model input (bilinear).
pub fn rgba_fast(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let buf = run(img.as_raw(), img.dimensions(), (w, h), PixelType::U8x4, ResizeAlg::Convolution(FilterType::Bilinear));
    RgbaImage::from_raw(w, h, buf).unwrap_or_else(|| RgbaImage::new(w, h))
}

/// Grayscale (masks), bilinear.
pub fn gray(img: &GrayImage, w: u32, h: u32) -> GrayImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let buf = run(img.as_raw(), img.dimensions(), (w, h), PixelType::U8, ResizeAlg::Convolution(FilterType::Bilinear));
    GrayImage::from_raw(w, h, buf).unwrap_or_else(|| GrayImage::new(w, h))
}

/// A downscaled proxy for thumbnails and on-screen previews.
pub fn proxy(img: &RgbaImage, long: u32) -> RgbaImage {
    let (w, h) = fit_long_side(img.width(), img.height(), long);
    rgba_fast(img, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_and_keeps_size() {
        assert_eq!(fit_long_side(4000, 3000, 1920), (1920, 1440));
        assert_eq!(fit_long_side(3000, 4000, 1280), (960, 1280));
        assert_eq!(fit_long_side(800, 600, 1920), (800, 600));
        assert_eq!(fit_long_side(800, 600, 0), (800, 600));
        let img = RgbaImage::from_pixel(400, 200, image::Rgba([10, 200, 30, 255]));
        let small = rgba(&img, 100, 50);
        assert_eq!(small.dimensions(), (100, 50));
        assert_eq!(small.get_pixel(50, 25).0, [10, 200, 30, 255]);
        let m = gray(&GrayImage::from_pixel(10, 10, image::Luma([77])), 40, 40);
        assert_eq!(m.get_pixel(20, 20)[0], 77);
    }
}
