//! Mask math for background removal, pure and unit tested.
//!
//! The model sees a small copy of the picture (320 or 1024 px). Its soft mask is brought back
//! to full resolution with a fast guided filter: the filter's linear coefficients are worked
//! out on a ≤1024 px copy and applied to every full-resolution pixel, so hair and fine edges
//! follow the real picture while memory stays proportional to the output (an 8000 px picture
//! needs one 8-bit mask, never full-size float buffers). Confident areas are snapped to fully
//! in or out; the guided result is used in the uncertain band along the edges.
//!
//! Then, in order: shift edge (grow/shrink), brush strokes (restore/erase), feather, and at
//! composition the color spill removal (edge colors unmixed from the local background).

use image::{GrayImage, RgbImage, RgbaImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

// ---------- small helpers ----------

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Box mean of a `w`×`h` float map, radius `r`, edges clamped. O(n).
fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; src.len()];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = &src[y * w..(y + 1) * w];
        let at = |i: isize| s[i.clamp(0, w as isize - 1) as usize];
        let mut acc: f32 = (-(r as isize)..=r as isize).map(at).sum();
        let n = (2 * r + 1) as f32;
        for (x, o) in row.iter_mut().enumerate() {
            *o = acc / n;
            acc += at(x as isize + r as isize + 1) - at(x as isize - r as isize);
        }
    });
    let mut out = vec![0.0f32; src.len()];
    let n = (2 * r + 1) as f32;
    let row = |y: isize| y.clamp(0, h as isize - 1) as usize * w;
    let mut acc = vec![0.0f32; w];
    for k in -(r as isize)..=r as isize {
        let o = row(k);
        for x in 0..w {
            acc[x] += tmp[o + x];
        }
    }
    for y in 0..h {
        let (add, sub) = (row(y as isize + r as isize + 1), row(y as isize - r as isize));
        for x in 0..w {
            out[y * w + x] = acc[x] / n;
            acc[x] += tmp[add + x] - tmp[sub + x];
        }
    }
    out
}

