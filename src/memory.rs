//! Giving memory back while Clipper only lives in the menu bar.
//!
//! Closing the main window hides it. `release_memory` then drops whatever is a copy of something
//! on disk and that nobody sees (an open recording's pictures, thumbnails out of view, background
//! pictures), on the GPU too. An open recording's pictures are read again as the window comes
//! back, before it shows. The edit itself, and everything else that exists only in memory, is
//! never touched.

use crate::{Clipper, audio, backgrounds, reel};
use gpui_kit::{Context, Window};
use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::time::Duration;

/// How long opening the window waits for an open recording's picture. (It takes a few hundredths
/// of a second; past this, it appears when it's ready.)
pub const PATIENCE: Duration = Duration::from_millis(400);

/// Clipper's allocator: the system's, except that a large block (a frame, a picture, sound) gets
/// memory pages of its own, which go back to the system the moment it's freed. macOS's malloc
/// keeps freed blocks of that size for reuse, and they count as Clipper's memory: after a few
/// recordings that was over a GB, in use by nothing. (`malloc_zone_pressure_relief` is meant to
/// return them; on macOS 27 it returns none.)
pub struct Pages;

/// From this size on. The smallest pictures worth it are the Library's thumbnails (about 500 KB).
const LARGE: usize = 256 << 10;
/// Nothing asks for more than a page's alignment; if something does, malloc handles it.
const MAX_ALIGN: usize = 4096;

impl Pages {
    fn large(layout: &Layout) -> bool {
        layout.size() >= LARGE && layout.align() <= MAX_ALIGN
    }

    /// New pages, all zero. Null when there's no memory, as an allocator should.
    fn map(size: usize) -> *mut u8 {
        // Private, anonymous, readable and writable. With no file, the last-but-one argument
        // names the memory: "App-Specific Tag 1" in `footprint`.
        let p = unsafe { mmap(std::ptr::null_mut(), size, 0x1 | 0x2, 0x0002 | 0x1000, 240 << 24, 0) };
        if p as isize == -1 { std::ptr::null_mut() } else { p.cast() }
    }
}

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
}

// A block is in pages or in malloc by its layout alone, which the caller gives back unchanged.
unsafe impl GlobalAlloc for Pages {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if Self::large(&layout) { Self::map(layout.size()) } else { unsafe { System.alloc(layout) } }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if Self::large(&layout) { Self::map(layout.size()) } else { unsafe { System.alloc_zeroed(layout) } }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        if Self::large(&layout) {
            unsafe { munmap(p.cast(), layout.size()) };
        } else {
            unsafe { System.dealloc(p, layout) }
        }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let Ok(new) = Layout::from_size_align(size, layout.align()) else { return std::ptr::null_mut() };
        if !Self::large(&layout) && !Self::large(&new) {
            return unsafe { System.realloc(p, layout, size) };
        }
        unsafe {
            let q = self.alloc(new);
            if !q.is_null() {
                std::ptr::copy_nonoverlapping(p, q, layout.size().min(size));
                self.dealloc(p, layout);
            }
            q
        }
    }
}

/// The app's memory footprint in bytes: what Activity Monitor shows as Memory.
#[cfg(any(test, feature = "snapshot"))]
fn footprint() -> u64 {
    // rusage_info_v2: a uuid, then u64 fields; ri_phys_footprint is the eighth.
    #[repr(C)]
    struct Usage {
        uuid: [u8; 16],
        fields: [u64; 32],
    }
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, out: *mut Usage) -> i32;
    }
    let mut u = Usage { uuid: [0; 16], fields: [0; 32] };
    unsafe { proc_pid_rusage(std::process::id() as i32, 2, &mut u) };
    u.fields[7]
}

