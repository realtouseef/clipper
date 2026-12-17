# Clipper: notes for agents and contributors

Rust + GPUI (gpui-kit) macOS screen recorder and screenshot editor. `cargo build`,
`cargo test` (needs ffmpeg/ffprobe on PATH), `scripts/bundle.sh` for the .app/.dmg.
`cargo build --features coreml` lets background removal try CoreML (GPU) before the CPU.

## Where state lives

Read `docs/state-machines.md` before adding or changing state. Phases that exclude each
other are one enum (`Stage`, `timeline::Gesture`, `webcam::LivePreview`, `cam_bubble::Feed`,
`editor::view::RenderState`, …), never a set of booleans. Debug builds print
`state invariant broken: …` on stderr when `Stage` and its data disagree.

- `src/theme.rs`: every design token (after the "Clipper desktop redesign" canvas). Dark only
  this release (`LIGHT` is kept for later): void (the page), surface, card, raised, pressed,
  line, text, text-soft, text-faint; neutrals carry no tint. One accent, orange `#FF6039`: the
  primary action, what's on or selected, progress, the recording dot. Ink text on it
  (`on_accent`); `accent_soft` is its hover. The brown hero band has its own set (`hero`,
  `hero_chip`, `hero_text`, `hero_line`). Deletes are `error` text on dark, never a second fill
  color. Type: Inter (static instances bundled) and "Inter Clipper Display" (`tk::display()`,
  tight tracking baked in, because GPUI has no letter spacing) for headlines and titles; sizes
  `T11`..`T46`. Radii: `R_STAGE` 28 (media), `R_PICTURE` 24 (the editor's preview),
  `R_PANEL` 20 (hero, stage, popovers), `R_TILE` 14 (cards, tiles, sliders), `R_CONTROL` 12
  (inputs, swatches); buttons, chips and tabs are `rounded_full`. Cards are flat; only popovers, the tool pill and overlays get the soft shadow.
  Views never hold a hex value or a raw size.
- `src/ui.rs`: the shared components. Page furniture: `page_header` + `page_title`, `hero` +
  `hero_eyebrow` + `headline` + `tile`/`tiles` (a row that scrolls sideways; `tiles_w` and
  `hero_fit` decide how much of it shows), `split_page`,
  `aside` (the column of cards), `setting_row`/`setting_link` with `ring_icon`, `info_card`, `tag`.
  Buttons: `primary_button` (the one orange pill per screen), `secondary_button`, `hero_button`
  (on the hero), `small_button` (on the page), `card_button` (on a card), `paper_button` (white),
  `disc_button`/`icon_button`, `tool_button`/`tool_icon_button`/`outline_button` (a toolbar over
  the timeline), `hero_disc_button`/`play_button` (playback), and `danger_button`/
  `danger_icon_button`/`danger_menu_item` for anything that deletes. Choices: `pill_tabs`,
  `wrap_tabs` (a narrow column), `segmented`, `choice_card`, `icon_choice`, `picker`, `chip`,
  `swatch`. Also `card`, `popover`/`menu`, `toast_pill`, `dialog`, `focusable` (the focus
  ring), `slider`/`slider_sized` (drag anywhere; the track is page color on a card, card color on
  the page). Kit buttons go through `ui::sized`. GPUI clips to rectangles: round the children of a
  rounded box yourself.
- `src/nav.rs`: the sidebar every window shares (a rail of icons below 1240 px) and the way other
  windows reach the main one (`nav::go`, `nav::with_main`). Library, Record, Image tools and
  Teleprompter are pages of the main window (`Screen` in `main.rs`); "Screenshots" is the Library
  with its filter set, and the screenshot editor is a window of its own with the same sidebar.
- `src/studio.rs` (the Record page), `src/edit_page.rs` (the editor: the brown stage with the
  preview, vertical or landscape, and playback under it; a column with a tab per `Panel`, where
  Captions opens on the transcript; the timeline across the page. While a take runs, is being
  prepared or failed, a hero says so instead), `src/export_page.rs` (Export:
  formats, settings, and the running export; a page, not a dialog), `src/teleprompter_panel.rs` (the
  Teleprompter page), `src/welcome.rs` + `src/permissions.rs` (the first-launch page: shown once,
  while Screen Recording isn't allowed). `src/art.rs` draws the hero tiles and the logo from
  `assets/art`; `src/mascot.rs` the app icon and the sidebar's mascot. The logo is one character,
  the cursor with a face: ink on orange (`assets/brand/mascot.svg`), orange on dark
  (`assets/art/logo.svg`), one color for the menu bar (`assets/brand/menubar.svg`).
- `src/control_bar.rs`: the recording bar. Its window follows its size (wider while paused, taller
  with the "webcam disconnected" notice). Resizing a GPUI window from its own update needs
  `window.bounds_changed(cx)` after the frame is set.
- Recordings live in `~/Library/Application Support/Clipper/recordings` (`recorder::working_root`)
  until exported; the save folder only gets exports. Older `~/Movies/Clipper/.sessions` are moved
  there at launch.
- `src/layout.rs`: output layout, the rects every layer asks for (`Layout::frame`). The webcam
  always fills its frame (`CamFrame::crop`, used by the preview and the export), never
  letterboxed; `cam_focus` picks the part that shows. Its handles on the preview are in
  `src/layout_panel.rs`.
- `src/home.rs`: the Library (start screen): scans recordings, exports and screenshots,
  background thumbnails cached in `~/Library/Caches/Clipper/thumbs`, virtualized masonry.
- `src/editing/`: trim/split/cut logic (pure, unit tested); everything downstream reads
  raw time through `EditList::source_to_output` / `output_to_source`.
- `src/cutting.rs`: the edit list wired into the app (undo, derived preview data).
- `src/island/`: the recording island (pill ⇄ teleprompter, never captured, never key):
  `spring` (fixed-step springs, one `MOTION` config), `machine` (states, choreography),
  `layout` (shapes, snap points), `platform` (window flags behind a trait), `view` (the
  window). `src/teleprompter/`: scripts store and the scroll engine; `src/teleprompter_panel.rs`
  is its page and the glue to `Clipper`. Island colors: `tk::island`. At the top-center snap the island docks: it hangs from the
  top edge of the screen as a notch (flat top, concave ears, `layout::outline`), drawn as a path.
- `src/redact.rs`: blur boxes (blur / pixelate / solid) that hide sensitive parts of a recording:
  a box in screen fractions (follows zooms) over a raw-time span; lanes, the preview patch and
  the ffmpeg pass (applied to the screen before the cursor); pure, unit tested. Saved as
  `redactions.json` next to the recording. `src/blur_panel.rs` is the editor glue: Blur row on
  the timeline, handles on the preview, the Blur tab (editor only).
- `src/imaging/`: still-image work shared by the editor's Export and the Image tools, pure and
  unit tested: `decode` (EXIF orientation applied, other color profiles converted to sRGB,
  HEIC and odd TIFFs through `imageio`), `codec` (one encoder per format: PNG via oxipng, JPG via
  jpeg-encoder, WebP via libwebp, TIFF, HEIC via ImageIO only, PDF), `pdf` (page geometry, JPEG
  passthrough, Flate + soft mask, merge), `compress` (never larger, never over the original),
  `exif`/`icc`/`resize`, `convert` (any picture to PNG, JPG, WebP, HEIC, AVIF, GIF, TIFF, BMP, ICO
  or PDF; AVIF/GIF/BMP/ICO through ImageIO where this Mac writes them; a file already in the
  format is left alone). Edited screenshots always go in as rendered (`editor::baked`).
- `src/bgremove/`: background removal. `Engine` (U²-Netp, BiRefNet lite, Apple Vision) behind
  the `Masker` trait; `onnx` (ort, CPU unless the `coreml` feature); `refine` (guided upsample,
  shift, feather, brushes, spill, compose; pure, tested); `vision` drives `helpers/vision.swift`.
  Models download through `models::Download::start_one` (resume, SHA256, delete).
- `src/tools/`: the Image tools page (Compress, Convert, Remove background, Merge to PDF), opened from
  the sidebar, the Library (Tools, Create, picked cards) and the editor (More → Remove
  background). While a recording is open it gets a window of its own. The larger preview
  (`Tools::big`, through `enlarge`) is the preview beside the settings, both as tall as the page,
  with the batch as a strip under it. `Tools::back` is the header's arrow: out of the larger
  preview, else to the editor the pictures came from, else to the Library.
  `redaction_tests.rs` proves redactions survive every tool; `perf.rs` holds the opt-in timings.
- `src/timeline.rs`: timeline UI and pointer gestures. `src/export.rs` + `src/composite.rs`:
  the ffmpeg render. `src/editor/`: the screenshot/image editor (`doc` model, `render`
  shared by canvas and export, `spline` arrow geometry, `merge` board layout; pure and
  unit tested; `view`/`panel` are the window).

## Driving the app without clicking (debug builds only)

The main window takes focus on launch; `CLIPPER_NO_ACTIVATE=1` opens it without stealing
focus (a covered window doesn't redraw, so screenshot it while visible).

| Variable | Effect |
|---|---|
| `CLIPPER_OPEN=<session dir>` (+ `CLIPPER_EXPORT=1`) | Open a saved recording (raw.mp4, cursor.csv, webcam.mp4, captions.json) in the editor, optionally on the Export dialog. |
| `CLIPPER_EDIT_DEMO=1` | With `CLIPPER_OPEN`: apply a few splits and a cut. |
| `CLIPPER_BLUR_DEMO=1` | With `CLIPPER_OPEN`: add a blur, a pixelate and a solid box (not saved), the first selected. |
| `CLIPPER_PANEL=<scene\|layout\|zoom\|captions\|output>` | Open the recording setup on a settings tab. |
| `CLIPPER_STUDIO=1` | Open the recording setup instead of the Library. |
| `CLIPPER_PAGE=<welcome\|screenshots\|tools\|teleprompter>` | Start on that page. (Any `CLIPPER_…` variable also keeps the first-launch page away.) |
| `CLIPPER_SIZE=WxH` | Initial window size (clamped to the 1100x680 minimum). |
| `CLIPPER_BG=<gradient\|animated\|image\|color>` | Pick a background type. |
| `CLIPPER_RATIO=16:9`, `CLIPPER_PLACEMENT=<circle\|square\|split>`, `CLIPPER_SPLIT=<0..1>`, `CLIPPER_FAKE_CAM=1` | Layout and a test-card webcam without a camera. |
| `CLIPPER_CAPTIONS=1`, `CLIPPER_CAP_MODEL=<id>`, `CLIPPER_FAKE_CAPTIONS=<session dir>` | Captions on, model, a long sample transcript (not saved). |
| `CLIPPER_SELECT=1` | Open the region selector. |
| `CLIPPER_DEMO=1` (+ `CLIPPER_EXPORT=1`) | Record ~9 s of the screen, pause/mute/stop, optionally open Export. Records the real screen. |
| `CLIPPER_BAR=<1\|paused\|lost>` | Show the recording control bar without recording: running, paused, or with the webcam disconnected. |
| `CLIPPER_SHOT=<full\|region\|window>` | Take a screenshot at launch. |
| `CLIPPER_CARDS=a.png,b.png` | Show the after-capture cards (bottom left) for those pictures. |
| `CLIPPER_EDIT=<image>`, `CLIPPER_EDIT_TOOL`, `CLIPPER_EDIT_SEL` | Open the image editor on a file, with a tool (its shortcut key, like `a`) or selection. |
| `CLIPPER_EDIT_EXPORT=1`, `CLIPPER_EXPORT_FORMAT=<png\|jpg\|heic\|tiff\|pdf\|webp>` | With `CLIPPER_EDIT`: open the Export popover, on a format (not saved). |
| `CLIPPER_EDIT_MENU=<more\|shortcuts>` | With `CLIPPER_EDIT`: open the header's "…" menu or the shortcuts popover. |
| `CLIPPER_NO_HEIC=1` | Act as if this Mac can't write HEIC (the option shows disabled). |
| `CLIPPER_TOOLS=<compress\|convert\|cutout\|pdf>` (+ `CLIPPER_TOOLS_FILES=a.png,b.jpg`) | Open the Image tools on a mode, with pictures. |
| `CLIPPER_MERGE=a.png,b.png` (+ `CLIPPER_MERGE_DIR=<dir>`) | Merge pictures into a new board and open it (in that folder, else the screenshots folder). |
| `CLIPPER_PRESET=<compare\|side\|single>` | Apply a merge preset when the editor opens. |
| `CLIPPER_BAR_CAPTURABLE=1` | Let screenshots capture the control bar and selector (normally hidden from capture). |
| `CLIPPER_KEEP=<dir>` | Tests keep their rendered output. |
| `CLIPPER_THEME=<light\|dark\|system>` | Override the saved appearance for this run. |
| `CLIPPER_ISLAND=<preview\|cycle\|end>` | Open the teleprompter preview at launch (`cycle` keeps morphing through the states; `end` shows "Saved" and leaves). Adds a sample script when there's none. |
| `CLIPPER_PROMPTER_FILE=<path>` | Use a scratch teleprompter store instead of the real one. |
| `CLIPPER_ISLAND_TRACE=1` | Print one line per island frame (state, shape, opacity, frame time). |
| `CLIPPER_ISLAND_PROBE=1` | Paint the island pure green (the capture tests look for it). |
| `CLIPPER_REDUCE_MOTION=1` | Act as if Reduce motion were on. |
| `CLIPPER_SNAPSHOT=<png>` (+ `CLIPPER_SNAPSHOT_DELAY=<ms>`) | With `cargo build --features snapshot`: render every window offscreen to PNGs and quit (main window to the path, others to `-1`, `-2`...). Needs no Screen Recording permission; works with the window covered. |
| `CLIPPER_SNAPSHOT_SCROLL=x,y,dy[,dx][;...]`, `CLIPPER_SNAPSHOT_CLICK=x,y[;...]`, `CLIPPER_SNAPSHOT_DRAG=x0,y0,x1,y1[;...]`, `CLIPPER_SNAPSHOT_KEYS=s;b;space;cmd-z` | With `CLIPPER_SNAPSHOT`: scroll, click, left-drag at window points, or press keys (typed into the focused field when nothing else takes them) before the capture. They go to the main window, or to the image editor with `CLIPPER_EDIT`, or the region selector with `CLIPPER_SELECT`. |

Copy a session to a scratch folder before opening it: the editor writes `edits.json` and
`preview/` next to the recording (the raw files are never modified).
