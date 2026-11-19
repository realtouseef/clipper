//! Window behavior the island needs from the OS, behind one trait: borderless, above other
//! windows, never key (keyboard focus stays with the app being recorded), hidden from screen
//! capture, click-through outside the island's shape.
//!
//! - macOS: `NSWindowSharingNone` hides it from other capture tools; Clipper's own recorder
//!   and screenshot helpers also leave out every Clipper window in their ScreenCaptureKit
//!   content filter (by process), which holds even where a system ignores the sharing type.
//!   The window's class is swapped for a subclass whose `canBecomeKeyWindow` is NO.
//! - Windows: `WDA_EXCLUDEFROMCAPTURE` display affinity, `WS_EX_NOACTIVATE`, and
//!   `WS_EX_TRANSPARENT` for click-through.

use super::layout::Rect;
use gpui_kit::Window;

pub trait IslandPlatform {
    /// One-time setup of a freshly opened window. `capturable`: skip the capture exclusion
    /// (debug builds, to screenshot the island itself).
    fn configure(&self, window: &Window, capturable: bool);
    /// Undoes `configure` where needed before the window is closed.
    fn release(&self, window: &Window);
    /// Places the window (global points, top-left origin).
    fn set_frame(&self, window: &Window, frame: Rect);
    /// Lets clicks pass through to the apps below (the transparent area around the shape).
    fn set_click_through(&self, window: &Window, through: bool);
    /// The pointer in global points.
    fn cursor(&self) -> (f64, f64);
    /// The primary mouse button is held.
    fn left_button_down(&self) -> bool;
}

pub fn platform() -> &'static dyn IslandPlatform {
    #[cfg(target_os = "macos")]
    {
        &mac::Mac
    }
    #[cfg(windows)]
    {
        &win::Win
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::{CStr, CString, c_char, c_void};

    pub struct Mac;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
        fn object_getClass(obj: *mut c_void) -> *mut c_void;
        fn object_setClass(obj: *mut c_void, cls: *mut c_void) -> *mut c_void;
        fn class_getName(cls: *mut c_void) -> *const c_char;
        fn objc_lookUpClass(name: *const c_char) -> *mut c_void;
        fn objc_allocateClassPair(superclass: *mut c_void, name: *const c_char, extra: usize) -> *mut c_void;
        fn objc_registerClassPair(cls: *mut c_void);
        fn class_getSuperclass(cls: *mut c_void) -> *mut c_void;
        fn class_addMethod(cls: *mut c_void, sel: *mut c_void, imp: *const c_void, types: *const c_char) -> bool;
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    }

    /// NSStatusWindowLevel: above app and floating windows, below menus.
    const LEVEL: isize = 25;
    /// canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary.
    const BEHAVIOR: usize = (1 << 0) | (1 << 4) | (1 << 6) | (1 << 8);

    extern "C" fn no(_: *mut c_void, _: *mut c_void) -> bool {
        false
    }

    fn ns_window(window: &Window) -> Option<*mut c_void> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else { return None };
        unsafe {
            let send_id: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let w = send_id(h.ns_view.as_ptr(), sel_registerName(c"window".as_ptr()));
            (!w.is_null()).then_some(w)
        }
    }

    /// Swaps the window's class for a subclass that can never become key or main, so a click
    /// on the island leaves keyboard focus where it was (the app being demoed).
    unsafe fn never_key(w: *mut c_void) {
        unsafe {
            let cls = object_getClass(w);
            let base = CStr::from_ptr(class_getName(cls)).to_string_lossy();
            if base.starts_with("ClipperIsland") {
                return;
            }
            let Ok(name) = CString::new(format!("ClipperIsland{base}")) else { return };
            let mut sub = objc_lookUpClass(name.as_ptr());
            if sub.is_null() {
                sub = objc_allocateClassPair(cls, name.as_ptr(), 0);
                if sub.is_null() {
                    return;
                }
                let imp = no as extern "C" fn(*mut c_void, *mut c_void) -> bool as *const c_void;
                class_addMethod(sub, sel_registerName(c"canBecomeKeyWindow".as_ptr()), imp, c"c@:".as_ptr());
                class_addMethod(sub, sel_registerName(c"canBecomeMainWindow".as_ptr()), imp, c"c@:".as_ptr());
                objc_registerClassPair(sub);
            }
            object_setClass(w, sub);
        }
    }

    impl IslandPlatform for Mac {
        fn configure(&self, window: &Window, capturable: bool) {
            let Some(w) = ns_window(window) else { return };
            unsafe {
                let send_uint: extern "C" fn(*mut c_void, *mut c_void, usize) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                let send_int: extern "C" fn(*mut c_void, *mut c_void, isize) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                let send_bool: extern "C" fn(*mut c_void, *mut c_void, bool) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                // Borderless + non-activating panel: clicks don't bring Clipper forward.
                send_uint(w, sel_registerName(c"setStyleMask:".as_ptr()), 1 << 7);
                send_bool(w, sel_registerName(c"setHasShadow:".as_ptr()), false);
                send_bool(w, sel_registerName(c"setHidesOnDeactivate:".as_ptr()), false);
                send_int(w, sel_registerName(c"setLevel:".as_ptr()), LEVEL);
                send_uint(w, sel_registerName(c"setCollectionBehavior:".as_ptr()), BEHAVIOR);
                if !capturable {
                    send_uint(w, sel_registerName(c"setSharingType:".as_ptr()), 0); // NSWindowSharingNone
                }
                never_key(w);
            }
        }

        fn release(&self, window: &Window) {
            // GPUI's window teardown expects its own class back.
            let Some(w) = ns_window(window) else { return };
            unsafe {
                let cls = object_getClass(w);
                if CStr::from_ptr(class_getName(cls)).to_string_lossy().starts_with("ClipperIsland") {
                    object_setClass(w, class_getSuperclass(cls));
                }
            }
        }

        fn set_frame(&self, window: &Window, frame: Rect) {
            let Some(w) = ns_window(window) else { return };
            #[repr(C)]
            struct NSRect {
                x: f64,
                y: f64,
                w: f64,
                h: f64,
            }
            // AppKit frames are bottom-left based, measured from the main display's bottom.
            let main_h = crate::cursor::displays().first().map_or(frame.h, |d| d.size.1);
            let rect = NSRect { x: frame.x, y: main_h - (frame.y + frame.h), w: frame.w, h: frame.h };
            unsafe {
                let send_frame: extern "C" fn(*mut c_void, *mut c_void, NSRect, bool) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                send_frame(w, sel_registerName(c"setFrame:display:".as_ptr()), rect, false);
            }
        }

        fn set_click_through(&self, window: &Window, through: bool) {
            let Some(w) = ns_window(window) else { return };
            unsafe {
                let send_bool: extern "C" fn(*mut c_void, *mut c_void, bool) = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                send_bool(w, sel_registerName(c"setIgnoresMouseEvents:".as_ptr()), through);
            }
        }

        fn cursor(&self) -> (f64, f64) {
            crate::cursor::cursor_location()
        }

        fn left_button_down(&self) -> bool {
            // kCGEventSourceStateCombinedSessionState, kCGMouseButtonLeft.
            unsafe { CGEventSourceButtonState(0, 0) }
        }
    }
}

