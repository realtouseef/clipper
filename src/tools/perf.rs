//! Performance checks (opt-in; release build, one per process so peak memory is honest):
//!
//!   cargo test --release -- --ignored --nocapture perf_compress_12mp
//!   cargo test --release -- --ignored --nocapture perf_cutout_12mp
//!   cargo test --release -- --ignored --nocapture perf_8000px_memory
//!
//! Targets: compress a 12 MP photo in < 2 s; remove its background in < 8 s on the CPU with
//! the Standard model; peak memory < 1.5 GB for an 8000 px picture.

use crate::bgremove::{self, Engine, refine};
use crate::imaging::{codec, compress};
use image::RgbaImage;
use std::time::Instant;

/// A photo at `w`×`h`: a real picture upscaled, plus fine noise (sensor grain) so encoders
/// see real-world detail rather than smooth upscaling.
fn photo(w: u32, h: u32) -> RgbaImage {
    photo_of("46-old-town.jpg", w, h)
}

/// The same from another built-in picture (15-cat.jpg has a clear subject).
fn photo_of(file: &str, w: u32, h: u32) -> RgbaImage {
    let src = image::open(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/backgrounds").join(file)).unwrap().to_rgba8();
    let mut img = crate::imaging::resize::rgba(&src, w, h);
    let mut seed = 7u32;
    for p in img.pixels_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let n = ((seed >> 27) as i32) - 16;
        for c in 0..3 {
            p[c] = (p[c] as i32 + n / 2).clamp(0, 255) as u8;
        }
    }
    img
}

fn peak_mb() -> f64 {
    let mut u: libc_rusage = unsafe { std::mem::zeroed() };
    unsafe { getrusage(0, &mut u) };
    u.ru_maxrss as f64 / 1e6 // bytes on macOS
}

#[repr(C)]
struct libc_rusage {
    ru_utime: [i64; 2],
    ru_stime: [i64; 2],
    ru_maxrss: i64,
    _rest: [i64; 13],
}

