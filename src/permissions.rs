//! The three macOS permissions Clipper uses: what they're set to, asking for one, and the
//! System Settings page for one that was turned down.

use std::ffi::{c_char, c_int, c_void};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    Screen,
    Microphone,
    Camera,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    /// macOS hasn't asked yet (for the screen it doesn't tell "not asked" from "denied").
    NotAsked,
    Denied,
    Allowed,
}

impl Permission {
    pub const ALL: [Permission; 3] = [Permission::Screen, Permission::Microphone, Permission::Camera];

    pub fn access(self) -> Access {
        match self {
            Permission::Screen if unsafe { CGPreflightScreenCaptureAccess() } => Access::Allowed,
            Permission::Screen => Access::NotAsked,
            _ => match unsafe { av_status(self.media()) } {
                3 => Access::Allowed,
                0 => Access::NotAsked,
                // Denied, or not allowed on this Mac at all.
                _ => Access::Denied,
            },
        }
    }

    /// Shows macOS's own question. It does nothing once the person has answered it.
    pub fn ask(self) {
        match self {
            Permission::Screen => {
                unsafe { CGRequestScreenCaptureAccess() };
            }
            _ => unsafe { av_request(self.media()) },
        }
    }

    /// The page of System Settings that has its switch.
    pub fn settings_url(self) -> &'static str {
        match self {
            Permission::Screen => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
            Permission::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            Permission::Camera => "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
        }
    }

    fn media(self) -> Id {
        unsafe { if self == Permission::Camera { AVMediaTypeVideo } else { AVMediaTypeAudio } }
    }
}

// ---------- first launch ----------

/// Written once the welcome page was left.
pub(crate) fn marker() -> PathBuf {
    let home = std::env::var_os("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/Clipper/welcomed")
}

/// Whether to open on the welcome page: nothing can be recorded yet, and it wasn't seen. Dev
/// runs (any `CLIPPER_…` variable) go where they're told instead.
pub fn first_launch() -> bool {
    let dev = cfg!(debug_assertions) && std::env::vars_os().any(|(k, _)| k.to_string_lossy().starts_with("CLIPPER_"));
    !dev && !marker().exists() && Permission::Screen.access() != Access::Allowed
}

pub fn welcomed() {
    let path = marker();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, "");
}

// ---------- CoreGraphics and AVFoundation ----------

type Id = *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: Id;
    static AVMediaTypeVideo: Id;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Id;
    fn objc_msgSend();
}

#[link(name = "System")]
unsafe extern "C" {
    static _NSConcreteGlobalBlock: [*const c_void; 32];
}

unsafe fn av_status(media: Id) -> isize {
    unsafe {
        let f: extern "C" fn(Id, Id, Id) -> isize = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f(objc_getClass(c"AVCaptureDevice".as_ptr()), sel_registerName(c"authorizationStatusForMediaType:".as_ptr()), media)
    }
}

/// The completion handler AVFoundation insists on. Nothing to do in it: the page reads the
/// answer with `access`. (A block without captures, laid out as the compiler would.)
#[repr(C)]
struct Block {
    isa: *const c_void,
    flags: c_int,
    reserved: c_int,
    invoke: extern "C" fn(*const Block, bool),
    descriptor: *const BlockSize,
}
#[repr(C)]
struct BlockSize {
    reserved: usize,
    size: usize,
}
unsafe impl Sync for Block {}
extern "C" fn answered(_: *const Block, _: bool) {}
static SIZE: BlockSize = BlockSize { reserved: 0, size: size_of::<Block>() };
const BLOCK_IS_GLOBAL: c_int = 1 << 28;
static ANSWERED: Block = Block { isa: &raw const _NSConcreteGlobalBlock as *const c_void, flags: BLOCK_IS_GLOBAL, reserved: 0, invoke: answered, descriptor: &SIZE };

unsafe fn av_request(media: Id) {
    unsafe {
        let f: extern "C" fn(Id, Id, Id, *const Block) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f(objc_getClass(c"AVCaptureDevice".as_ptr()), sel_registerName(c"requestAccessForMediaType:completionHandler:".as_ptr()), media, &ANSWERED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_a_permission_never_asks() {
        // Only checks that the calls are safe to make; the answers depend on the Mac.
        for p in Permission::ALL {
            let a = p.access();
            assert!(p != Permission::Screen || a != Access::Denied);
            assert!(p.settings_url().contains("Privacy_"));
        }
    }
}
