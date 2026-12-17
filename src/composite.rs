//! Builds the ffmpeg video graph for the styled canvas, matching `canvas_preview` exactly. Exports
//! are drawn by the graphics chip (`gpu`); this is for when that can't be, and what it's held
//! against in the tests.
//! Bottom to top: backdrop+shadow → cropped screen (with the cursor) at the screen rect →
//! split webcam region → rounded-corner overlay → floating webcam (frame sprite + masked video).

use crate::camera::CameraPath;
use crate::canvas_preview::px_per_pt;
use crate::layout::{Layout, Rect};
use crate::recorder::{FPS, Recording};
use crate::style::{self, Style};
use anyhow::{Context as _, Result};
use std::fmt::Write as _;
use std::path::PathBuf;

/// Inputs and graph for one export. Stills are looped inputs 1.. (in order), then `videos`
/// as plain inputs; the `-filter_complex` graph reads `[0:v]` (the raw recording) and those,
/// and ends in `[v]`.
pub struct Composite {
    pub stills: Vec<PathBuf>,
    /// The first still is a video (an animated background), not a looped image.
    pub bg_video: bool,
    pub videos: Vec<PathBuf>,
    /// Caption image sequence (an ffconcat list), added as the last input.
    pub captions: Option<PathBuf>,
    /// Click ripple image sequence (an ffconcat list), added after the captions.
    pub ripples: Option<PathBuf>,
    pub filter: String,
}

/// `values[a]` plus a step at each later change in `a..b` (half a frame before it), as an
/// ffmpeg expression of `t` for frames at `rate` per second. Long sums go in groups: ffmpeg
/// nests every term in the one before and gives up at 100, which a cursor that keeps moving
/// reaches at 60 fps.
fn steps(values: &[i64], a: usize, b: usize, rate: f64) -> String {
    const GROUP: usize = 40;
    let mut terms = Vec::new();
    let mut prev = values[a];
    for (i, &v) in values.iter().enumerate().take(b).skip(a + 1) {
        if v != prev {
            terms.push(format!("{:+}*gte(t,{:.5})", v - prev, (i as f64 - 0.5) / rate));
            prev = v;
        }
    }
    let sum = if terms.len() <= GROUP { terms.concat() } else { terms.chunks(GROUP).map(|g| format!("+({})", g.concat())).collect() };
    format!("{}{sum}", values[a])
}

/// Per-frame values (one per frame at `rate`) as sendcmd commands that can't land on the
/// wrong frame. sendcmd applies a command as soon as a frame at or after its time passes
/// it, while the filter it drives may still hold a few earlier frames: those then took the
/// later value (the cursor moved in 3-frame steps, a frame ahead of the video). So each
/// command is an expression of `t` that covers a window from a second before its time to a
/// second past the next command: early or not, every frame gets its own value. Returns the
/// expression for the start (the filter's initial option) and `(time, expression)` for each
/// later window, one per second.
fn windows(values: &[i64], rate: f64) -> (String, Vec<(f64, String)>) {
    if values.is_empty() {
        return ("0".into(), Vec::new());
    }
    let n = values.len();
    let w = (rate.round() as usize).max(1);
    let first = steps(values, 0, (2 * w).min(n), rate);
    let later = (w..n).step_by(w).map(|k| (k as f64 / rate, steps(values, k - w, (k + 2 * w).min(n), rate))).collect();
    (first, later)
}

/// Writes a sendcmd file that sets each `(target option, per-frame values)` through
/// `windows`, `wrap` around each expression (`{}` is the expression). Returns the initial
/// expressions, in order, already wrapped.
fn write_windows(path: &std::path::Path, targets: &[(&str, &[i64], &str)], rate: f64, extra: &str) -> Result<Vec<String>> {
    let per: Vec<(String, Vec<(f64, String)>)> = targets.iter().map(|(_, v, _)| windows(v, rate)).collect();
    let mut cmd = String::from(extra);
    let count = per.iter().map(|(_, l)| l.len()).max().unwrap_or(0);
    for k in 0..count {
        let Some(t) = per.iter().find_map(|(_, l)| l.get(k).map(|(t, _)| *t)) else { continue };
        let parts: Vec<String> = targets
            .iter()
            .zip(&per)
            .filter_map(|((target, _, wrap), (_, l))| l.get(k).map(|(_, e)| format!("{target} '{}'", wrap.replace("{}", e))))
            .collect();
        let _ = writeln!(cmd, "{t:.4} {};", parts.join(", "));
    }
    let initial: Vec<String> = targets.iter().zip(&per).map(|((_, _, wrap), (first, _))| wrap.replace("{}", first)).collect();
    // A clip within the first window has no later command, and sendcmd refuses an empty
    // file: restate the start.
    if cmd.is_empty() {
        let parts: Vec<String> = targets.iter().zip(&initial).map(|((target, ..), e)| format!("{target} '{e}'")).collect();
        let _ = writeln!(cmd, "0.0000 {};", parts.join(", "));
    }
    std::fs::write(path, cmd)?;
    Ok(initial)
}

/// A picture's RGB as the recording's own colors: BT.709, which is also what the export says it is.
/// (Left to itself ffmpeg uses BT.601, and the background came out a little off.)
const COLORS: &str = "scale=out_color_matrix=bt709:out_range=tv,format=yuva444p";

/// Labels a recorded video's frames BT.709, or turns them into it. One without a label is BT.709
/// already: that's how players show a video this size.
fn recorded(path: &std::path::Path) -> &'static str {
    let bt601 = crate::video::Movie::read(path).and_then(|m| crate::video::Frames::open(path, m.start)).is_some_and(|f| f.bt601());
    if bt601 { "scale=out_color_matrix=bt709:out_range=tv," } else { "setparams=colorspace=bt709:range=tv," }
}

/// Frames a repeated still lasts: the clip's, exactly as many as `-t duration` gave (the
/// floating webcam's mask sets that layer's length, so a longer still lengthened the video).
fn still_frames(duration: f64, fps: u32) -> usize {
    ((duration * fps as f64 - 1e-6).ceil() as usize).max(1)
}

/// The click ripples of a render: the ring's pictures, one per output frame of its life, and
/// where and when each one shows (one at a time: the next click ends the one before).
pub struct Ripples {
    pub frames: Vec<image::RgbaImage>,
    pub shows: Vec<Ripple>,
}

pub struct Ripple {
    pub from: f64,
    pub until: f64,
    /// Top left corner, video px.
    pub at: (i64, i64),
}

/// `None` when there's nothing to draw.
pub fn ripples(rec: &Recording, style: &Style, fps: u32, cut: Option<&crate::editing::Cut>) -> Option<Ripples> {
    let cs = style.click;
    // Each click with the time its ripple must be gone by (the next cut, when edited).
    let all: Vec<(crate::clicks::Click, f64)> = match cut {
        Some(c) => c.clicks.clone(),
        None => crate::clicks::clicks(&rec.samples).into_iter().map(|c| (c, f64::INFINITY)).collect(),
    };
    let (clicks, ends): (Vec<_>, Vec<f64>) = all
        .into_iter()
        .filter(|(c, _)| c.x >= 0.0 && c.y >= 0.0 && c.x < rec.width as f64 && c.y < rec.height as f64)
        .unzip();
    if !cs.enabled || clicks.is_empty() {
        return None;
    }
    let diameter = cs.size * rec.px_per_pt as f32;
    let n = ((cs.duration * fps as f64).ceil() as usize).max(1);
    let frames: Vec<_> = (0..n).map(|k| crate::clicks::sprite(cs.color, diameter, k as f32 / n as f32)).collect();
    let half = frames[0].width() as f64 / 2.0;
    let (mut shows, mut t) = (Vec::new(), 0.0f64);
    for (i, c) in clicks.iter().enumerate() {
        let from = c.t.max(t);
        let until = (c.t + cs.duration).min(ends[i]).min(clicks.get(i + 1).map_or(f64::INFINITY, |n| n.t)).min(rec.duration);
        if until > from {
            shows.push(Ripple { from, until, at: ((c.x - half).round() as i64, (c.y - half).round() as i64) });
            t = until;
        }
    }
    Some(Ripples { frames, shows })
}