unsafe extern "C" {
    fn getrusage(who: i32, usage: *mut libc_rusage) -> i32;
}

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("clipper-perf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
#[ignore]
fn perf_compress_12mp() {
    let dir = tmp("compress");
    let img = photo(4000, 3000);
    let jpg = dir.join("photo.jpg");
    std::fs::write(&jpg, codec::jpg(&img, 95, [255; 3], &codec::Meta::default()).unwrap()).unwrap();
    let png = dir.join("photo.png");
    img.save(&png).unwrap();
    for (label, path, s) in [
        ("JPG → JPG q80", &jpg, compress::Settings::default()),
        ("JPG → WebP q80", &jpg, compress::Settings { output: compress::Output::Webp, ..Default::default() }),
        ("PNG → PNG lossless", &png, compress::Settings::default()),
        ("PNG → JPG q80", &png, compress::Settings { output: compress::Output::Jpg, ..Default::default() }),
        ("JPG → JPG q80, max 1920", &jpg, compress::Settings { max_dim: 1920, ..Default::default() }),
    ] {
        let t = Instant::now();
        let out = compress::compress_file(path, &s, &|| false).unwrap();
        println!("PERF compress 12 MP {label}: {:.2} s, {} → {} ({:.0}% saved)", t.elapsed().as_secs_f64(), codec::human_size(out.before), codec::human_size(out.after), out.percent_saved());
    }
    // A 12 MP screenshot-like PNG with Reduce colors.
    let shot = RgbaImage::from_fn(4000, 3000, |x, y| if (y / 40) % 3 == 0 && x % 300 < 240 { image::Rgba([40, 40, 48, 255]) } else if x < 600 { image::Rgba([242, 242, 246, 255]) } else { image::Rgba([255, 255, 255, 255]) });
    let shot_path = dir.join("shot.png");
    shot.save(&shot_path).unwrap();
    let t = Instant::now();
    let out = compress::compress_file(&shot_path, &compress::Settings { reduce_colors: true, ..Default::default() }, &|| false).unwrap();
    println!("PERF compress 12 MP screenshot PNG reduce colors: {:.2} s, {} → {}", t.elapsed().as_secs_f64(), codec::human_size(out.before), codec::human_size(out.after));
    println!("PERF peak memory: {:.0} MB", peak_mb());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn perf_png_presets() {
    let img = photo(4000, 3000);
    let mut raw = Vec::new();
    image::codecs::png::PngEncoder::new(&mut raw).write_image(img.as_raw(), 4000, 3000, image::ExtendedColorType::Rgba8).unwrap();
    for preset in 0..=3u8 {
        let mut o = oxipng::Options::from_preset(preset);
        o.optimize_alpha = true;
        let t = Instant::now();
        let out = oxipng::optimize_from_memory(&raw, &o).unwrap();
        println!("PERF oxipng preset {preset}: {:.2} s, {} → {}", t.elapsed().as_secs_f64(), codec::human_size(raw.len() as u64), codec::human_size(out.len() as u64));
    }
}

use image::ImageEncoder;

#[test]
#[ignore]
fn perf_cutout_12mp() {
    if !Engine::Standard.ready() {
        println!("PERF the Standard model isn't installed: skipped");
        return;
    }
    let dir = tmp("cutout");
    let path = dir.join("photo.jpg");
    std::fs::write(&path, codec::jpg(&photo_of("15-cat.jpg", 3000, 4000), 92, [255; 3], &codec::Meta::default()).unwrap()).unwrap();
    // Warm the model (loading happens once per app run).
    let t = Instant::now();
    let _ = bgremove::remove(&RgbaImage::from_pixel(64, 64, image::Rgba([128, 128, 128, 255])), Engine::Standard);
    println!("PERF model load: {:.2} s", t.elapsed().as_secs_f64());
    let t = Instant::now();
    let img = super::load_pixels(&path).unwrap();
    let t_decode = t.elapsed();
    let cut = bgremove::remove(&img, Engine::Standard).unwrap();
    let t_mask = t.elapsed();
    let kept = cut.mask.pixels().filter(|p| p[0] > 127).count() as f64 / (cut.mask.width() * cut.mask.height()) as f64;
    println!("PERF subject covers {:.0}% of the picture, low confidence: {}", kept * 100.0, cut.low_confidence);
    let mask = refine::finish(&cut.mask, &refine::Edge { feather: 2.0, shift: 0.0, spill: true }, &[], 1.0);
    let out = refine::compose(&img, &mask, true, None);
    let t_compose = t.elapsed();
    let bytes = bgremove::CutFormat::Png.encode(&out).unwrap();
    let total = t.elapsed();
    println!(
        "PERF cutout 12 MP (Standard, CPU): decode {:.2} s, model + guided refine {:.2} s, edges + spill + compose {:.2} s, PNG encode {:.2} s, total {:.2} s ({})",
        t_decode.as_secs_f64(),
        (t_mask - t_decode).as_secs_f64(),
        (t_compose - t_mask).as_secs_f64(),
        (total - t_compose).as_secs_f64(),
        total.as_secs_f64(),
        codec::human_size(bytes.len() as u64)
    );
    println!("PERF peak memory: {:.0} MB", peak_mb());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn perf_8000px_memory() {
    let dir = tmp("8000");
    let path = dir.join("big.jpg");
    {
        // Built as RGB and written by a streaming encoder, so the fixture itself stays small.
        let src = image::open(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/backgrounds/15-cat.jpg")).unwrap().to_rgb8();
        let mut img = image::imageops::resize(&src, 6000, 8000, image::imageops::FilterType::Triangle);
        let mut seed = 3u32;
        for p in img.pixels_mut() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = ((seed >> 27) as i32) - 16;
            for c in 0..3 {
                p[c] = (p[c] as i32 + n / 2).clamp(0, 255) as u8;
            }
        }
        let f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        image::codecs::jpeg::JpegEncoder::new_with_quality(f, 90).write_image(img.as_raw(), 6000, 8000, image::ExtendedColorType::Rgb8).unwrap();
    }
    println!("PERF after writing the 48 MP test file: {:.0} MB", peak_mb());
    let t = Instant::now();
    let out = compress::compress_file(&path, &compress::Settings::default(), &|| false).unwrap();
    println!("PERF compress 8000×6000: {:.2} s ({} → {}), peak {:.0} MB", t.elapsed().as_secs_f64(), codec::human_size(out.before), codec::human_size(out.after), peak_mb());
    drop(out);
    if Engine::Standard.ready() {
        let t = Instant::now();
        let img = super::load_pixels(&path).unwrap();
        let cut = bgremove::remove(&img, Engine::Standard).unwrap();
        let mask = refine::finish(&cut.mask, &refine::Edge { feather: 4.0, shift: -2.0, spill: true }, &[], 1.0);
        drop(cut);
        let out = refine::compose(&img, &mask, true, None);
        drop(img);
        let bytes = bgremove::CutFormat::Png.encode(&out).unwrap();
        println!("PERF cutout 8000×6000: {:.2} s ({}), peak {:.0} MB", t.elapsed().as_secs_f64(), codec::human_size(bytes.len() as u64), peak_mb());
    }
    let peak = peak_mb();
    println!("PERF peak memory overall: {peak:.0} MB");
    assert!(peak < 1500.0, "peak memory {peak:.0} MB");
    let _ = std::fs::remove_dir_all(&dir);
}
