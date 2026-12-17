//! Compiles the ScreenCaptureKit helpers next to the build and tells the app where they are:
//! the screen recorder (`helpers/capture.swift`, `CLIPPER_CAPTURE_HELPER`) and the
//! screenshot taker (`helpers/shot.swift`, `CLIPPER_SHOT_HELPER`), and the Apple Vision subject
//! masker for background removal (`helpers/vision.swift`, `CLIPPER_VISION_HELPER`). The video
//! reader (`helpers/video.m`, see `src/video.rs`) and the export renderer (`helpers/export.m`, see
//! `src/gpu.rs`) are linked into the app itself.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    compile("helpers/capture.swift", "clipper-capture", "CLIPPER_CAPTURE_HELPER");
    compile("helpers/shot.swift", "clipper-shot", "CLIPPER_SHOT_HELPER");
    compile("helpers/vision.swift", "clipper-vision", "CLIPPER_VISION_HELPER");
    link("helpers/video.m", "clippervideo", &["AVFoundation", "CoreMedia", "CoreVideo", "Foundation", "VideoToolbox"]);
    link("helpers/export.m", "clipperexport", &["AVFoundation", "CoreMedia", "CoreVideo", "Foundation", "Metal", "MetalPerformanceShaders", "VideoToolbox"]);
}

/// Compiles an Objective-C file into a static library and links it, with the frameworks it uses.
fn link(src: &str, name: &str, frameworks: &[&str]) {
    println!("cargo:rerun-if-changed={src}");
    let dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let (object, library) = (dir.join(format!("{name}.o")), dir.join(format!("lib{name}.a")));
    let run = |cmd: &mut Command, what: &str| {
        let ok = cmd.status().unwrap_or_else(|e| panic!("{what} not found ({e}); install the Xcode command line tools")).success();
        assert!(ok, "{what} failed on {src}");
    };
    run(Command::new("clang").args(["-c", "-O2", "-fobjc-arc", "-Wall", "-Werror", "-target", &target(), src, "-o"]).arg(&object), "clang");
    let _ = std::fs::remove_file(&library);
    run(Command::new("ar").arg("crs").arg(&library).arg(&object), "ar");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static={name}");
    for f in frameworks {
        println!("cargo:rustc-link-lib=framework={f}");
    }
}

fn target() -> String {
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x86_64",
        _ => "arm64",
    };
    format!("{arch}-apple-macos15.0")
}

fn compile(src: &str, name: &str, env: &str) {
    println!("cargo:rerun-if-changed={src}");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(name);
    let status = Command::new("swiftc")
        .args(["-O", "-target", &target(), src, "-o"])
        .arg(&out)
        .status()
        .expect("swiftc not found (install the Xcode command line tools)");
    assert!(status.success(), "failed to compile {src}");
    println!("cargo:rustc-env={env}={}", out.display());
}