impl Clipper {
    /// The main window closed: lets go of everything that can be read back. Playback pauses.
    pub(crate) fn release_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.playing = false;
        self.player = audio::Player::default();
        if let Some(reel) = &self.reel {
            self.stale_images.extend(reel.rest());
        }
        self.free_stale(window);
        self.library.update(cx, |l, _| l.release(window));
        self.tools.update(cx, |t, _| t.free_stale(window));
        backgrounds::render::forget_images();
    }

    /// The main window is about to come back: reads the open recording's picture again.
    /// `picture_ready` tells when it's there.
    pub(crate) fn restore_memory(&mut self) {
        if let Some(reel) = &self.reel {
            reel.want(self.playhead, reel::Around::Still);
        }
    }

    /// Whether the exact picture at the playhead is there, at any size.
    #[cfg(feature = "snapshot")]
    fn has_picture(&self) -> bool {
        self.reel.as_ref().is_some_and(|r| r.has(self.playhead))
    }

    /// Whether the picture at the playhead is there, as sharp as it gets.
    pub(crate) fn picture_ready(&self) -> bool {
        self.reel.as_ref().is_none_or(|r| r.settled(self.playhead))
    }
}

/// Dev (`--features snapshot`): `CLIPPER_MEMORY=library,open,scrub,library,hide,show` walks the
/// main window through those steps, prints the app's memory footprint after each, and quits.
/// `open` opens the recording in `CLIPPER_MEMORY_REC` (a scratch copy), `edit` and `unedit` open
/// and close the picture in `CLIPPER_MEMORY_PIC`. With `CLIPPER_MEMORY_SHOTS=<dir>` it saves the
/// window at the end of each step, and its first frame after `show`.
#[cfg(feature = "snapshot")]
pub mod walk {
    use crate::{Clipper, Stage, menubar};
    use gpui_kit::{AnyWindowHandle, App, Entity};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    pub fn start(main: AnyWindowHandle, clipper: Entity<Clipper>, cx: &mut App) {
        let Ok(steps) = std::env::var("CLIPPER_MEMORY") else { return };
        let rec = std::env::var_os("CLIPPER_MEMORY_REC").map(PathBuf::from).unwrap_or_default();
        cx.spawn(async move |cx| {
            let shots = std::env::var_os("CLIPPER_MEMORY_SHOTS").map(PathBuf::from);
            let save = |name: String, window: &mut gpui_kit::Window| {
                if let (Some(dir), Ok(img)) = (&shots, window.render_to_image()) {
                    let _ = img.save(dir.join(name));
                }
            };
            for (n, step) in std::iter::once("launch").chain(steps.split(',').map(str::trim)).enumerate() {
                let was_hidden = menubar::window_hidden();
                let _ = cx.update(|cx| match step {
                    "library" => clipper.update(cx, |c, cx| c.back_to_library(cx)),
                    "studio" => clipper.update(cx, |c, cx| c.show_studio(cx)),
                    "open" => clipper.update(cx, |c, cx| c.open_session(rec.clone(), false, cx)),
                    // The page first: it measures a sample before the export starts.
                    "export" => clipper.update(cx, |c, cx| {
                        c.open_export(cx);
                        c.start_export(cx);
                    }),
                    "edit" => crate::editor::view::open_with(std::env::var_os("CLIPPER_MEMORY_PIC").map(PathBuf::from).unwrap_or_default(), false, cx),
                    "unedit" => {
                        for w in cx.windows().into_iter().filter(|w| *w != main) {
                            let _ = w.update(cx, |_, window, _| window.remove_window());
                        }
                    }
                    "hide" => {
                        let _ = main.update(cx, |_, window, cx| crate::close_to_menu_bar(&clipper, window, cx));
                    }
                    "show" => clipper.update(cx, |c, cx| c.show_main(cx)),
                    _ => {}
                });
                if matches!(step, "play" | "idle" | "seek") {
                    super::pace::run(step, main, &clipper, cx).await;
                    continue;
                }
                // A covered window gets no frames, so draw them here, as if it were in view.
                let (begin, settle) = (Instant::now(), Duration::from_secs(if step == "scrub" { 12 } else { 4 }));
                let mut ready = begin;
                let mut first = was_hidden;
                let (mut up, mut sharp, mut most) = (None, None, 0);
                while ready.elapsed() < settle {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                    most = most.max(super::footprint());
                    let _ = cx.update(|cx| {
                        clipper.update(cx, |c, cx| {
                            if matches!(c.stage, Stage::Processing | Stage::Exporting) || c.opening.is_some() {
                                ready = Instant::now();
                            } else if step == "scrub" {
                                // Through the whole clip, the way dragging the playhead does.
                                c.playhead = c.duration() * (begin.elapsed().as_secs_f64() / 12.0).min(0.99);
                                cx.notify();
                            }
                        });
                        if step == "open" && sharp.is_none() && matches!(clipper.read(cx).stage, Stage::Review) {
                            up.get_or_insert(begin.elapsed());
                            sharp = clipper.read(cx).picture_ready().then(|| begin.elapsed());
                        }
                        if !menubar::window_hidden() {
                            for w in cx.windows() {
                                let _ = w.update(cx, |_, window, cx| {
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                    if w == main && std::mem::take(&mut first) {
                                        eprintln!("memory: back after {} ms", begin.elapsed().as_millis());
                                        save(format!("{n}-{step}-first.png"), window);
                                    }
                                });
                            }
                        }
                    });
                }
                if !menubar::window_hidden() {
                    let _ = cx.update(|cx| main.update(cx, |_, window, _| save(format!("{n}-{step}.png"), window)));
                }
                eprintln!("memory: {:>5} MB  {step}", super::footprint() >> 20);
                if step == "export" {
                    eprintln!("speed:  export took {:.1} s, and {} MB at most", ready.duration_since(begin).as_secs_f64(), most >> 20);
                }
                if let (Some(a), Some(b)) = (up, sharp) {
                    eprintln!("speed:  editor after {} ms, sharp picture after {} ms", a.as_millis(), b.as_millis());
                }
                if std::env::var_os("CLIPPER_MEMORY_PAUSE").is_some_and(|p| p == *step) {
                    cx.background_executor().timer(Duration::from_secs(20)).await;
                }
            }
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    }
}

/// Dev: the walk's steps that measure pace instead of memory. `play` plays ten seconds, `idle`
/// leaves the window alone for ten, `seek` jumps to twenty places and waits for the picture.
/// The window is drawn when the app asks for it, as on screen.
#[cfg(feature = "snapshot")]
mod pace {
    use crate::{Clipper, menubar};
    use gpui_kit::{AnyWindowHandle, AsyncApp, Entity};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// Processor seconds used so far: by the app, and by the helpers it has waited for.
    fn cpu() -> (f64, f64) {
        #[repr(C)]
        struct Usage {
            times: [i64; 4],
            rest: [i64; 14],
        }
        unsafe extern "C" {
            fn getrusage(who: i32, out: *mut Usage) -> i32;
        }
        let of = |who| {
            let mut u = Usage { times: [0; 4], rest: [0; 14] };
            unsafe { getrusage(who, &mut u) };
            (u.times[0] + u.times[2]) as f64 + ((u.times[1] & 0xffff_ffff) + (u.times[3] & 0xffff_ffff)) as f64 / 1e6
        };
        (of(0), of(-1))
    }

    pub async fn run(step: &str, main: AnyWindowHandle, clipper: &Entity<Clipper>, cx: &mut AsyncApp) {
        let dirty = Arc::new(AtomicBool::new(true));
        let flag = dirty.clone();
        let _watch = cx.update(|cx| cx.observe(clipper, move |_, _| flag.store(true, Ordering::Relaxed)));
        let draw = |cx: &mut AsyncApp, always: bool| {
            if (dirty.swap(false, Ordering::Relaxed) || always) && !menubar::window_hidden() {
                let _ = cx.update(|cx| {
                    main.update(cx, |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    })
                });
                return true;
            }
            false
        };
        if step == "seek" {
            let (mut near, mut sharp) = (Vec::new(), Vec::new());
            let mut x = 12345u64;
            for _ in 0..20 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let at = (x >> 33) as f64 / (1u64 << 31) as f64;
                let begin = Instant::now();
                let _ = cx.update(|cx| {
                    clipper.update(cx, |c, cx| {
                        c.playing = false;
                        c.playhead = c.duration() * at * 0.99;
                        cx.notify();
                    })
                });
                let mut seen = None;
                while begin.elapsed() < Duration::from_secs(5) {
                    draw(cx, true);
                    let (n, s) = cx.update(|cx| (clipper.read(cx).has_picture(), clipper.read(cx).picture_ready()));
                    if n || s {
                        seen.get_or_insert(begin.elapsed());
                    }
                    if s {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(3)).await;
                }
                near.push(seen.unwrap_or(begin.elapsed()).as_millis());
                sharp.push(begin.elapsed().as_millis());
                cx.background_executor().timer(Duration::from_millis(150)).await;
            }
            near.sort();
            sharp.sort();
            eprintln!("speed:  seek: right frame {} ms (slowest {}), sharp {} ms (slowest {})", near[10], near[19], sharp[10], sharp[19]);
            return;
        }
        if step == "play" {
            let _ = cx.update(|cx| {
                clipper.update(cx, |c, cx| {
                    c.playhead = 0.0;
                    c.playing = true;
                    cx.notify();
                })
            });
        }
        // The first second is for getting going.
        let (mut begin, mut from, mut drawn, mut missed, mut most) = (Instant::now(), cpu(), 0, 0, 0);
        let mut warm = true;
        while warm || begin.elapsed() < Duration::from_secs(10) {
            // (With the window hidden nothing is drawn: don't count our own waking up.)
            let nap = if menubar::window_hidden() { 1000 } else { 8 };
            cx.background_executor().timer(Duration::from_millis(nap)).await;
            if warm && begin.elapsed() > Duration::from_secs(1) {
                (begin, from, warm) = (Instant::now(), cpu(), false);
            }
            if draw(cx, false) && !warm {
                drawn += 1;
                missed += (step == "play" && !cx.update(|cx| clipper.read(cx).has_picture())) as u32;
            }
            most = most.max(super::footprint() >> 20);
        }
        let (took, now) = (begin.elapsed().as_secs_f64(), cpu());
        let pct = |a: f64, b: f64| (b - a) / took * 100.0;
        eprintln!("speed:  {step}: processor {:.1}% app, {:.1}% helpers; {:.0} frames a second, {missed} without their picture; at most {most} MB", pct(from.0, now.0), pct(from.1, now.1), drawn as f64 / took);
        let _ = cx.update(|cx| clipper.update(cx, |c, _| c.playing = false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_keep_what_is_in_them_as_they_grow_and_shrink() {
        // Across the border between malloc and pages, both ways.
        for (from, to) in [(LARGE / 2, LARGE * 3), (LARGE * 3, LARGE / 2), (LARGE, LARGE * 2 + 1), (LARGE * 4, LARGE)] {
            let mut v: Vec<u8> = (0..from).map(|i| (i % 251) as u8).collect();
            if to > from { v.reserve_exact(to - from) } else { v.truncate(to) }
            v.shrink_to(to);
            assert!(v.capacity() >= v.len() && v.iter().enumerate().all(|(i, b)| *b == (i % 251) as u8), "{from} to {to}");
        }
        let zeroed = vec![0u8; LARGE + 5];
        assert!(zeroed.iter().all(|b| *b == 0));
        #[repr(align(4096))]
        #[derive(Clone)]
        struct Page([u8; 4096]);
        let pages = vec![Page([7; 4096]); 100];
        assert!(pages.as_ptr() as usize % 4096 == 0 && pages[99].0[4095] == 7);
    }

    #[test]
    fn freed_frames_go_back_to_the_system() {
        // Frames of the timeline's size, made on other threads and freed here. What's counted is
        // only their own pages: other tests run in this process at the same time.
        let resident = |v: &[(usize, usize)]| {
            unsafe extern "C" {
                fn mincore(addr: *const c_void, len: usize, vec: *mut u8) -> i32;
            }
            v.iter().filter(|(p, len)| { let mut m = vec![0u8; len.div_ceil(4096)]; unsafe { mincore(*p as *const c_void, *len, m.as_mut_ptr()) == 0 && m[0] & 1 == 1 } }).count()
        };
        let size = 640 * 400 * 4;
        let frames: Vec<Vec<u8>> = std::thread::spawn(move || (0..50).map(|i| vec![i as u8 + 1; size]).collect()).join().unwrap();
        let at: Vec<(usize, usize)> = frames.iter().map(|f| (f.as_ptr() as usize, size)).collect();
        assert_eq!(resident(&at), 50);
        assert!(footprint() > (50 * size) as u64);
        drop(frames);
        // (Another test may have been given one or two of the addresses since.)
        assert!(resident(&at) < 25, "{} of 50 still there", resident(&at));
    }
}