/// Windows: not built by this macOS-only app today (the recorder and hotkeys are macOS
/// code); kept so the island's platform needs are written down against the trait.
#[cfg(windows)]
mod win {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    pub struct Win;

    type Hwnd = isize;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOPMOST: isize = 0x8;
    const WS_EX_TRANSPARENT: isize = 0x20;
    const WS_EX_TOOLWINDOW: isize = 0x80;
    const WS_EX_LAYERED: isize = 0x80000;
    const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;
    const HWND_TOPMOST: Hwnd = -1;
    const SWP_NOACTIVATE: u32 = 0x10;
    const SWP_NOMOVE_SIZE: u32 = 0x1 | 0x2;
    const VK_LBUTTON: i32 = 1;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongPtrW(h: Hwnd, i: i32) -> isize;
        fn SetWindowLongPtrW(h: Hwnd, i: i32, v: isize) -> isize;
        fn SetWindowDisplayAffinity(h: Hwnd, a: u32) -> i32;
        fn SetWindowPos(h: Hwnd, after: Hwnd, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
        fn GetDpiForWindow(h: Hwnd) -> u32;
        fn GetCursorPos(p: *mut Point) -> i32;
        fn GetAsyncKeyState(k: i32) -> i16;
    }

    fn hwnd(window: &Window) -> Option<Hwnd> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }

    fn scale(h: Hwnd) -> f64 {
        unsafe { GetDpiForWindow(h).max(96) as f64 / 96.0 }
    }

    impl IslandPlatform for Win {
        fn configure(&self, window: &Window, capturable: bool) {
            let Some(h) = hwnd(window) else { return };
            unsafe {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED);
                if !capturable {
                    SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
                }
                SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE_SIZE);
            }
        }

        fn release(&self, _: &Window) {}

        fn set_frame(&self, window: &Window, f: Rect) {
            let Some(h) = hwnd(window) else { return };
            let s = scale(h);
            let r = |v: f64| (v * s).round() as i32;
            unsafe {
                SetWindowPos(h, HWND_TOPMOST, r(f.x), r(f.y), r(f.w), r(f.h), SWP_NOACTIVATE);
            }
        }

        fn set_click_through(&self, window: &Window, through: bool) {
            let Some(h) = hwnd(window) else { return };
            unsafe {
                let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
                let next = if through { ex | WS_EX_TRANSPARENT } else { ex & !WS_EX_TRANSPARENT };
                if next != ex {
                    SetWindowLongPtrW(h, GWL_EXSTYLE, next);
                }
            }
        }

        fn cursor(&self) -> (f64, f64) {
            let mut p = Point { x: 0, y: 0 };
            unsafe { GetCursorPos(&mut p) };
            (p.x as f64, p.y as f64)
        }

        fn left_button_down(&self) -> bool {
            unsafe { GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000 != 0 }
        }
    }
}
