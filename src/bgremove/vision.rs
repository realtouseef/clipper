//! Apple Vision's subject lifting (macOS 14+) through the `clipper-vision` helper: the
//! optional system fast path, with the same output contract as the ONNX models.

use super::{Masker, Raw, refine};
use anyhow::{Result, anyhow};
use image::RgbaImage;
use std::process::Command;

fn helper() -> std::path::PathBuf {
    crate::recorder::helper("clipper-vision", env!("CLIPPER_VISION_HELPER"))
}

/// The helper is there (it was built for this OS).
pub fn available() -> bool {
    helper().exists()
}

pub struct VisionMasker;

impl Masker for VisionMasker {
    fn mask(&self, img: &RgbaImage) -> Result<Raw> {
        // Vision gets a proxy (≤2048 px): the mask is refined to full size afterwards.
        let small = crate::imaging::resize::proxy(img, 2048);
        let dir = std::env::temp_dir().join(format!("clipper-vision-{}-{}", std::process::id(), crate::recorder::stamp()));
        std::fs::create_dir_all(&dir)?;
        let (input, output) = (dir.join("in.png"), dir.join("mask.png"));
        let flat = crate::imaging::codec::flatten_rgba(&small, [0, 0, 0]);
        flat.save(&input)?;
        let out = Command::new(helper()).arg("--in").arg(&input).arg("--out").arg(&output).output().map_err(|e| anyhow!("Could not start Apple Vision: {e}"));
        let result = out.and_then(|out| {
            let stdout = String::from_utf8_lossy(&out.stdout);
            if stdout.trim() == "none" {
                // No subject: an empty mask, flagged as low confidence.
                let (w, h) = small.dimensions();
                return Ok(Raw { p: vec![0.0; (w * h) as usize], w, h, confidence: refine::confidence(&[]) });
            }
            if !out.status.success() {
                return Err(anyhow!("Apple Vision failed: {}", String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("error: ")));
            }
            let m = image::open(&output)?.to_luma8();
            let p: Vec<f32> = m.as_raw().iter().map(|v| *v as f32 / 255.0).collect();
            let confidence = refine::confidence(&p);
            Ok(Raw { p, w: m.width(), h: m.height(), confidence })
        });
        let _ = std::fs::remove_dir_all(&dir);
        result
    }
}
