<div align="center">

<img src="assets/art/logo.svg" width="84" alt="Clipper's mascot: a cursor with eyes and a smile">

# Clipper

**Record your screen, edit it into a polished clip, and annotate screenshots, all on your Mac.**

Free and open source · macOS 15+ · Apple Silicon

[**Download**](../../releases/latest) · [Features](#features) · [Quick start](#quick-start) · [Shortcuts](#keyboard-shortcuts) · [Build from source](#build-from-source)

</div>

![Clipper's Library: recordings and screenshots, with buttons to record the screen or take a screenshot](docs/screenshots/00-hero.png)

## Contents

- [Features](#features): [Record](#record) · [Edit](#edit) · [Captions](#captions) · [Export](#export) · [Screenshots](#screenshots) · [Image tools](#image-tools) · [Teleprompter](#teleprompter) · [Out of your way](#out-of-your-way) · [Privacy](#privacy)
- [Install](#install)
- [First launch and permissions](#first-launch-and-permissions)
- [Quick start](#quick-start)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where your files go](#where-your-files-go)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Contributing](#contributing)
- [Credits and license](#credits-and-license)

## Features

### Record

![The Record page: pick vertical or landscape, choose a source, then record](docs/screenshots/01-record.png)

- **Any source:** a whole display or a region you select, at 30 or 60 fps.
- **Vertical or landscape:** 9:16 for TikTok, Shorts and Reels, or 16:9 for YouTube, LinkedIn and X, at 1080p or 720p. You can switch after recording too.
- **Microphone and webcam** are recorded on their own tracks, so you can change the layout later.
- **Pause and resume** with no gap or freeze in the video. Muting records silence, so the audio stays in sync.

### Edit

![The editor with a vertical recording: preview, transcript and timeline](docs/screenshots/02-editor-vertical.png)

- **A camera that follows your cursor.** It stays still while you work and moves only when the cursor nears the edge, so viewers never lose it.
- **Zooms** land on your clicks automatically, or add them by hand. Each one follows the cursor or holds a fixed point, from 1.25× to 3×.
- **Trim, split and cut** on a timeline with thumbnails and an audio waveform. Undo is unlimited, cuts have no audio pops, and your original recording is never modified.
- **Blur** passwords, emails or anything private: blur, pixelate or cover a spot for as long as you need. The box follows the screen when the camera zooms.

![The editor with a landscape recording](docs/screenshots/03-editor-landscape.png)

- **Webcam layouts:** a circle or a square, portrait or wide card in any corner, or a split screen. Drag it on the preview to move or resize it.
- **Backgrounds:** gradients (built in or your own, still or moving), 50 built-in pictures, your own photos or a solid color, with padding, rounded corners and a shadow.
- **Click highlights:** a ripple on every click.

### Captions

![Captions in the editor, with the transcript beside the preview](docs/screenshots/04-captions.png)

- **Transcribed on your Mac** with whisper.cpp and never uploaded. Download a speech model once (32 to 190 MB), then it works offline.
- **17 languages**, or let Clipper detect the language.
- **Fix any line** in the transcript, or join it with the next one.
- **Make them yours:** font, size, colors, outline, background pill, uppercase, position, and a highlight on the spoken word.

### Export

![The Export page: format, settings and estimated file size](docs/screenshots/05-export.png)

- **MP4** with sound and an optional `.srt` subtitle file, **GIF**, or animated **WebP**. Pick several and export them together.
- **The file size is estimated first**, with a warning when a GIF or WebP goes over your limit.
- **What you see is what you get:** captions, webcam, zooms and click ripples are in every format.

### Screenshots

![The screenshot editor: an arrow, numbered steps, a callout zoom and a pixelated email](docs/screenshots/06-screenshot-editor.png)

- **Capture** a region, a window or the full screen with **⌃⇧S** from any app, or drop in your own PNG, JPG, HEIC and more.
- **Annotate** with arrows, lines, shapes, text, highlighter, numbered steps, pen, emoji and stickers. Every object stays editable.
- **Arrows you can bend:** curved, straight, elbow or hand-drawn. Drag them into shape and attach their ends to objects.
- **Callout zoom:** draw a box over a detail to get a sharp, magnified copy you can place anywhere.
- **Hide private details** with blur, pixelate or solid fill. Exports have it baked in, so it can't be undone.
- **Merge** 2 to 6 pictures stacked, side by side or freely placed, with a one-click layout for comparing two screenshots.
- **Frame it** with a background, padding, corners, a shadow, a macOS or browser window bar, and fixed sizes (1:1, 4:5, 16:9, 9:16 or custom).
- **Export** PNG, JPG, HEIC, TIFF, PDF or WebP, or copy to the clipboard. Metadata is removed unless you keep it.

### Image tools

![Image tools: removing the background from a batch of pictures](docs/screenshots/07-image-tools.png)

Work on one picture or a whole batch, with a before and after slider. Originals are never changed: results are saved as new files.

- **Compress** PNG, JPG and WebP. If a file can't get smaller, you keep the original.
- **Remove background** with Apple Vision (nothing to download), a small model (U²-Netp, 5 MB) or a more precise one (BiRefNet lite, 224 MB). Refine the edge, paint parts back in or out, then save it transparent, on a color or on a background.
- **Convert** between PNG, JPG, WebP, HEIC, AVIF, GIF, TIFF, BMP and ICO, or to PDF. Formats your Mac can't write are turned off.
- **Merge into one PDF:** drag pages into order, then choose the picture's own size, A4 or Letter, margins, quality and page numbers.

### Teleprompter

![The teleprompter: a script scrolling in a notch at the top of the screen](docs/screenshots/08-teleprompter.png)

- **Your script scrolls at the top of the screen** while you record, and it never appears in the video.
- **Write or import** as many scripts as you like (`.txt` or `.md`), and see how long each takes to read.
- **Set the pace:** speed, text size, width, and a 3 or 5 second countdown before recording starts.
- **Control it from any app** with [keyboard shortcuts](#keyboard-shortcuts), or drag it anywhere on the screen.

### Out of your way

![The recording control bar, the menu bar menu and the card shown after a screenshot](docs/screenshots/09-control-bar.png)

- **A small control bar** while you record: time, pause, stop, microphone and webcam. Clipper's own windows are never in the recording.
- **A card after every screenshot:** edit, copy, save or delete it (with Undo). It appears for macOS's own ⌘⇧3, ⌘⇧4 and ⌘⇧5 too.
- **It lives in the menu bar.** Close the window and Clipper keeps running with no Dock icon, with the camera and microphone off.

### Privacy

![The first-launch page, explaining each permission and where files go](docs/screenshots/10-private.png)

Clipper works entirely on your Mac. There's no account, no analytics and no cloud.

It makes two kinds of network requests:

- **Model downloads**, only when you click **Download**: a speech model from Hugging Face (Captions) or a background-removal model from GitHub (Image tools). Each one is checked with SHA-256 and kept on your Mac. After that, captions and background removal run offline.
- **Update checks**, at launch and twice a day: Clipper reads a list of versions from GitHub and downloads a newer one. It sends nothing about you, your Mac or your recordings. To decide about each download yourself, turn off **Download updates automatically** in Settings.

## Install

1. **Download** `Clipper-<version>.dmg` from the [Releases](../../releases) page.
2. **Open** the `.dmg` and **drag Clipper onto the Applications folder** shortcut.
3. **Eject** the disk image, then open Clipper from Applications or Spotlight.

**Requirements:** an Apple Silicon Mac (M1 or later) with macOS 15 Sequoia or later. Nothing else to install: ffmpeg ships inside the app.

### "Clipper can't be opened" / "Apple could not verify…"

Release builds may not be signed with an Apple Developer ID, so macOS blocks the first launch. To allow it once:

1. Open Clipper. When macOS warns you, click **Done** (or **Cancel**).
2. Open **System Settings → Privacy & Security**, scroll down, and click **Open Anyway** next to the message about Clipper.
3. Confirm with **Open Anyway** and your password or Touch ID.

You only need to do this once. If you prefer the terminal, this does the same thing:

```bash
xattr -dr com.apple.quarantine /Applications/Clipper.app
```

### Updating

Clipper updates itself. It downloads new versions in the background, then installs them when you click **Restart to update** or the next time you quit, never in the middle of a recording or an export. Your settings, screenshots and recordings stay where they are.

The gear in the sidebar opens the Settings: check for updates, read what's new, turn automatic downloads off, or switch to Beta.

**Coming from 0.8.4 or earlier?** Those versions can't update themselves. Download the new `.dmg` once and drag Clipper into Applications, choosing **Replace**.

### Uninstalling

Drag Clipper from Applications to the Trash. Your exports in `~/Movies/Clipper` and screenshots in `~/Pictures/Clipper` stay where they are.

To remove its data too, delete `~/Library/Application Support/Clipper`.

> [!WARNING]
> That folder also holds your recordings. Export the ones you want to keep before you delete it.

## First launch and permissions

The first time you open Clipper, a page explains the three permissions and asks for each. You can skip it: macOS asks again when Clipper needs one.

| Permission | Why | Without it |
|---|---|---|
| **Screen Recording** | Recording and screenshots | Clipper can't capture the screen |
| **Microphone** | Your voice in recordings | Video only, no audio |
| **Camera** | The webcam track | No webcam |

If you said no by mistake, turn it on in **System Settings → Privacy & Security** and restart Clipper. After granting Screen Recording, macOS may ask you to quit and reopen the app.

## Quick start

**Record a clip**

1. Open **Record** in the sidebar. Pick the format at the top, and the webcam style and background on the right.
2. Click **Record**, or pick **Region you select** first to record part of the screen.
3. Click **Stop** on the control bar, or press **⌥⇧S**.
4. Trim, cut, and adjust the zooms and captions, then click **Export**.

**Read from a script while you record**

1. Open **Teleprompter**, then write a script or click **Import**.
2. Turn on **Use while recording**. It's off each time Clipper opens, so a script never shows up by surprise.
3. Click **Preview on screen** to try it, then record as usual.

**Annotate a screenshot**

1. Press **⌃⇧S** anywhere, or use macOS's own ⌘⇧4.
2. Click **Edit** on the card that appears.
3. Annotate, then **Copy**, **Save** or **Export**.

**Compare two screenshots**

1. In **Screenshots**, ⌘-click two pictures and click **Merge**.
2. In the editor's **Merge** panel, click **Compare two screenshots**.
3. Move the callouts and bend the arrow to taste.

## Keyboard shortcuts

**Anywhere** (change them in `~/Library/Application Support/Clipper/hotkeys.conf`)

| Action | Keys |
|---|---|
| Take a screenshot | ⌃⇧S |
| Pause / resume recording | ⌥⇧P |
| Stop recording | ⌥⇧S |
| Teleprompter: open or close | ⌥⇧T |
| Teleprompter: play or pause | ⌥⇧Space |
| Teleprompter: slower / faster | ⌥⇧− / ⌥⇧= |
| Teleprompter: back 5 seconds / start over | ⌥⇧R / ⌥⇧0 |

The recording and teleprompter keys work while you record; the screenshot key always does.

**Recording editor**

| Action | Keys |
|---|---|
| Play / pause | Space |
| Split at the playhead | S |
| Delete the selected part | ⌫ |
| Undo / redo | ⌘Z / ⌘⇧Z (or ⌘Y) |
| Step one frame / one second | ← → / ⇧← ⇧→ |
| Start / end | Home / End |
| Add a zoom / a blur | Z / B |
| Hide or show the right column / the timeline | ⌘. / ⌘J |
| Zoom the timeline | ⌘ or ⌃ + scroll, − / + |

**Screenshot editor**

| Action | Keys |
|---|---|
| Select, Arrow, Callout, Line | V, A, O, L |
| Rectangle, Rounded, Ellipse | R, U, E |
| Text, Highlighter, Steps, Pen | T, H, N, P |
| Emoji, Stickers, Hide info | J, K, B |
| Crop, Frame, Merge | C, G, M |
| Duplicate, lock | ⌘D, ⌘L |
| Bring forward / back | ⌘] / ⌘[ (⇧ for front/back) |
| Paste an image | ⌘V |
| Copy result, save, export | ⌘C, ⌘S, ⌘E |
| Fit / 100% | ⌘0 / ⌘1 |
| Hide or show the right column | ⌘. |
| Pan | Space-drag or two-finger scroll |

**Image tools**

| Action | Keys |
|---|---|
| Add pictures / paste | ⌘O / ⌘V |
| Save all (or the PDF) | ⌘S |
| Next or previous picture | Arrow keys |
| Take the picture out of the batch | ⌫ |
| Undo / redo a brush stroke | ⌘Z / ⌘⇧Z |
| Close the larger preview | Esc |

## Where your files go

| What | Where |
|---|---|
| Exported videos, GIFs and WebPs | `~/Movies/Clipper` (change it on the Export page) |
| Screenshots and edits | `~/Pictures/Clipper` (change it in **Record → Output**) |
| Recordings (raw tracks, edits, captions) | `~/Library/Application Support/Clipper/recordings` |
| Settings, shortcuts, scripts, downloaded models, your backgrounds | `~/Library/Application Support/Clipper` |

Recordings stay in Clipper's own folder until you export them; the save folder only gets exports. If you used an older version, yours were moved there from `~/Movies/Clipper/.sessions`.

Screenshot edits are saved as a project file next to the original (`*.clipper.json`). It keeps the **unedited** original, so share the exported image, not the project file.

## Build from source

**You need:**

- macOS 15+ on Apple Silicon
- [Rust](https://rustup.rs) (stable)
- Xcode command line tools: `xcode-select --install`
- Homebrew packages: `brew install ffmpeg cmake` (CMake builds whisper.cpp)

**Run it:**

```bash
cargo run --release
```

When run from a terminal, macOS asks the *terminal app* for Screen Recording and Microphone permission.

The first build downloads a static ONNX Runtime library (through the `ort` crate, from pyke's CDN) for background removal; the app itself never fetches it. `cargo build --features coreml` lets background removal try Apple's GPU through CoreML first (it falls back to the CPU).

**Test it:**

```bash
cargo test
```

The tests render real images and encode real video, so ffmpeg needs to be on your `PATH`. Background-removal tests run each model that is installed (they skip the others). Performance checks are opt-in and belong in a release build:

```bash
cargo test --release -- --ignored --nocapture perf_
```

End-to-end tests that record the actual screen are opt-in:

```bash
cargo test -- --ignored --nocapture
```

**Build the app and a `.dmg`:**

```bash
scripts/bundle.sh
```

This creates `dist/Clipper.app` and `dist/Clipper-<version>.dmg`. It bundles a static, checksum-verified FFmpeg (downloaded by `scripts/fetch-ffmpeg.sh`), so users don't need anything installed.

- `scripts/bundle.sh --gpu` runs speech to text on the GPU (Metal).
- **Without** a certificate, the app is signed ad hoc. People allow it once (see [Install](#install)), and macOS asks for the permissions again after each new build. A free certificate stops the second: [RELEASING.md](RELEASING.md#signing).
- **With** a Developer ID, set these to sign with the hardened runtime, notarize and staple, so the `.dmg` opens with no warning:

  ```bash
  export CLIPPER_SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
  export CLIPPER_NOTARY_PROFILE=clipper   # after: xcrun notarytool store-credentials clipper
  scripts/bundle.sh
  ```

**Publish a release:** bump `version` in `Cargo.toml`, write what's new in `CHANGELOG.md`, and push a `v<version>` tag. [RELEASING.md](RELEASING.md) has every step. An app from `bundle.sh` doesn't update itself; releases do.

## Project layout

Built in Rust with [GPUI](https://www.gpui.rs) (via gpui-kit). Capture uses ScreenCaptureKit through two small Swift helpers (a third runs Apple Vision for background removal); the editor reads recordings with the Mac's video hardware (AVFoundation); rendering uses tiny-skia, resvg and cosmic-text; videos are drawn with Metal and encoded by the Mac's video hardware; ffmpeg makes the GIFs, joins recordings and steps in when the hardware can't; background removal runs ONNX models through ONNX Runtime.

```
src/
  main.rs                app, window, recording lifecycle
  theme.rs ui.rs         design tokens, shared components
  nav.rs                 the sidebar and the pages it opens
  home.rs studio.rs      the Library and Record pages
  edit_page.rs           the recording editor
  export_page.rs         the Export page
  welcome.rs             the first-launch page (with permissions.rs)
  recorder.rs            capture sessions, joining segments, cursor and webcam alignment
  control_bar.rs         the bar shown while recording
  timeline.rs            timeline UI and pointer gestures
  editing/ cutting.rs    trim, split and cut (pure, tested), and the undo around it
  camera.rs zoom.rs      cursor-following camera and zoom regions
  layout.rs              output layout: where the screen and the webcam go
  redact.rs              blur boxes on a recording
  gpu.rs                 the export: Metal and the video hardware (helpers/export.m, export.metal)
  composite.rs           the same picture as an ffmpeg graph, for when gpu.rs can't
  export.rs formats.rs   MP4, GIF and WebP export, size estimates
  children.rs            background ffmpeg runs, stopped when the app quits
  memory.rs              memory given back while the window is closed, the allocator
  video.rs               frames and sound of a recording, decoded by the Mac (helpers/video.m)
  reel.rs                what the editor reads of an open recording: preview, webcam, timeline
  frames.rs              the frames wanted right now, decoded in the background
  pulse.rs               the main loop's pace, and the bell that wakes it
  captions/              transcription, line breaking, caption rendering
  teleprompter/          scripts and the scroll engine
  island/                the teleprompter's window at the top of the screen
  backgrounds/           gradients, animated backgrounds, image library
  screenshot/            capture, cards, library, macOS screenshot watcher
  editor/                screenshot editor: document, renderer, arrows, merge layout, UI
  imaging/               still images: decoding, one encoder per format, compress, convert, PDF
  bgremove/              background removal: models, Apple Vision, mask refinement
  models.rs              model downloads (resume, SHA-256, delete)
  tools/                 the Image tools page
  updater/               automatic updates: schedule, states, when one may install (no UI)
  updates_panel.rs       the Settings card and the "Update ready" toast
  menubar.rs hotkeys.rs  menu bar icon, system-wide shortcuts
helpers/                 Swift helpers: screen capture, screenshots, Apple Vision; video.m, the decoder (built by build.rs)
patches/                 copies of dependencies with a fix of ours (see Cargo.toml)
scripts/                 bundle.sh (app and dmg), release.sh and publish.sh (updates), fetch-ffmpeg.sh
docs/                    design notes (start with state-machines.md) and the pictures in this README
```

Start with [`CLAUDE.md`](CLAUDE.md) for orientation (it's useful for people, not just AI assistants): where state lives, and debug-only `CLIPPER_*` switches that open the app in any state without clicking.

## Contributing

Issues and pull requests are welcome.

- **Before changing state**, read [`docs/state-machines.md`](docs/state-machines.md). Phases that exclude each other are one enum, never a set of booleans.
- **Keep logic testable:** the time mapping, layout math, spline geometry and renderer are pure modules with unit tests, so put new logic next to them, with a test.
- **Run `cargo test`** and make sure `cargo build` and `cargo build --release` have no warnings.
- **For UI changes**, a before/after screenshot in the pull request helps a lot.

## Credits and license

Clipper builds on open-source work:

- [FFmpeg](https://ffmpeg.org), bundled as separate `ffmpeg` and `ffprobe` programs (static builds by Martin Riedl, GPLv3). Source links and the license are in the app's Credits and inside `Clipper.app/Contents/Resources`.
- [whisper.cpp](https://github.com/ggerganov/whisper.cpp) via whisper-rs, for local captions (MIT).
- [U²-Net](https://github.com/xuebinqin/U-2-Net) (Apache-2.0) and [BiRefNet](https://github.com/ZhengPeng7/BiRefNet) (MIT) models for background removal, run by [ONNX Runtime](https://onnxruntime.ai) (MIT).
- [uiGradients](https://github.com/ghosh/uiGradients) and [WebGradients](https://github.com/itmeo/webgradients), so gradients saved in older versions still open (MIT).
- [Noto Color Emoji](https://github.com/googlefonts/noto-emoji), [Poppins](https://fonts.google.com/specimen/Poppins) and [Inter](https://rsms.me/inter/) (SIL Open Font License), and [Lucide](https://lucide.dev) icons (ISC).

The full list, with license texts, is under **Credits** in the app.

Clipper is released under the MIT License; see [LICENSE](LICENSE).
