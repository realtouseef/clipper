//! Still-image work shared by the screenshot editor's Export, the Image tools screen (Compress,
//! Convert, Remove background) and PDF merge: decoding (EXIF orientation, color profiles to sRGB, HEIC
//! through ImageIO), one encoder per format, PNG optimization, PDF, resizing. Pure and unit
//! tested; no UI.

pub mod codec;
pub mod compress;
pub mod convert;
pub mod decode;
pub mod exif;
pub mod icc;
pub mod imageio;
pub mod pdf;
pub mod resize;

pub use codec::has_alpha;

/// The error text of a job the user cancelled.
pub const CANCELLED: &str = "Cancelled";

/// Worker threads for batches: every core but one, so the UI stays responsive.
pub fn batch_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).saturating_sub(1).max(1)
}
