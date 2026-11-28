// clipper-vision: the subject mask of a picture with Apple Vision (foreground instance
// segmentation, macOS 14+), for Clippy's background remover.
//
//   clipper-vision --in PICTURE --out MASK.png
//
// MASK.png is an 8-bit grayscale mask at the picture's size (255 = subject). stdout: "ok W H",
// or "none" (exit 2) when Vision finds no subject. stderr: "error: …" on failure.

import CoreImage
import Foundation
import ImageIO
import UniformTypeIdentifiers
import Vision

func fail(_ msg: String) -> Never {
    FileHandle.standardError.write("error: \(msg)\n".data(using: .utf8)!)
    exit(1)
}

var inPath: String?
var outPath: String?
do {
    var args = CommandLine.arguments.dropFirst().makeIterator()
    while let a = args.next() {
        switch a {
        case "--in": inPath = args.next()
        case "--out": outPath = args.next()
        default: fail("unknown argument \(a)")
        }
    }
}
guard let inPath, let outPath else { fail("usage: clipper-vision --in PICTURE --out MASK.png") }

if #available(macOS 14.0, *) {
    let handler = VNImageRequestHandler(url: URL(fileURLWithPath: inPath))
    let request = VNGenerateForegroundInstanceMaskRequest()
    do {
        try handler.perform([request])
    } catch {
        fail("Vision could not read the picture: \(error.localizedDescription)")
    }
    guard let result = request.results?.first, !result.allInstances.isEmpty else {
        print("none")
        exit(2)
    }
    let buffer: CVPixelBuffer
    do {
        buffer = try result.generateScaledMaskForImage(forInstances: result.allInstances, from: handler)
    } catch {
        fail("Vision could not make the mask: \(error.localizedDescription)")
    }
    let ci = CIImage(cvPixelBuffer: buffer)
    let context = CIContext(options: [.workingColorSpace: NSNull()])
    guard let cg = context.createCGImage(ci, from: ci.extent, format: .L8, colorSpace: CGColorSpaceCreateDeviceGray()) else {
        fail("could not convert the mask")
    }
    let url = URL(fileURLWithPath: outPath) as CFURL
    guard let dest = CGImageDestinationCreateWithURL(url, UTType.png.identifier as CFString, 1, nil) else { fail("could not write \(outPath)") }
    CGImageDestinationAddImage(dest, cg, nil)
    guard CGImageDestinationFinalize(dest) else { fail("could not write \(outPath)") }
    print("ok \(cg.width) \(cg.height)")
} else {
    fail("Apple Vision subject lifting needs macOS 14 or later")
}