/// Where the cursor's picture goes on the screen on each output frame (video px), from the 120 Hz
/// cursor track (smoother than the video). `None` while the cursor is outside the recorded area
/// (e.g. outside a region). `hot` is the arrow's tip in its picture.
pub fn cursor_track(rec: &Recording, hot: f64, fps: u32) -> Vec<Option<(i64, i64)>> {
    let n = ((rec.duration * fps as f64).ceil() as usize).max(1);
    (0..n)
        .map(|i| {
            crate::camera::cursor_at(&rec.samples, i as f64 / fps as f64)
                .filter(|&(x, y)| x >= 0.0 && y >= 0.0 && x < rec.width as f64 && y < rec.height as f64)
                .map(|(x, y)| ((x - hot).round() as i64, (y - hot).round() as i64))
        })
        .collect()
}

/// Writes the click ripples as a timed image sequence (ffconcat list) plus a sendcmd file
/// that moves the overlay to each click. Returns the list path and the overlay's initial x and y.
fn ripple_sequence(rec: &Recording, style: &Style, fps: u32, cut: Option<&crate::editing::Cut>) -> Result<Option<(PathBuf, (String, String))>> {
    let Some(Ripples { frames, shows }) = ripples(rec, style, fps, cut) else { return Ok(None) };
    let dir = rec.dir.join("ripples");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let mut files = Vec::with_capacity(frames.len());
    for (k, img) in frames.iter().enumerate() {
        let p = dir.join(format!("r{k:03}.png"));
        img.save(&p)?;
        files.push(p);
    }
    let blank = dir.join("blank.png");
    image::RgbaImage::new(frames[0].width(), frames[0].height()).save(&blank)?;
    let mut list = String::from("ffconcat version 1.0\n");
    let mut push = |f: &PathBuf, d: f64| {
        if d > 0.0005 {
            let _ = write!(list, "file '{}'\nduration {d:.4}\n", f.display());
        }
    };
    let mut t = 0.0;
    for r in &shows {
        push(&blank, r.from - t);
        let mut at = r.from;
        for f in &files {
            if at >= r.until {
                break;
            }
            let d = (1.0 / fps as f64).min(r.until - at);
            push(f, d);
            at += d;
        }
        t = r.until;
    }
    push(&blank, (rec.duration - t).max(0.04));
    let _ = writeln!(list, "file '{}'", blank.display());
    let path = rec.dir.join("ripples.txt");
    std::fs::write(&path, list)?;
    // The overlay's position on every output frame: the latest ripple started by then.
    let n = ((rec.duration * fps as f64).ceil() as usize).max(1);
    let (mut xs, mut ys) = (vec![-10_000i64; n], vec![-10_000i64; n]);
    let mut m = 0;
    let mut at = (-10_000, -10_000);
    for i in 0..n {
        while m < shows.len() && shows[m].from <= i as f64 / fps as f64 + 1e-9 {
            at = shows[m].at;
            m += 1;
        }
        (xs[i], ys[i]) = at;
    }
    let init = write_windows(&rec.dir.join("ripple.cmd"), &[("overlay@rip x", &xs, "{}"), ("overlay@rip y", &ys, "{}")], fps as f64, "")?;
    Ok(Some((path, (init[0].clone(), init[1].clone()))))
}

/// Renders an animated background for every output frame (timeline time `i / fps`) at low
/// resolution into a lossless-ish video; the compositor upscales it.
fn write_background_video(a: &crate::backgrounds::Animated, canvas: (u32, u32), fps: u32, duration: f64, out: &std::path::Path) -> Result<()> {
    use std::io::Write as _;
    let (w, h) = crate::backgrounds::render::low_size(canvas.0, canvas.1);
    let n = ((duration * fps as f64).ceil() as usize).max(1) + 1;
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24"])
        .args(["-s", &format!("{w}x{h}"), "-r", &fps.to_string(), "-i", "-"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "6", "-pix_fmt", "yuv444p"])
        .arg(out)
        .stdin(std::process::Stdio::piped());
    let child = crate::children::spawn(&mut cmd, Some(out)).context("Could not start ffmpeg for the background")?;
    let mut stdin = child.stdin().unwrap();
    for i in 0..n {
        let frame = crate::backgrounds::render::animated_frame(a, w, h, i as f64 / fps as f64);
        stdin.write_all(frame.as_raw())?;
    }
    drop(stdin);
    let status = child.wait()?;
    anyhow::ensure!(status.success(), "Could not render the animated background");
    Ok(())
}

