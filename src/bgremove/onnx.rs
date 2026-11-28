//! Running a salient-object model with ONNX Runtime (the `ort` crate, MIT/Apache-2.0; ONNX
//! Runtime itself is MIT). CPU by default with every core but one; with the `coreml` feature
//! the CoreML provider is tried first and the CPU is used if it fails.

use super::Spec;
use anyhow::{Result, anyhow};
use image::RgbaImage;
use ort::session::Session;
use ort::value::Tensor;
use std::sync::{Mutex, OnceLock};

fn env() -> Result<&'static ort::environment::Environment> {
    static ENV: OnceLock<ort::environment::Environment> = OnceLock::new();
    if let Some(e) = ENV.get() {
        return Ok(e);
    }
    let e = ort::init().with_name("clippy").build().map_err(|e| anyhow!("Could not start ONNX Runtime: {e}"))?;
    Ok(ENV.get_or_init(|| e))
}

/// The loaded session (one model at a time; loading BiRefNet takes a moment).
static SESSION: Mutex<Option<(&'static str, Session)>> = Mutex::new(None);

fn build(path: &std::path::Path, accelerate: bool) -> Result<Session> {
    let mut b = Session::builder(env()?).map_err(|e| anyhow!("{e}"))?;
    // ONNX Runtime's default device policy registers CoreML on macOS (and compiling a large
    // model for the Neural Engine can take minutes): the CPU unless asked otherwise.
    b = b.with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU).map_err(|e| anyhow!("{e}"))?;
    b = b.with_intra_threads(crate::imaging::batch_threads()).map_err(|e| anyhow!("{e}"))?;
    #[cfg(feature = "coreml")]
    if accelerate {
        // GPU and CPU only: the Neural Engine compile is the slow part.
        let ep = ort::ep::CoreML::default().with_compute_units(ort::ep::coreml::ComputeUnits::CPUAndGPU).build();
        b = b.with_execution_providers([ep]).map_err(|e| anyhow!("{e}"))?;
    }
    let _ = accelerate;
    b.commit_from_file(path).map_err(|e| anyhow!("Could not load the model: {e}"))
}

/// Normalized NCHW input for `spec`.
fn input(img: &RgbaImage, spec: &Spec) -> Vec<f32> {
    let n = spec.input as usize;
    let small = crate::imaging::resize::rgba(img, spec.input, spec.input);
    let mut t = vec![0f32; 3 * n * n];
    for (i, p) in small.as_raw().chunks_exact(4).enumerate() {
        // Transparent areas count as black (they're removed anyway).
        let a = p[3] as f32 / 255.0;
        for c in 0..3 {
            t[c * n * n + i] = (p[c] as f32 / 255.0 * a - spec.mean[c]) / spec.std[c];
        }
    }
    t
}

/// The model's soft mask (`spec.input`² values in 0..1, after its sigmoid).
pub fn predict(img: &RgbaImage, spec: &Spec) -> Result<Vec<f32>> {
    let model = spec.model;
    if !model.installed() {
        return Err(anyhow!("Download the {} model first", spec.label));
    }
    let n = spec.input as usize;
    let tensor = Tensor::from_array(([1usize, 3, n, n], input(img, spec))).map_err(|e| anyhow!("{e}"))?;
    let mut guard = SESSION.lock().unwrap_or_else(|p| p.into_inner());
    if guard.as_ref().map(|(id, _)| *id) != Some(model.id) {
        *guard = None;
        let s = build(&model.path(), true).or_else(|_| build(&model.path(), false))?;
        *guard = Some((model.id, s));
    }
    let run = |s: &mut Session| -> Result<Vec<f32>> {
        let out = s.run(ort::inputs![tensor.clone()]).map_err(|e| anyhow!("The model failed: {e}"))?;
        let (_, data) = out[0].try_extract_tensor::<f32>().map_err(|e| anyhow!("{e}"))?;
        Ok(data.iter().take(n * n).copied().collect())
    };
    let session = &mut guard.as_mut().expect("loaded").1;
    let mut p = match run(session) {
        Ok(p) => p,
        Err(_) if cfg!(feature = "coreml") => {
            // The accelerator gave up on this input: the CPU, from now on.
            let mut cpu = build(&model.path(), false)?;
            let p = run(&mut cpu)?;
            *guard = Some((model.id, cpu));
            p
        }
        Err(e) => return Err(e),
    };
    if spec.sigmoid {
        for v in &mut p {
            *v = 1.0 / (1.0 + (-*v).exp());
        }
    }
    Ok(p)
}

/// Drops the loaded model (after Delete, or to free memory).
pub fn unload() {
    *SESSION.lock().unwrap_or_else(|p| p.into_inner()) = None;
}