/// Bilinear sample of a float map at fractional pixel coordinates (pixel centers at +0.5).
fn sample(map: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
    let fx = (x - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (y - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let a = map[y0 * w + x0] * (1.0 - tx) + map[y0 * w + x1] * tx;
    let b = map[y1 * w + x0] * (1.0 - tx) + map[y1 * w + x1] * tx;
    a * (1.0 - ty) + b * ty
}

// ---------- confidence ----------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Confidence {
    /// Share of the picture the model calls foreground (p > 0.5).
    pub foreground: f32,
    /// Mean |2p − 1|: 1 = every pixel decided, 0 = all unsure.
    pub decisive: f32,
    pub peak: f32,
}

impl Confidence {
    /// No clear subject: nothing (or almost nothing) found, or the model is unsure overall.
    pub fn low(&self) -> bool {
        self.peak < 0.5 || self.foreground < 0.003 || self.decisive < 0.5
    }
}

/// From the model's raw output (after its sigmoid, before any normalization).
pub fn confidence(p: &[f32]) -> Confidence {
    if p.is_empty() {
        return Confidence { foreground: 0.0, decisive: 0.0, peak: 0.0 };
    }
    let n = p.len() as f32;
    let foreground = p.iter().filter(|v| **v > 0.5).count() as f32 / n;
    let decisive = p.iter().map(|v| (2.0 * v - 1.0).abs()).sum::<f32>() / n;
    let peak = p.iter().cloned().fold(0.0, f32::max);
    Confidence { foreground, decisive, peak }
}

/// Stretches to the full 0..1 range (what the models' reference code does).
pub fn normalize(p: &mut [f32]) {
    let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
    if hi - lo > 1e-6 {
        for v in p.iter_mut() {
            *v = (*v - lo) / (hi - lo);
        }
    }
}

// ---------- guided upsampling ----------

/// The model's mask (`p`, `pw`×`ph`, 0..1) at the full resolution of `img`, edges guided by
/// the picture's colors (a color guided filter: red against blue of the same brightness still
/// counts as an edge).
pub fn guided_upsample(img: &RgbaImage, p: &[f32], pw: u32, ph: u32) -> GrayImage {
    let (w, h) = img.dimensions();
    let (lw, lh) = crate::imaging::resize::fit_long_side(w, h, 1024);
    let (lwu, lhu) = (lw as usize, lh as usize);
    let n = lwu * lhu;
    let small = crate::imaging::resize::rgba_fast(img, lw, lh);
    let ch = |c: usize| -> Vec<f32> { small.as_raw().chunks_exact(4).map(|q| q[c] as f32 / 255.0).collect() };
    let guide = [ch(0), ch(1), ch(2)];
    let (sx, sy) = (pw as f32 / lw as f32, ph as f32 / lh as f32);
    // The model's mask, a little sharpened (its edges are a few model pixels wide).
    let mask_lo: Vec<f32> = (0..n).map(|i| smoothstep(0.2, 0.8, sample(p, pw as usize, ph as usize, ((i % lwu) as f32 + 0.5) * sx, ((i / lwu) as f32 + 0.5) * sy))).collect();
    // The window covers the model's own edge blur: ~2 model pixels at the working size.
    let ratio = lw.max(lh) as f32 / pw.max(ph).max(1) as f32;
    let r = ((lw.max(lh) as f32 / 128.0).max(2.0 * ratio).round() as usize).clamp(2, 32);
    let eps = 1e-3f32;
    let bm = |v: &Vec<f32>| box_mean(v, lwu, lhu, r);
    let mean_i: Vec<Vec<f32>> = guide.iter().map(bm).collect();
    let mean_p = bm(&mask_lo);
    let prod = |a: &[f32], b: &[f32]| -> Vec<f32> { a.iter().zip(b).map(|(x, y)| x * y).collect() };
    // Covariances: rr, rg, rb, gg, gb, bb; and color × mask.
    let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let sig: Vec<Vec<f32>> = pairs
        .iter()
        .map(|&(a, b)| {
            let m = bm(&prod(&guide[a], &guide[b]));
            m.iter().enumerate().map(|(i, v)| v - mean_i[a][i] * mean_i[b][i]).collect()
        })
        .collect();
    let cov_ip: Vec<Vec<f32>> = (0..3)
        .map(|c| {
            let m = bm(&prod(&guide[c], &mask_lo));
            m.iter().enumerate().map(|(i, v)| v - mean_i[c][i] * mean_p[i]).collect()
        })
        .collect();
    let mut coef = [vec![0f32; n], vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    // How much picture edge there is around each pixel: where there's none, the guided value
    // is just the model's blur, so a narrow threshold of the model's mask is used instead.
    let mut edge = vec![0f32; n];
    for i in 0..n {
        let (rr, rg, rb, gg, gb, bb) = (sig[0][i] + eps, sig[1][i], sig[2][i], sig[3][i] + eps, sig[4][i], sig[5][i] + eps);
        // Inverse of the symmetric 3×3 (cofactors).
        let c00 = gg * bb - gb * gb;
        let c01 = rb * gb - rg * bb;
        let c02 = rg * gb - rb * gg;
        let c11 = rr * bb - rb * rb;
        let c12 = rb * rg - rr * gb;
        let c22 = rr * gg - rg * rg;
        let det = rr * c00 + rg * c01 + rb * c02;
        let (v0, v1, v2) = (cov_ip[0][i], cov_ip[1][i], cov_ip[2][i]);
        let (a0, a1, a2) = if det.abs() > 1e-12 {
            ((c00 * v0 + c01 * v1 + c02 * v2) / det, (c01 * v0 + c11 * v1 + c12 * v2) / det, (c02 * v0 + c12 * v1 + c22 * v2) / det)
        } else {
            (0.0, 0.0, 0.0)
        };
        coef[0][i] = a0;
        coef[1][i] = a1;
        coef[2][i] = a2;
        coef[3][i] = mean_p[i] - a0 * mean_i[0][i] - a1 * mean_i[1][i] - a2 * mean_i[2][i];
        let var = (sig[0][i] + sig[3][i] + sig[5][i]).max(0.0);
        edge[i] = var / (var + 1e-3);
    }
    let coef: Vec<Vec<f32>> = coef.iter().map(bm).collect();
    let edge = bm(&edge);
    // Full resolution, row by row.
    let (kx, ky) = (lw as f32 / w as f32, lh as f32 / h as f32);
    let (px, py) = (pw as f32 / w as f32, ph as f32 / h as f32);
    let mut out = GrayImage::new(w, h);
    let raw = img.as_raw();
    let wu = w as usize;
    let buf: &mut [u8] = &mut out;
    buf.par_chunks_mut(wu).enumerate().for_each(|(y, row)| {
        let fy = y as f32 + 0.5;
        for (x, o) in row.iter_mut().enumerate() {
            let fx = x as f32 + 0.5;
            let px_ = &raw[(y * wu + x) * 4..(y * wu + x) * 4 + 4];
            let (lx, ly) = (fx * kx, fy * ky);
            let q = (0..3).map(|c| sample(&coef[c], lwu, lhu, lx, ly) * px_[c] as f32 / 255.0).sum::<f32>() + sample(&coef[3], lwu, lhu, lx, ly);
            let pu = sample(p, pw as usize, ph as usize, fx * px, fy * py);
            let e = sample(&edge, lwu, lhu, lx, ly);
            let guided = q.clamp(0.0, 1.0) * e + smoothstep(0.4, 0.6, pu) * (1.0 - e);
            // Confident: snap to in/out. Unsure (along edges): the guided value.
            let t = smoothstep(0.85, 0.98, (2.0 * pu - 1.0).abs());
            let hard = if pu > 0.5 { 1.0 } else { 0.0 };
            let v = guided * (1.0 - t) + hard * t;
            *o = (v * 255.0 + 0.5) as u8;
        }
    });
    out
}

// ---------- edge controls ----------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(default)]
pub struct Edge {
    /// 0..=20 px of softness.
    pub feather: f32,
    /// −10..=10 px: negative shrinks the cutout, positive grows it.
    pub shift: f32,
    /// Unmix the background's color from semi-transparent edge pixels.
    pub spill: bool,
}

impl Default for Edge {
    fn default() -> Self {
        Self { feather: 0.0, shift: 0.0, spill: true }
    }
}

/// Sliding max (grow) or min (shrink) over a square of radius `r`, edges clamped.
pub fn morph(mask: &GrayImage, r: u32, grow: bool) -> GrayImage {
    if r == 0 {
        return mask.clone();
    }
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    let pick = |a: u8, b: u8| if grow { a.max(b) } else { a.min(b) };
    // One line: van Herk/Gil-Werman blocks of 2r+1 (prefix/suffix extremes), O(n).
    let line = |src: &[u8], dst: &mut [u8]| {
        let n = src.len();
        let k = 2 * r as usize + 1;
        let at = |i: isize| src[i.clamp(0, n as isize - 1) as usize];
        let pad = r as usize;
        let len = n + 2 * pad;
        let ext: Vec<u8> = (0..len).map(|i| at(i as isize - pad as isize)).collect();
        let mut pre = ext.clone();
        let mut suf = ext.clone();
        for i in 1..len {
            if i % k != 0 {
                pre[i] = pick(pre[i - 1], ext[i]);
            }
        }
        for i in (0..len - 1).rev() {
            if (i + 1) % k != 0 {
                suf[i] = pick(suf[i + 1], ext[i]);
            }
        }
        for (x, d) in dst.iter_mut().enumerate() {
            // Window [x, x + k − 1] in `ext` coordinates.
            *d = pick(suf[x], pre[x + k - 1]);
        }
    };
    // Rows into one buffer, then columns in place, 64 at a time (one extra buffer in all).
    let mut out = GrayImage::new(w as u32, h as u32);
    {
        let o: &mut [u8] = &mut out;
        o.par_chunks_mut(w).zip(mask.as_raw().par_chunks(w)).for_each(|(d, s)| line(s, d));
        const BLOCK: usize = 64;
        let mut cols = vec![0u8; BLOCK * h];
        let mut res = vec![0u8; BLOCK * h];
        for x0 in (0..w).step_by(BLOCK) {
            let n = BLOCK.min(w - x0);
            for y in 0..h {
                for k in 0..n {
                    cols[k * h + y] = o[y * w + x0 + k];
                }
            }
            res[..n * h].par_chunks_mut(h).zip(cols[..n * h].par_chunks(h)).for_each(|(d, s)| line(s, d));
            for y in 0..h {
                for k in 0..n {
                    o[y * w + x0 + k] = res[k * h + y];
                }
            }
        }
    }
    out
}

/// Three box passes (≈ Gaussian) of radius `r` over a mask, edges clamped.
pub fn blur(mask: &GrayImage, r: u32) -> GrayImage {
    if r == 0 {
        return mask.clone();
    }
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    let mut a: Vec<u8> = mask.as_raw().clone();
    let r = r as isize;
    let n = (2 * r + 1) as u32;
    let mut b = vec![0u8; w * h];
    for _ in 0..3 {
        b.par_chunks_mut(w).zip(a.par_chunks(w)).for_each(|(d, s)| {
            let at = |i: isize| s[i.clamp(0, w as isize - 1) as usize] as u32;
            let mut acc: u32 = (-r..=r).map(at).sum();
            for (x, o) in d.iter_mut().enumerate() {
                *o = ((acc + n / 2) / n) as u8;
                acc = acc + at(x as isize + r + 1) - at(x as isize - r);
            }
        });
        let row = |y: isize| y.clamp(0, h as isize - 1) as usize * w;
        let mut acc = vec![0u32; w];
        for k in -r..=r {
            let o = row(k);
            for x in 0..w {
                acc[x] += b[o + x] as u32;
            }
        }
        for y in 0..h {
            let (add, sub) = (row(y as isize + r + 1), row(y as isize - r));
            for x in 0..w {
                a[y * w + x] = ((acc[x] + n / 2) / n) as u8;
                acc[x] = acc[x] + b[add + x] as u32 - b[sub + x] as u32;
            }
        }
    }
    GrayImage::from_raw(w as u32, h as u32, a).expect("same size")
}

// ---------- brushes ----------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Brush {
    /// Brings the original pixels back.
    Restore,
    /// Makes pixels transparent.
    Erase,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Stroke {
    pub brush: Brush,
    /// Full-resolution picture pixels.
    pub points: Vec<(f32, f32)>,
    pub radius: f32,
    /// 0..=1: 1 = a hard edge, 0 = soft all the way from the center.
    pub hardness: f32,
}

/// Paints strokes onto `mask`. `scale` maps full-resolution pixels to this mask's (a preview
/// proxy is smaller than 1).
pub fn apply_strokes(mask: &mut GrayImage, strokes: &[Stroke], scale: f32) {
    let (w, h) = (mask.width() as i32, mask.height() as i32);
    for s in strokes {
        let r = (s.radius * scale).max(0.5);
        let inner = r * s.hardness.clamp(0.0, 1.0);
        let pts: Vec<(f32, f32)> = s.points.iter().map(|(x, y)| (x * scale, y * scale)).collect();
        if pts.is_empty() {
            continue;
        }
        let (x0, y0, x1, y1) = pts.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |a, p| (a.0.min(p.0), a.1.min(p.1), a.2.max(p.0), a.3.max(p.1)));
        let bx0 = ((x0 - r).floor() as i32).clamp(0, w);
        let by0 = ((y0 - r).floor() as i32).clamp(0, h);
        let bx1 = ((x1 + r).ceil() as i32 + 1).clamp(0, w);
        let by1 = ((y1 + r).ceil() as i32 + 1).clamp(0, h);
        if bx0 >= bx1 || by0 >= by1 {
            continue;
        }
        let bw = (bx1 - bx0) as usize;
        let mut cover = vec![0.0f32; bw * (by1 - by0) as usize];
        let segs: Vec<((f32, f32), (f32, f32))> = if pts.len() == 1 { vec![(pts[0], pts[0])] } else { pts.windows(2).map(|p| (p[0], p[1])).collect() };
        for (a, b) in segs {
            let sx0 = ((a.0.min(b.0) - r).floor() as i32).max(bx0);
            let sy0 = ((a.1.min(b.1) - r).floor() as i32).max(by0);
            let sx1 = ((a.0.max(b.0) + r).ceil() as i32 + 1).min(bx1);
            let sy1 = ((a.1.max(b.1) + r).ceil() as i32 + 1).min(by1);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            for y in sy0..sy1 {
                for x in sx0..sx1 {
                    let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let t = if len2 > 0.0 { (((qx - a.0) * dx + (qy - a.1) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    let d = ((qx - a.0 - t * dx).powi(2) + (qy - a.1 - t * dy).powi(2)).sqrt();
                    let c = if d <= inner { 1.0 } else { 1.0 - smoothstep(inner, r, d) };
                    let i = (y - by0) as usize * bw + (x - bx0) as usize;
                    cover[i] = cover[i].max(c);
                }
            }
        }
        for y in by0..by1 {
            for x in bx0..bx1 {
                let c = cover[(y - by0) as usize * bw + (x - bx0) as usize];
                if c <= 0.0 {
                    continue;
                }
                let m = mask.get_pixel_mut(x as u32, y as u32);
                let v = m[0] as f32;
                m[0] = match s.brush {
                    Brush::Restore => v + (255.0 - v) * c,
                    Brush::Erase => v * (1.0 - c),
                }
                .round() as u8;
            }
        }
    }
}

/// The final mask: shift edge, strokes, feather. `scale` = this mask's pixels per
/// full-resolution pixel (radii are given at full resolution).
pub fn finish(base: &GrayImage, edge: &Edge, strokes: &[Stroke], scale: f32) -> GrayImage {
    let shift = (edge.shift.clamp(-10.0, 10.0) * scale).round() as i32;
    let mut m = if shift == 0 { base.clone() } else { morph(base, shift.unsigned_abs(), shift > 0) };
    apply_strokes(&mut m, strokes, scale);
    let r = (edge.feather.clamp(0.0, 20.0) * scale / 2.0).round() as u32;
    if r > 0 { blur(&m, r) } else { m }
}

// ---------- composition ----------

/// The cutout: `img` with `mask` as its alpha (times any alpha it had). With `spill`, edge
/// colors are unmixed from the nearby background. Fully transparent pixels get RGB 0, so
/// nothing removed survives in the file. With a `backdrop` (same size) the result is
/// composited onto it instead (opaque).
pub fn compose(img: &RgbaImage, mask: &GrayImage, spill: bool, backdrop: Option<&RgbImage>) -> RgbaImage {
    let (w, h) = img.dimensions();
    assert_eq!(mask.dimensions(), (w, h));
    // Local foreground and background colors on a small copy, for unmixing.
    let est = spill.then(|| {
        let (lw, lh) = crate::imaging::resize::fit_long_side(w, h, 512);
        let small = crate::imaging::resize::rgba_fast(img, lw, lh);
        let ms = crate::imaging::resize::gray(mask, lw, lh);
        let (lwu, lhu) = (lw as usize, lh as usize);
        let r = ((lw.max(lh) as f32 / 40.0).round() as usize).max(2);
        let mut fg = [vec![0f32; lwu * lhu], vec![0f32; lwu * lhu], vec![0f32; lwu * lhu]];
        let mut bg = fg.clone();
        let mut wf = vec![0f32; lwu * lhu];
        let mut wb = vec![0f32; lwu * lhu];
        for i in 0..lwu * lhu {
            let a = ms.as_raw()[i] as f32 / 255.0;
            let p = &small.as_raw()[i * 4..i * 4 + 4];
            let (af, ab) = (a * a, (1.0 - a) * (1.0 - a));
            for c in 0..3 {
                fg[c][i] = p[c] as f32 * af;
                bg[c][i] = p[c] as f32 * ab;
            }
            wf[i] = af;
            wb[i] = ab;
        }
        let wf = box_mean(&box_mean(&wf, lwu, lhu, r), lwu, lhu, r);
        let wb = box_mean(&box_mean(&wb, lwu, lhu, r), lwu, lhu, r);
        let fg: Vec<Vec<f32>> = fg.iter().map(|ch| box_mean(&box_mean(ch, lwu, lhu, r), lwu, lhu, r).iter().zip(&wf).map(|(v, w)| v / w.max(1e-4)).collect()).collect();
        let bg: Vec<Vec<f32>> = bg.iter().map(|ch| box_mean(&box_mean(ch, lwu, lhu, r), lwu, lhu, r).iter().zip(&wb).map(|(v, w)| v / w.max(1e-4)).collect()).collect();
        (fg, bg, lwu, lhu, lw as f32 / w as f32, lh as f32 / h as f32)
    });
    let mut out = RgbaImage::new(w, h);
    let wu = w as usize;
    let (src, m) = (img.as_raw(), mask.as_raw());
    let buf: &mut [u8] = &mut out;
    buf.par_chunks_mut(wu * 4).enumerate().for_each(|(y, row)| {
        for x in 0..wu {
            let i = y * wu + x;
            let p = &src[i * 4..i * 4 + 4];
            let a8 = (m[i] as u32 * p[3] as u32 + 127) / 255;
            let a = a8 as f32 / 255.0;
            let mut f = [p[0] as f32, p[1] as f32, p[2] as f32];
            if let Some((fg, bg, lw, lh, kx, ky)) = &est
                && a8 > 0
                && a8 < 250
            {
                let (sx, sy) = ((x as f32 + 0.5) * kx, (y as f32 + 0.5) * ky);
                let rel = smoothstep(0.15, 0.6, a);
                for c in 0..3 {
                    let b = sample(&bg[c], *lw, *lh, sx, sy);
                    let fe = sample(&fg[c], *lw, *lh, sx, sy);
                    let unmixed = ((f[c] - (1.0 - a) * b) / a.max(1e-3)).clamp(0.0, 255.0);
                    f[c] = fe * (1.0 - rel) + unmixed * rel;
                }
            }
            let o = &mut row[x * 4..x * 4 + 4];
            match backdrop {
                Some(bd) => {
                    let q = &bd.as_raw()[i * 3..i * 3 + 3];
                    for c in 0..3 {
                        o[c] = (f[c] * a + q[c] as f32 * (1.0 - a) + 0.5) as u8;
                    }
                    o[3] = 255;
                }
                None if a8 == 0 => o.copy_from_slice(&[0, 0, 0, 0]),
                None => {
                    for c in 0..3 {
                        o[c] = (f[c] + 0.5) as u8;
                    }
                    o[3] = a8 as u8;
                }
            }
        }
    });
    out
}

/// A checkerboard backdrop (preview only).
pub fn checker(w: u32, h: u32, cell: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| if (x / cell.max(1) + y / cell.max(1)) % 2 == 0 { image::Rgb([238, 238, 238]) } else { image::Rgb([219, 219, 219]) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disc of `fg` on `bg`, and its true mask.
    fn disc(w: u32, h: u32, fg: [u8; 3], bg: [u8; 3]) -> (RgbaImage, GrayImage) {
        let (cx, cy, r) = (w as f32 / 2.0, h as f32 / 2.0, w.min(h) as f32 / 3.0);
        let inside = |x: u32, y: u32| ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt() < r;
        let img = RgbaImage::from_fn(w, h, |x, y| {
            let c = if inside(x, y) { fg } else { bg };
            image::Rgba([c[0], c[1], c[2], 255])
        });
        let truth = GrayImage::from_fn(w, h, |x, y| image::Luma([if inside(x, y) { 255 } else { 0 }]));
        (img, truth)
    }

    /// A low-res "model output" of the truth: square, soft edges a couple of pixels wide
    /// (like U²-Netp's 320 px output).
    fn model_like(truth: &GrayImage, n: u32) -> Vec<f32> {
        let small = crate::imaging::resize::gray(truth, n, n);
        blur(&small, 1).as_raw().iter().map(|v| *v as f32 / 255.0).collect()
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

    #[test]
    fn guided_upsample_follows_the_real_edge() {
        let (img, truth) = disc(1200, 900, [230, 60, 40], [30, 90, 200]);
        let p = model_like(&truth, 320);
        let m = guided_upsample(&img, &p, 320, 320);
        if let Some(dir) = std::env::var_os("CLIPPER_KEEP") {
            let _ = m.save(std::path::Path::new(&dir).join("guided.png"));
        }
        assert_eq!(m.dimensions(), (1200, 900));
        assert!(iou(&m, &truth) > 0.97, "iou {}", iou(&m, &truth));
        // Sharper than plain upscaling: few unsure pixels.
        let soft = m.pixels().filter(|v| v[0] > 20 && v[0] < 235).count() as f32 / (1200.0 * 900.0);
        assert!(soft < 0.01, "soft share {soft}");
        // Plain bilinear upscaling of the same mask, for comparison, is softer.
        let plain = crate::imaging::resize::gray(&GrayImage::from_raw(320, 320, p.iter().map(|v| (v * 255.0) as u8).collect()).unwrap(), 1200, 900);
        let plain_soft = plain.pixels().filter(|v| v[0] > 20 && v[0] < 235).count() as f32 / (1200.0 * 900.0);
        assert!(soft < plain_soft / 2.0, "{soft} vs plain {plain_soft}");
    }

    #[test]
    fn empty_and_full_masks_stay_put() {
        let img = RgbaImage::from_pixel(300, 200, image::Rgba([120, 130, 140, 255]));
        let empty = guided_upsample(&img, &vec![0.0; 32 * 32], 32, 32);
        assert!(empty.pixels().all(|p| p[0] == 0));
        let full = guided_upsample(&img, &vec![1.0; 32 * 32], 32, 32);
        assert!(full.pixels().all(|p| p[0] == 255));
        let edge = Edge { feather: 12.0, shift: -6.0, spill: true };
        assert!(finish(&empty, &edge, &[], 1.0).pixels().all(|p| p[0] == 0));
        assert!(finish(&full, &edge, &[], 1.0).pixels().all(|p| p[0] == 255), "shrinking a full mask keeps it full (edges clamp)");
        assert!(finish(&empty, &Edge { shift: 8.0, ..edge }, &[], 1.0).pixels().all(|p| p[0] == 0));
        // Composition: an empty mask leaves nothing at all (RGB zeroed too).
        let c = compose(&img, &empty, true, None);
        assert!(c.pixels().all(|p| p.0 == [0, 0, 0, 0]));
        let c = compose(&img, &full, true, None);
        assert!(c.pixels().all(|p| p.0 == [120, 130, 140, 255]));
        // Confidence: nothing found is low.
        assert!(confidence(&vec![0.01; 100]).low());
        assert!(confidence(&[]).low());
    }

    #[test]
    fn shift_grows_and_shrinks_by_the_radius() {
        let mut m = GrayImage::new(50, 50);
        for y in 20..30 {
            for x in 20..30 {
                m.put_pixel(x, y, image::Luma([255]));
            }
        }
        let grown = morph(&m, 3, true);
        assert_eq!(grown.pixels().filter(|p| p[0] == 255).count(), 16 * 16);
        let shrunk = morph(&m, 2, false);
        assert_eq!(shrunk.pixels().filter(|p| p[0] == 255).count(), 6 * 6);
        assert_eq!(morph(&m, 0, true), m);
    }

    #[test]
    fn feather_softens_without_moving_the_edge() {
        let (_, truth) = disc(200, 200, [0; 3], [0; 3]);
        let f = finish(&truth, &Edge { feather: 10.0, ..Edge::default() }, &[], 1.0);
        let mid = f.get_pixel(100, 100)[0];
        assert_eq!(mid, 255);
        assert_eq!(f.get_pixel(2, 2)[0], 0);
        assert!(f.pixels().filter(|p| p[0] > 10 && p[0] < 245).count() > 500);
        assert!(iou(&f, &truth) > 0.95);
    }

    #[test]
    fn brushes_restore_and_erase_with_hardness() {
        let mut m = GrayImage::new(100, 100);
        let restore = Stroke { brush: Brush::Restore, points: vec![(20.0, 50.0), (80.0, 50.0)], radius: 10.0, hardness: 1.0 };
        apply_strokes(&mut m, &[restore.clone()], 1.0);
        assert_eq!(m.get_pixel(50, 50)[0], 255);
        assert_eq!(m.get_pixel(50, 58)[0], 255);
        assert_eq!(m.get_pixel(50, 62)[0], 0);
        // Soft brush: full in the middle, fading out.
        let mut s = GrayImage::new(100, 100);
        apply_strokes(&mut s, &[Stroke { hardness: 0.0, ..restore.clone() }], 1.0);
        let (c, e) = (s.get_pixel(50, 50)[0], s.get_pixel(50, 57)[0]);
        assert!(c > 240 && e > 0 && e < 128, "{c} {e}");
        // Erase over it, at half scale (a preview proxy): points scale with it.
        let mut half = GrayImage::from_pixel(50, 50, image::Luma([255]));
        apply_strokes(&mut half, &[Stroke { brush: Brush::Erase, ..restore }], 0.5);
        assert_eq!(half.get_pixel(25, 25)[0], 0);
        assert_eq!(half.get_pixel(25, 5)[0], 255);
    }

    #[test]
    fn spill_removal_unmixes_edge_colors() {
        // A red subject on green: a half-transparent edge pixel is a red/green mix.
        let (mut img, truth) = disc(200, 200, [220, 30, 30], [20, 200, 20]);
        let mut mask = truth.clone();
        for (x, y, p) in img.enumerate_pixels_mut() {
            let d = ((x as f32 - 100.0).powi(2) + (y as f32 - 100.0).powi(2)).sqrt() - 66.0;
            if d.abs() < 3.0 {
                let a = (0.5 - d / 6.0).clamp(0.0, 1.0);
                *p = image::Rgba([(220.0 * a + 20.0 * (1.0 - a)) as u8, (30.0 * a + 200.0 * (1.0 - a)) as u8, (30.0 * a + 20.0 * (1.0 - a)) as u8, 255]);
                mask.put_pixel(x, y, image::Luma([(a * 255.0) as u8]));
            }
        }
        let edge_px = (100 + 66, 100);
        let with = compose(&img, &mask, true, None);
        let without = compose(&img, &mask, false, None);
        let (g_with, g_without) = (with.get_pixel(edge_px.0, edge_px.1)[1], without.get_pixel(edge_px.0, edge_px.1)[1]);
        assert!(g_with < g_without, "green fringe should drop: {g_with} vs {g_without}");
        assert!(g_with < 90, "{g_with}");
        // Backdrop: opaque everywhere.
        let bd = RgbImage::from_pixel(200, 200, image::Rgb([255, 255, 255]));
        let on = compose(&img, &mask, true, Some(&bd));
        assert!(on.pixels().all(|p| p[3] == 255));
        assert_eq!(on.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }
}