/// Writes the stills and sendcmd files into `rec.dir` (ffmpeg must run with `rec.dir` as
/// its working directory) and returns the graph. `layout` gives the canvas and webcam
/// placement; `mirror` flips the webcam; `fps` is the output frame rate; `redactions` hide
/// parts of the screen (under the cursor, which stays visible).
#[allow(clippy::too_many_arguments)]
pub fn build(
    rec: &Recording,
    path: &CameraPath,
    style: &Style,
    layout: &Layout,
    mirror: bool,
    fps: u32,
    captions: Option<(&crate::captions::Captions, &crate::captions::render::CaptionStyle)>,
    cut: Option<&crate::editing::Cut>,
    redactions: &[crate::redact::Placed],
    limit: Option<f64>,
) -> Result<Composite> {
    let edit = cut.map(|c| &c.edit);
    let webcam = rec.webcam.as_ref();
    let frame = layout.frame(style, webcam.is_some());
    let Rect { x: px0, y: py0, w: iw, h: ih } = frame.screen;

    let backdrop = style::render_backdrop(style, &frame, 1.0);
    // The cursor is drawn onto the screen recording before the camera crop, so it zooms
    // with the content. Sized in video pixels.
    let cursor = style::render_cursor(px_per_pt(rec) * style.cursor_scale);

    let save = |name: &str, img: image::DynamicImage| -> Result<PathBuf> {
        let p = rec.dir.join(name);
        img.save(&p).with_context(|| format!("Could not write {}", p.display()))?;
        Ok(p)
    };
    // An animated background is a video of its own (inputs 1, with the grain and shadow
    // overlay as inputs 4 and 5, and the corner mask as input 2); a static one an image.
    let animated = match &style.bg {
        crate::backgrounds::Background::Animated(a) if !a.frozen => Some(a.clone()),
        _ => None,
    };
    let mut stills = match &animated {
        Some(a) => {
            let video = rec.dir.join("canvas-bg.mp4");
            // Only as long as what's rendered (a size estimate renders a few seconds).
            write_background_video(a, frame.canvas, fps, limit.map_or(rec.duration, |l| l.min(rec.duration)), &video)?;
            let mask = image::GrayImage::from_fn(backdrop.corners.width(), backdrop.corners.height(), |x, y| image::Luma([backdrop.corners.get_pixel(x, y)[3]]));
            let (cw, ch) = frame.canvas;
            vec![
                video,
                save("canvas-corner-mask.png", mask.into())?,
                save("canvas-cursor.png", cursor.image.into())?,
                save("canvas-grain.png", crate::backgrounds::render::grain_layer(cw, ch, a.grain).into())?,
                save("canvas-overlay.png", backdrop.overlay.into())?,
            ]
        }
        None => vec![
            save("canvas-bg.png", image::DynamicImage::ImageRgba8(backdrop.bg).to_rgb8().into())?,
            save("canvas-corners.png", backdrop.corners.into())?,
            save("canvas-cursor.png", cursor.image.into())?,
        ],
    };
    let mut videos = Vec::new();

    // Camera crop per source frame (the camera path runs at the recording's FPS). The crop
    // size changes while zoomed (a command when it does; the scale after it keeps the output
    // size fixed). The position follows the rect's center per frame (`write_windows`), so a
    // frame never takes a later frame's pan, and a size that lands a frame early still stays
    // centered where that frame's camera is.
    // Sizes are sent half a frame early: at the frame's own time, rounding to 4 decimals put
    // every third command just after its frame (2.7667 > 83/30), a frame late.
    let mut sizes = String::new();
    let mut last = None;
    for (i, &(_, _, w, h)) in path.frames.iter().enumerate() {
        if last != Some((w, h)) {
            last = Some((w, h));
            let _ = writeln!(sizes, "{:.4} crop@c w {w}, crop@c h {h};", ((i as f64 - 0.5) / FPS as f64).max(0.0));
        }
    }
    let cx2: Vec<i64> = path.frames.iter().map(|&(x, _, w, _)| 2 * x as i64 + w as i64).collect();
    let cy2: Vec<i64> = path.frames.iter().map(|&(_, y, _, h)| 2 * y as i64 + h as i64).collect();
    let crop_xy = write_windows(&rec.dir.join("camera.cmd"), &[("crop@c x", &cx2, "({}-ow)/2"), ("crop@c y", &cy2, "({}-oh)/2")], FPS as f64, &sizes)?;

    let (cur_x, cur_y): (Vec<i64>, Vec<i64>) = cursor_track(rec, cursor.hotspot as f64, fps).into_iter().map(|p| p.unwrap_or((-10_000, -10_000))).unzip();
    let cur = write_windows(&rec.dir.join("cursor.cmd"), &[("overlay@cur x", &cur_x, "{}"), ("overlay@cur y", &cur_y, "{}")], fps as f64, "")?;
    let (fx, fy) = (&cur[0], &cur[1]);

    let (_, _, w0, h0) = path.frames.first().copied().unwrap_or((0, 0, path.crop_w, path.crop_h));
    let (cx0, cy0) = (&crop_xy[0], &crop_xy[1]);
    // Click ripples go on the screen video right after the cursor (above it), before the crop.
    let ripples = ripple_sequence(rec, style, fps, cut)?;
    let ripple_chain = match &ripples {
        Some((_, (rx, ry))) => format!(
            ",sendcmd=f=ripple.cmd[curd];[@RIP@:v]fps={fps},{COLORS}[ripv];\
             [curd][ripv]overlay@rip=x='{rx}':y='{ry}':eof_action=pass:format=auto"
        ),
        None => String::new(),
    };
    // The raw screen, cut to the edit's kept runs (just rebased to 0 when unedited).
    let screen_in = crate::editing::filter::trimmed("0:v", edit, "s");
    // Blur boxes go on the screen itself, before the cursor and the camera crop, so they
    // zoom with the content they cover.
    let redact = crate::redact::filter_chain(redactions);
    let screen_colors = recorded(&rec.raw);
    let mut filter = format!(
        "{screen_in}{screen_colors}fps={fps}{redact},sendcmd=f=cursor.cmd[src];\
         [src][3:v]overlay@cur=x='{fx}':y='{fy}':shortest=1{ripple_chain},\
         sendcmd=f=camera.cmd,crop@c=w={w0}:h={h0}:x='{cx0}':y='{cy0}',\
         scale={iw}:{ih}:flags=lanczos,setsar=1[cam];\
         @BG@\
         [bg][cam]overlay=x={px0}:y={py0}:shortest=1[a]",
    );
    let (canvas_w, canvas_h) = frame.canvas;
    let bg_chain = if animated.is_some() {
        // Upscale the low-res frames bilinearly, grain after, then the shadow; the corners
        // are the same background through the corner mask.
        format!(
            "[1:v]setpts=PTS-STARTPTS,fps={fps},scale={canvas_w}:{canvas_h}:flags=bilinear:out_color_matrix=bt709:out_range=tv,format=yuva444p[bga];\
             [bga][4:v]overlay=format=auto:shortest=1[bgg];[bgg]split[bgc][bgs];\
             [bgs][5:v]overlay=format=auto:shortest=1,format=yuv444p[bg];\
             [2:v]format=gray[cmask];[bgc][cmask]alphamerge[corn];"
        )
    } else {
        // Converted once, then repeated (re-decoding the picture every frame held many
        // full-size frames in flight).
        format!("[1:v]scale=out_color_matrix=bt709:out_range=tv,format=yuv444p,loop=loop={}:size=1,setpts=N/({fps}*TB)[bg];", still_frames(rec.duration, fps) - 1)
    };
    filter = filter.replace("@BG@", &bg_chain);

    // Webcam: matched to output frames by timestamp (the fps filter duplicates or drops
    // frames), filling its rect, shown only while it has real frames.
    let cam_layer = webcam.zip(frame.cam);
    let mut top = "a".to_string();
    let mut cam_in = None;
    if let Some((track, cf)) = cam_layer {
        let r = cf.inner();
        let flip = if mirror { ",hflip" } else { "" };
        let enable = track.enable_expr(rec.duration).map(|e| format!(":enable='{e}'")).unwrap_or_default();
        let idx = 1 + stills.len() + if cf.floating { 2 } else { 0 };
        let cam_src = crate::editing::filter::trimmed(&format!("{idx}:v"), edit, "w");
        let _ = write!(filter, ";{cam_src}{}fps={fps}{flip}", recorded(&track.path));
        let (cw, ch, cx, cy) = cf.crop((track.width, track.height));
        let _ = write!(filter, ",crop={cw}:{ch}:{cx}:{cy},scale={}:{}:flags=lanczos,setsar=1", r.w, r.h);
        if cf.floating {
            filter.push_str(",format=yuva444p[wc]");
        } else {
            let _ = write!(filter, "[wc];[a][wc]overlay=x={}:y={}{enable}[aw]", r.x, r.y);
            top = "aw".into();
        }
        cam_in = Some((track.path.clone(), cf, enable, idx));
    }
    let corners_in = if animated.is_some() { "[corn]" } else { "[2:v]" };
    let _ = write!(filter, ";[{top}]{corners_in}overlay=0:0:shortest=1[b]");
    let mut top = "b".to_string();
    // Captions: above the screen and cursor, below a floating webcam. The input index is
    // known once every still and video is in (filled in at the end).
    let caption_seq = match captions {
        Some((caps, style)) => crate::captions::render::export_frames(caps, style, &frame, rec.duration, &rec.dir)?,
        None => None,
    };
    if let Some((_, area)) = &caption_seq {
        let _ = write!(
            filter,
            ";[@CAP@:v]fps={fps},{COLORS}[capv];[b][capv]overlay=x={}:y={}:eof_action=pass:format=auto[bk]",
            area.x, area.y
        );
        top = "bk".into();
    }
    if let Some((video, cf, enable, idx)) = cam_in {
        if cf.floating {
            let sprite = style::render_cam_frame(&cf, layout.cam_border_color, style::CAM_EMPTY, layout.cam_shadow, 1.0);
            stills.push(save("canvas-cam-frame.png", sprite.image.into())?);
            stills.push(save("canvas-cam-mask.png", style::render_cam_mask(&cf).into())?);
            let (sprite_in, mask_in) = (idx - 2, idx - 1);
            let r = cf.inner();
            let sx = cf.rect.x as i32 + sprite.offset.0;
            let sy = cf.rect.y as i32 + sprite.offset.1;
            let _ = write!(
                filter,
                ";[{mask_in}:v]format=gray[wm];[wc][wm]alphamerge[wa];\
                 [{top}][{sprite_in}:v]overlay=x={sx}:y={sy}:shortest=1{enable}[bf];\
                 [bf][wa]overlay=x={}:y={}{enable}[bc]",
                r.x, r.y
            );
            top = "bc".into();
        }
        videos.push(video);
    }
    let _ = write!(filter, ";[{top}]format=yuv420p,setparams=colorspace=bt709:color_primaries=bt709:color_trc=iec61966-2-1:range=tv[v]");
    // Every other still (cursor, corners, grain, webcam frame and mask) is decoded once and
    // repeated for the clip's length, instead of being an input re-decoded every frame.
    let reps = still_frames(rec.duration, fps) - 1;
    let mut looped = String::new();
    for k in 2..=stills.len() {
        let label = format!("[{k}:v]");
        if filter.contains(&label) {
            filter = filter.replace(&label, &format!("[still{k}]"));
            // (The masks stay as they are.)
            let colors = if filter.contains(&format!("[still{k}]format=gray")) { String::new() } else { format!("{COLORS},") };
            let _ = write!(looped, "{label}{colors}loop=loop={reps}:size=1,setpts=N/({fps}*TB)[still{k}];");
        }
    }
    let filter = looped + &filter;
    let cap_idx = 1 + stills.len() + videos.len();
    let rip_idx = cap_idx + caption_seq.is_some() as usize;
    let filter = filter.replace("@CAP@", &cap_idx.to_string()).replace("@RIP@", &rip_idx.to_string());
    Ok(Composite { stills, bg_video: animated.is_some(), videos, captions: caption_seq.map(|(p, _)| p), ripples: ripples.map(|(p, ..)| p), filter })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cursor::Sample;
    use std::process::Command;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    /// Exports a synthetic gray screen with a cursor track and checks each layer in a frame:
    /// background at the canvas edge, screen content in the middle, backdrop in the rounded
    /// corner, and the dark cursor sprite at the expected spot.
    #[test]
    fn styled_export_layers() {
        let dir = std::env::temp_dir().join(format!("clipper-composite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=1"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        // Cursor parked at the screen center.
        let samples = (0..30).map(|i| Sample { t: i as f64 / 30.0, x: 800.0, y: 500.0, down: false }).collect();
        let rec = Recording { dir: dir.clone(), raw, width: 1600, height: 1000, duration: 1.0, samples, webcam: None, px_per_pt: 1.0 };
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [20, 200, 60], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        let output = (1080, 1920);
        let layout = Layout::default();
        let cfg = crate::camera::FollowConfig::default();
        let aspect = layout.frame(&style, false).screen.aspect();
        let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 1.0, aspect, cfg);
        // Cursor parked at the center: the camera centers on it.
        assert!(path.frames.iter().all(|&(x, ..)| x == (1600 - path.crop_w) / 2));
        let out = crate::export::export(&rec, &path, &style, &layout, true, 30, &dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();

        let png = dir.join("frame.png");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-ss", "0.5", "-i"])
            .arg(&out)
            .args(["-frames:v", "1"])
            .arg(&png)
            .status()
            .unwrap()
            .success());
        let f = image::open(&png).unwrap().to_rgb8();
        assert_eq!(f.dimensions(), output);
        let near = |p: &image::Rgb<u8>, c: [u8; 3]| p.0.iter().zip(c).all(|(a, b)| (*a as i32 - b as i32).abs() < 14);
        assert!(near(f.get_pixel(10, 10), [20, 200, 60]), "background {:?}", f.get_pixel(10, 10));
        assert!(near(f.get_pixel(48 + 3, 48 + 3), [20, 200, 60]), "rounded corner {:?}", f.get_pixel(51, 51));
        assert!(near(f.get_pixel(48 + 40, 48 + 200), [128, 128, 128]), "content {:?}", f.get_pixel(88, 248));
        // Hotspot maps to the center of the inner rect; the arrow body sits just below-right.
        let (cx, cy) = (540, 960);
        let tip = f.get_pixel(cx + 2, cy + 8);
        assert!(tip.0.iter().all(|&v| v < 60), "cursor {tip:?}");
        println!("frame: {}", png.display());
    }

    /// Each command's expression starts a window before its time and reaches a window past
    /// the next command, with steps half a frame before each change.
    #[test]
    fn windows_cover_their_neighbours() {
        let (first, later) = windows(&[5, 5, 7, 7, 7, 2], 2.0);
        assert_eq!(first, "5+2*gte(t,0.75000)");
        assert_eq!(later, vec![(1.0, "5+2*gte(t,0.75000)-5*gte(t,2.25000)".to_string()), (2.0, "7-5*gte(t,2.25000)".to_string())]);
        assert_eq!(windows(&[], 30.0), ("0".to_string(), Vec::new()));
        assert_eq!(windows(&[-10_000; 3], 30.0).0, "-10000");
        // At 60 fps: no more than ffmpeg can nest.
        let moving: Vec<i64> = (0..240).collect();
        let (first, _) = windows(&moving, 60.0);
        assert!(first.starts_with("0+(+1*gte(t,0.00833)+1*gte") && first.split("+(").all(|g| g.matches("gte").count() <= 40), "{first}");
    }

    /// The cursor and the camera land on every output frame at that frame's own position.
    /// sendcmd once applied commands a few frames early: the cursor moved in 3-frame steps a
    /// frame ahead of the video, and pans and zooms stuttered the same way. A static screen
    /// (two red lines on gray) with the cursor moving 7 px a frame, then the camera panning
    /// 5 px a frame, then zooming out of step: every frame is measured.
    #[test]
    fn cursor_and_camera_move_every_frame() {
        use crate::layout::{Ratio, Res};
        let dir = std::env::temp_dir().join(format!("clipper-motion-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=60:d=4"])
            .args(["-vf", "drawbox=x=398:y=0:w=4:h=1000:c=red:t=fill,drawbox=x=1198:y=0:w=4:h=1000:c=red:t=fill"])
            .args(["-c:v", "libx264", "-g", "60", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        let n = 120usize;
        let samples: Vec<Sample> = (0..n).map(|i| Sample { t: i as f64 / 30.0, x: 200.0 + 7.0 * i as f64, y: 150.0, down: false }).collect();
        let rec = Recording { dir: dir.clone(), raw, width: 1600, height: 1000, duration: 4.0, samples, webcam: None, px_per_pt: 1.0 };
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [20, 200, 60], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        let layout = Layout { ratio: Ratio::Landscape, res: Res::P720, ..Layout::default() };
        let screen = layout.frame(&style, false).screen;
        let even = |v: f64| ((v / 2.0).round() as u32) * 2;
        let tall = |w: u32| even(w as f64 / screen.aspect());
        // Still (full width), then a pan right, then a zoom out of step with it.
        let frames: Vec<(u32, u32, u32, u32)> = (0..n as u32)
            .map(|i| match i {
                0..40 => (0, 60, 1600, tall(1600)),
                40..80 => (20 + 5 * (i - 40), 100, 1200, tall(1200)),
                _ => (220, 100, 1200 - 4 * (i - 80), tall(1200 - 4 * (i - 80))),
            })
            .collect();
        let path = CameraPath { crop_w: 1600, crop_h: tall(1600), frames: frames.clone() };
        // Drawn by the graphics chip, and by ffmpeg, which can only crop at even pixels.
        for (way, grid) in [("gpu", !0u32), ("ffmpeg", !1)] {
            let out = dir.join(format!("{way}.mp4"));
            let job = crate::export::Job { rec: &rec, path: &path, style: &style, layout: &layout, mirror: false, fps: 30, captions: None, cut: None, redactions: &[] };
            let encode = crate::export::Encode::Sample(crate::export::Quality::High);
            let (progress, cancel) = (AtomicU32::new(0), std::sync::atomic::AtomicBool::new(false));
            match way {
                "gpu" => crate::gpu::render(&job, &out, encode.hardware(), None, &progress, &cancel).unwrap(),
                _ => crate::export::with_ffmpeg(job, &out, encode, None, &progress, &cancel).unwrap(),
            }

            let (cw, ch) = layout.canvas();
            let bytes = Command::new("ffmpeg").args(["-hide_banner", "-v", "error", "-i"]).arg(&out).args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]).output().unwrap().stdout;
            let size = (cw * ch * 3) as usize;
            assert_eq!(bytes.len() / size, n, "{way}: frame count");
            let px = |f: usize, x: u32, y: u32| {
                let i = f * size + ((y * cw + x) * 3) as usize;
                [bytes[i], bytes[i + 1], bytes[i + 2]]
            };
            // Output point of a source point on frame `f`.
            let map = |f: usize, sx: f64, sy: f64| {
                let (x, y, w, _) = frames[f];
                let k = screen.w as f64 / w as f64;
                (screen.x as f64 + (sx - (x & grid) as f64) * k, screen.y as f64 + (sy - (y & grid) as f64) * k)
            };
            // Centers of the red lines on a row inside the screen rect.
            let reds = |f: usize, y: u32| {
                let mut runs: Vec<(u32, u32)> = Vec::new();
                for x in screen.x..screen.x + screen.w {
                    let p = px(f, x, y);
                    if p[0] > 140 && p[1] < 110 && p[2] < 110 {
                        match runs.last_mut() {
                            Some(r) if r.1 + 1 >= x => r.1 = x,
                            _ => runs.push((x, x)),
                        }
                    }
                }
                runs.into_iter().map(|(a, b)| (a + b) as f64 / 2.0).collect::<Vec<f64>>()
            };
            // Leftmost dark (cursor) pixel on the cursor's rows.
            let cursor_left = |f: usize| {
                let (_, y0) = map(f, 0.0, 150.0);
                (y0 as u32 + 2..y0 as u32 + 12).flat_map(|y| (screen.x..screen.x + screen.w).filter(move |&x| px(f, x, y).iter().all(|&c| c < 60))).min()
            };
            let hot = style::render_cursor(style.cursor_scale).hotspot as f64;
            let origin = |f: usize| map(f, ((200.0 + 7.0 * f as f64 - hot).round() as u32 & grid) as f64, 0.0).0;
            let offset = cursor_left(0).unwrap() as f64 - origin(0);
            for f in 0..n {
                if f < 40 {
                    let got = cursor_left(f).unwrap_or_else(|| panic!("frame {f}: no cursor")) as f64;
                    let want = origin(f) + offset;
                    assert!((got - want).abs() <= 2.0, "{way} frame {f}: cursor at {got}, expected {want:.1}");
                }
                let row = map(f, 0.0, 400.0).1 as u32;
                let lines = reds(f, row);
                assert_eq!(lines.len(), 2, "frame {f}: red lines {lines:?}");
                let (want_a, want_b) = (map(f, 400.0, 0.0).0, map(f, 1200.0, 0.0).0);
                assert!((lines[0] - want_a).abs() <= 1.5 && (lines[1] - want_b).abs() <= 1.5, "{way} frame {f}: lines at {lines:?}, expected {want_a:.1}, {want_b:.1}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A 2× zoom region doubles the size of on-screen content in the export, and the
    /// output keeps its size while the crop shrinks.
    #[test]
    fn zoom_region_magnifies_export() {
        let dir = std::env::temp_dir().join(format!("clipper-zoom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        // Gray screen with a 100 px red square at the center.
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=3"])
            .args(["-vf", "drawbox=x=750:y=450:w=100:h=100:c=red:t=fill"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        // Cursor parked off the square so the sprite doesn't cover the measured row.
        let samples = (0..90).map(|i| Sample { t: i as f64 / 30.0, x: 800.0, y: 700.0, down: false }).collect();
        let rec = Recording { dir: dir.clone(), raw, width: 1600, height: 1000, duration: 3.0, samples, webcam: None, px_per_pt: 1.0 };
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [0xf2, 0xf2, 0xf4], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        let layout = Layout::default();
        let z = crate::zoom::ZoomRegion { start: 1.0, end: 3.0, depth: 2.0, manual: true, focus: (0.5, 0.5) };
        let path = crate::camera::compute_zoomed(
            &rec.samples,
            1600,
            1000,
            3.0,
            layout.frame(&style, false).screen.aspect(),
            1.0,
            crate::camera::FollowConfig::default(),
            &[z],
            &crate::zoom::ZoomMotion::default(),
        );
        let out = crate::export::export(&rec, &path, &style, &layout, true, 30, &dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();
        assert_eq!(crate::recorder::probe(&out).unwrap().0, 1080);

        // Width of the red run across the canvas center at time `t`.
        let red_width = |t: &str| {
            let png = dir.join(format!("z{t}.png"));
            assert!(Command::new("ffmpeg")
                .args(["-hide_banner", "-v", "error", "-y", "-ss", t, "-i"])
                .arg(&out)
                .args(["-frames:v", "1"])
                .arg(&png)
                .status()
                .unwrap()
                .success());
            let f = image::open(&png).unwrap().to_rgb8();
            (0..f.width()).filter(|&x| {
                let p = f.get_pixel(x, 960).0;
                p[0] > 170 && p[1] < 90 && p[2] < 90
            }).count() as f64
        };
        let (before, zoomed) = (red_width("0.5"), red_width("2.0"));
        println!("red run: {before} px → {zoomed} px");
        assert!(before > 100.0, "square not visible before the zoom ({before} px)");
        assert!((zoomed / before - 2.0).abs() < 0.12, "zoom ratio {:.2}", zoomed / before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every floating placement and every split layout, for both ratios: the export is the
    /// canvas size, the webcam (left half red, right half blue, mirrored → blue on the left)
    /// fills its rect without stretching, the screen content fills its rect, and a webcam
    /// span that ends mid-clip removes the overlay for the rest.
    #[test]
    fn webcam_layouts_export() {
        use crate::layout::{Placement, Ratio, Res};
        use crate::webcam::Track;
        let dir = std::env::temp_dir().join(format!("clipper-layouts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ff = |args: &[&str], out: &std::path::Path| {
            assert!(Command::new("ffmpeg").args(["-hide_banner", "-v", "error", "-y"]).args(args).arg(out).status().unwrap().success());
        };
        let raw = dir.join("raw.mp4");
        ff(&["-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"], &raw);
        let cam = dir.join("webcam.mp4");
        ff(
            &[
                "-f", "lavfi", "-i", "color=red:s=640x360:r=30:d=1",
                "-vf", "drawbox=x=320:y=0:w=320:h=360:c=blue:t=fill",
                "-c:v", "libx264", "-pix_fmt", "yuv420p",
            ],
            &cam,
        );
        // Cursor far in a corner so the sprite never covers a probed pixel.
        let samples: Vec<Sample> = (0..30).map(|i| Sample { t: i as f64 / 30.0, x: 5.0, y: 5.0, down: false }).collect();
        let full = Track { path: cam.clone(), width: 640, height: 360, spans: vec![(0.0, 1.0)] };
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [20, 200, 60], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        let near = |p: [u8; 3], c: [u8; 3]| p.iter().zip(c).all(|(a, b)| (*a as i32 - b as i32).abs() < 40);
        let mut n = 0;
        for ratio in Ratio::ALL {
            for placement in Placement::options(ratio).into_iter().filter(|p| *p != Placement::None) {
                let layout = Layout { ratio, res: Res::P720, placement, ..Layout::default() };
                let spans = if n % 5 == 4 { vec![(0.0, 0.5)] } else { vec![(0.0, 1.0)] };
                let lost = spans[0].1 < 1.0;
                let rec = Recording {
                    dir: dir.clone(),
                    raw: raw.clone(),
                    width: 1600,
                    height: 1000,
                    duration: 1.0,
                    samples: samples.clone(),
                    webcam: Some(Track { spans, ..full.clone() }),
                    px_per_pt: 1.0,
                };
                let frame = layout.frame(&style, true);
                let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 1.0, frame.screen.aspect(), crate::camera::FollowConfig::default());
                assert!(((path.crop_w as f64 / path.crop_h as f64) / frame.screen.aspect() - 1.0).abs() < 0.01);
                let out = crate::export::export(&rec, &path, &style, &layout, true, 30, &dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();
                let png = dir.join(format!("layout-{n}.png"));
                ff(&["-ss", "0.8", "-i", out.to_str().unwrap(), "-frames:v", "1"], &png);
                let f = image::open(&png).unwrap().to_rgb8();
                assert_eq!(f.dimensions(), layout.canvas(), "{placement:?}");
                let px = |x: u32, y: u32| f.get_pixel(x, y).0;
                let cf = frame.cam.unwrap();
                let r = cf.inner();
                // Mirrored: blue on the left, red on the right of the webcam rect.
                let (lx, rx, cy) = (r.x + r.w / 4, r.x + r.w * 3 / 4, r.y + r.h / 2);
                if lost && cf.floating {
                    assert!(near(px(lx, cy), [128, 128, 128]) || near(px(lx, cy), [20, 200, 60]), "{placement:?} lost: {:?}", px(lx, cy));
                } else if lost {
                    assert!(near(px(lx, cy), style::CAM_EMPTY), "{placement:?} lost split: {:?}", px(lx, cy));
                } else {
                    assert!(near(px(lx, cy), [0, 0, 255]), "{placement:?} webcam left {:?}", px(lx, cy));
                    assert!(near(px(rx, cy), [255, 0, 0]), "{placement:?} webcam right {:?}", px(rx, cy));
                }
                // Screen content in its rect, away from the webcam.
                let s = frame.screen;
                let probe = [(s.x + s.w / 2, s.y + s.h / 2), (s.x + s.w / 5, s.y + s.h / 5), (s.x + s.w * 4 / 5, s.y + s.h * 4 / 5)]
                    .into_iter()
                    .find(|&(x, y)| {
                        let c = cf.rect;
                        !(x + 20 >= c.x && x <= c.x + c.w + 20 && y + 20 >= c.y && y <= c.y + c.h + 20)
                    })
                    .unwrap();
                assert!(near(px(probe.0, probe.1), [128, 128, 128]), "{placement:?} screen {:?} at {probe:?}", px(probe.0, probe.1));
                let _ = std::fs::remove_file(&out);
                n += 1;
            }
        }
        assert_eq!(n, 20);
        // CLIPPER_KEEP=1 keeps the frames for a look.
        if std::env::var_os("CLIPPER_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        } else {
            println!("frames in {}", dir.display());
        }
    }

    /// A webcam in a frame of another shape (a narrow split, a big tall card) fills it to the
    /// edges at full brightness, showing the part `cam_focus` picks.
    #[test]
    fn webcam_fills_a_narrow_frame_in_export() {
        use crate::layout::{Corner, MIN_SPLIT, Placement, Ratio, Res, Shape, Side};
        use crate::webcam::Track;
        let dir = std::env::temp_dir().join(format!("clipper-fill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ff = |args: &[&str], out: &std::path::Path| {
            assert!(Command::new("ffmpeg").args(["-hide_banner", "-v", "error", "-y"]).args(args).arg(out).status().unwrap().success());
        };
        let raw = dir.join("raw.mp4");
        ff(&["-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"], &raw);
        let cam = dir.join("webcam.mp4");
        ff(
            &[
                "-f", "lavfi", "-i", "color=red:s=640x360:r=30:d=1",
                "-vf", "drawbox=x=320:y=0:w=320:h=360:c=blue:t=fill",
                "-c:v", "libx264", "-pix_fmt", "yuv420p",
            ],
            &cam,
        );
        let samples: Vec<Sample> = (0..30).map(|i| Sample { t: i as f64 / 30.0, x: 5.0, y: 5.0, down: false }).collect();
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [20, 200, 60], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        let near = |p: [u8; 3], c: [u8; 3]| p.iter().zip(c).all(|(a, b)| (*a as i32 - b as i32).abs() < 40);
        let (blue, red) = ([0, 0, 255], [255, 0, 0]);
        let card = Placement::Float(Shape::Card, Corner::BottomRight);
        // Mirrored: blue on the left, red on the right.
        for (n, (ratio, placement, cam_focus, left, right)) in [
            (Ratio::Portrait, Placement::Split(Side::Bottom), 0.5, blue, red),
            (Ratio::Landscape, Placement::Split(Side::Left), 0.5, blue, red),
            (Ratio::Landscape, card, 0.5, blue, red),
            (Ratio::Landscape, card, 0.0, blue, blue),
            (Ratio::Landscape, card, 1.0, red, red),
        ]
        .into_iter()
        .enumerate()
        {
            let layout = Layout { ratio, res: Res::P720, placement, split: MIN_SPLIT, cam_size: 0.8, cam_aspect: 5.0 / 3.0, cam_focus, ..Layout::default() };
            let rec = Recording {
                dir: dir.clone(),
                raw: raw.clone(),
                width: 1600,
                height: 1000,
                duration: 1.0,
                samples: samples.clone(),
                webcam: Some(Track { path: cam.clone(), width: 640, height: 360, spans: vec![(0.0, 1.0)] }),
                px_per_pt: 1.0,
            };
            let frame = layout.frame(&style, true);
            let cf = frame.cam.unwrap();
            let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 1.0, frame.screen.aspect(), crate::camera::FollowConfig::default());
            let out = crate::export::export(&rec, &path, &style, &layout, true, 30, &dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();
            let png = dir.join(format!("fill-{n}.png"));
            ff(&["-ss", "0.5", "-i", out.to_str().unwrap(), "-frames:v", "1"], &png);
            let f = image::open(&png).unwrap().to_rgb8();
            let px = |x: u32, y: u32| f.get_pixel(x, y).0;
            let r = cf.inner();
            // Just inside each edge, and clear of the rounded corners.
            for (y, at) in [(r.y + 4, "top"), (r.y + r.h / 2, "middle"), (r.y + r.h - 6, "bottom")] {
                for (x, want, side) in [(r.x + r.w / 4, left, "left"), (r.x + r.w * 3 / 4, right, "right")] {
                    assert!(near(px(x, y), want), "{ratio:?} {placement:?} focus {cam_focus}, {at} {side}: {:?}", px(x, y));
                }
            }
            for (x, want) in [(r.x + 4, left), (r.x + r.w - 6, right)] {
                assert!(near(px(x, r.y + r.h / 2), want), "{ratio:?} {placement:?} focus {cam_focus}, at x {x}: {:?}", px(x, r.y + r.h / 2));
            }
        }
        if std::env::var_os("CLIPPER_KEEP").is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        } else {
            println!("frames in {}", dir.display());
        }
    }

    /// Burned-in captions: shown only during their time, inside the caption area, above the
    /// screen; in a split layout never over the webcam. The .srt lands next to the MP4.
    #[test]
    fn captions_burn_in_and_srt() {
        use crate::captions::render::{Area, CaptionStyle, Position};
        use crate::captions::{Caption, Captions, Word};
        use crate::layout::{Placement, Ratio, Res, Side};
        let dir = std::env::temp_dir().join(format!("clipper-captions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=3"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        let words = vec![
            Word { start: 1.0, end: 1.4, text: "HELLO".into() },
            Word { start: 1.5, end: 2.0, text: "WORLD".into() },
        ];
        let caps = Captions { lines: vec![Caption::from_words(words, 32)], ..Default::default() };
        // Green text, no outline: easy to find against the gray screen and green-free backdrop.
        let cstyle = CaptionStyle {
            color: [0, 255, 0],
            highlight: false,
            outline: 0.0,
            area: Area::Canvas,
            position: Position::Bottom,
            size: 90.0,
            ..CaptionStyle::default()
        };
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [40, 40, 120], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        for (ratio, placement) in [(Ratio::Portrait, Placement::None), (Ratio::Portrait, Placement::Split(Side::Bottom))] {
            let layout = Layout { ratio, res: Res::P720, placement, ..Layout::default() };
            let cam = dir.join("webcam.mp4");
            assert!(Command::new("ffmpeg")
                .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=640x360:r=30:d=3"])
                .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
                .arg(&cam)
                .status()
                .unwrap()
                .success());
            let webcam = (placement != Placement::None)
                .then(|| crate::webcam::Track { path: cam.clone(), width: 640, height: 360, spans: vec![(0.0, 3.0)] });
            let rec = Recording { dir: dir.clone(), raw: raw.clone(), width: 1600, height: 1000, duration: 3.0, samples: Vec::new(), webcam, px_per_pt: 1.0 };
            let frame = layout.frame(&style, rec.webcam.is_some());
            let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 3.0, frame.screen.aspect(), crate::camera::FollowConfig::default());
            let out = crate::export::export(&rec, &path, &style, &layout, true, 30, &dir, Arc::new(AtomicU32::new(0)), Some((&caps, &cstyle)), true).unwrap();
            let srt = std::fs::read_to_string(out.with_extension("srt")).unwrap();
            assert!(srt.starts_with("1\n00:00:01,000 --> 00:00:02,000\nHELLO WORLD"), "{srt}");
            let green_in = |t: &str| {
                let png = dir.join(format!("cap-{t}.png"));
                assert!(Command::new("ffmpeg")
                    .args(["-hide_banner", "-v", "error", "-y", "-ss", t, "-i"])
                    .arg(&out)
                    .args(["-frames:v", "1"])
                    .arg(&png)
                    .status()
                    .unwrap()
                    .success());
                let f = image::open(&png).unwrap().to_rgb8();
                let mut pts = Vec::new();
                for (x, y, p) in f.enumerate_pixels() {
                    if p[1] > 200 && p[0] < 90 && p[2] < 90 {
                        pts.push((x, y));
                    }
                }
                pts
            };
            assert!(green_in("0.5").is_empty(), "{placement:?}: caption before it starts");
            let during = green_in("1.6");
            assert!(during.len() > 200, "{placement:?}: caption missing ({} px)", during.len());
            let area = crate::captions::render::area(&frame, &cstyle);
            for &(x, y) in &during {
                assert!(x >= area.x && x < area.x + area.w && y >= area.y && y < area.y + area.h, "{placement:?}: caption pixel {x},{y} outside {area:?}");
                if let Some(c) = frame.cam {
                    let r = c.rect;
                    assert!(!(x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h), "{placement:?}: caption over the webcam");
                }
            }
            assert!(green_in("2.6").is_empty(), "{placement:?}: caption after it ends");
            let _ = std::fs::remove_file(&out);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A click at the screen center at 1.0 s shows a ripple around the canvas center during
    /// its 0.4 s, and nothing before or after (rendered from the click log).
    #[test]
    fn click_ripple_in_export() {
        let dir = std::env::temp_dir().join(format!("clipper-ripple-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=2"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        // Cursor parked at the center, button down 1.0–1.1 s.
        let samples: Vec<Sample> = (0..240)
            .map(|i| {
                let t = i as f64 / 120.0;
                Sample { t, x: 800.0, y: 500.0, down: (1.0..1.1).contains(&t) }
            })
            .collect();
        let rec = Recording { dir: dir.clone(), raw, width: 1600, height: 1000, duration: 2.0, samples, webcam: None, px_per_pt: 2.0 };
        let style = Style {
            bg: crate::backgrounds::Background::Solid { color: [40, 40, 120], grain: 0.0 },
            shadow_opacity: 0.0,
            click: crate::clicks::ClickStyle { color: [0, 255, 0], size: 80.0, ..Default::default() },
            ..Style::default()
        };
        let layout = Layout::default();
        let frame = layout.frame(&style, false);
        let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 2.0, frame.screen.aspect(), crate::camera::FollowConfig::default());
        let out = crate::export::export(&rec, &path, &style, &layout, true, 30, &dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();
        let green = |t: &str| {
            let png = dir.join(format!("rip-{t}.png"));
            assert!(Command::new("ffmpeg")
                .args(["-hide_banner", "-v", "error", "-y", "-ss", t, "-i"])
                .arg(&out)
                .args(["-frames:v", "1"])
                .arg(&png)
                .status()
                .unwrap()
                .success());
            let f = image::open(&png).unwrap().to_rgb8();
            f.enumerate_pixels().filter(|(_, _, p)| p[1] > 150 && p[0] < 110 && p[2] < 110).map(|(x, y, _)| (x, y)).collect::<Vec<_>>()
        };
        assert!(green("0.8").is_empty(), "ripple before the click");
        let during = green("1.15");
        assert!(during.len() > 100, "no ripple ({} px)", during.len());
        // Centered on the canvas center (where the camera put the clicked point).
        let (sx, sy) = during.iter().fold((0u64, 0u64), |a, &(x, y)| (a.0 + x as u64, a.1 + y as u64));
        let (cx, cy) = (sx as f64 / during.len() as f64, sy as f64 / during.len() as f64);
        assert!((cx - 540.0).abs() < 25.0 && (cy - 960.0).abs() < 25.0, "ripple centered at {cx:.0},{cy:.0}");
        assert!(green("1.6").is_empty(), "ripple after its duration");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An animated background in the export is the renderer's frame at the same timeline
    /// time, at any frame rate, and it moves.
    #[test]
    fn animated_background_in_export() {
        let dir = std::env::temp_dir().join(format!("clipper-animbg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=0x808080:s=1600x1000:r=30:d=2"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        let samples: Vec<Sample> = (0..240).map(|i| Sample { t: i as f64 / 120.0, x: 800.0, y: 500.0, down: false }).collect();
        let rec = Recording { dir: dir.clone(), raw, width: 1600, height: 1000, duration: 2.0, samples, webcam: None, px_per_pt: 2.0 };
        let mut anim = crate::backgrounds::presets::animated()[0].anim.clone();
        anim.period = 4.0;
        anim.grain = 0.0;
        let style = Style { bg: crate::backgrounds::Background::Animated(anim.clone()), shadow_opacity: 0.0, ..Style::default() };
        let layout = Layout::default();
        let frame = layout.frame(&style, false);
        let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 2.0, frame.screen.aspect(), crate::camera::FollowConfig::default());
        let (cw, ch) = frame.canvas;
        // A spot in the padding (background only).
        let (px0, py0) = (12u32, ch / 2);
        let expected = |t: f64| {
            let (lw, lh) = crate::backgrounds::render::low_size(cw, ch);
            let low = crate::backgrounds::render::animated_frame(&anim, lw, lh, t);
            let up = image::imageops::resize(&low, cw, ch, image::imageops::FilterType::Triangle);
            *up.get_pixel(px0, py0)
        };
        for fps in [15u32, 30] {
            let out_dir = dir.join(format!("out{fps}"));
            std::fs::create_dir_all(&out_dir).unwrap();
            let out = crate::export::export(&rec, &path, &style, &layout, false, fps, &out_dir, Arc::new(AtomicU32::new(0)), None, false).unwrap();
            let got = |t: f64| {
                let png = out_dir.join(format!("f-{t}.png"));
                assert!(Command::new("ffmpeg")
                    .args(["-hide_banner", "-v", "error", "-y", "-ss", &format!("{t}"), "-i"])
                    .arg(&out)
                    .args(["-frames:v", "1"])
                    .arg(&png)
                    .status()
                    .unwrap()
                    .success());
                *image::open(&png).unwrap().to_rgb8().get_pixel(px0, py0)
            };
            for t in [0.0, 1.0] {
                let (g, e) = (got(t), expected(t));
                let d = (0..3).map(|k| (g[k] as i32 - e[k] as i32).abs()).max().unwrap();
                assert!(d <= 14, "fps {fps}, t {t}: export {g:?} vs renderer {e:?}");
            }
        }
        let (a, b) = (expected(0.0), expected(1.0));
        assert!((0..3).any(|k| (a[k] as i32 - b[k] as i32).abs() > 4), "the background moves");
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// Blur boxes in the export: a solid box fills its spot only during its span, and a blur
    /// turns sharp stripes into flat gray, while the screen around them stays sharp.
    #[test]
    fn redactions_hide_the_screen() {
        use crate::redact::{Area, Effect, Redaction};
        let dir = std::env::temp_dir().join(format!("clipper-redact-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("raw.mp4");
        // White screen with 4 px black stripes every 8 px.
        assert!(Command::new("ffmpeg")
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "color=white:s=1600x1000:r=30:d=3"])
            .args(["-vf", "drawgrid=w=8:h=2000:t=4:c=black"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "10"])
            .arg(&raw)
            .status()
            .unwrap()
            .success());
        // Cursor parked low, away from the measured row.
        let samples = (0..90).map(|i| Sample { t: i as f64 / 30.0, x: 800.0, y: 960.0, down: false }).collect();
        let rec = Recording { dir: dir.clone(), raw, width: 1600, height: 1000, duration: 3.0, samples, webcam: None, px_per_pt: 2.0 };
        let style = Style { bg: crate::backgrounds::Background::Solid { color: [20, 200, 60], grain: 0.0 }, shadow_opacity: 0.0, ..Style::default() };
        let layout = Layout::default();
        let aspect = layout.frame(&style, false).screen.aspect();
        let path = crate::camera::compute_with(&rec.samples, 1600, 1000, 3.0, aspect, crate::camera::FollowConfig::default());
        let area = Area { x: 0.4, y: 0.3, w: 0.2, h: 0.4 };
        let mut solid = Redaction::new(1.0, 2.0, area);
        solid.effect = Effect::Solid;
        solid.color = [255, 0, 0];
        let mut blur = Redaction::new(2.0, 3.0, area);
        blur.strength = crate::redact::Strength::Strong;
        let placed = crate::redact::place(&[solid, blur], None, (1600, 1000), 2.0);
        let job = crate::export::Job { rec: &rec, path: &path, style: &style, layout: &layout, mirror: false, fps: 30, captions: None, cut: None, redactions: &placed };
        let out = dir.join("out.mp4");
        crate::export::render(job, &out, crate::export::Encode::Final(crate::export::Quality::High), None, &AtomicU32::new(0), &std::sync::atomic::AtomicBool::new(false)).unwrap();

        // The canvas center (540, 960) shows the screen center (800, 500), inside the box.
        let row = |t: &str| {
            let png = dir.join(format!("r{t}.png"));
            assert!(Command::new("ffmpeg")
                .args(["-hide_banner", "-v", "error", "-y", "-ss", t, "-i"])
                .arg(&out)
                .args(["-frames:v", "1"])
                .arg(&png)
                .status()
                .unwrap()
                .success());
            let f = image::open(&png).unwrap().to_rgb8();
            (520..560).map(|x| f.get_pixel(x, 960).0).collect::<Vec<_>>()
        };
        let sharp = |r: &[[u8; 3]]| r.iter().any(|p| p[1] < 60) && r.iter().any(|p| p[1] > 200);
        assert!(sharp(&row("0.5")), "stripes before the boxes {:?}", row("0.5"));
        assert!(row("1.5").iter().all(|p| p[0] > 200 && p[1] < 50 && p[2] < 50), "solid box {:?}", row("1.5"));
        let blurred = row("2.5");
        assert!(blurred.iter().all(|p| (70..=190).contains(&p[1])), "blur box {blurred:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
