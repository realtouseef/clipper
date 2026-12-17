# State machines

Every piece of Clipper state that moves through phases, where it lives, and how it's
encoded. The rule: **one enum when the phases are exclusive**, so impossible combinations
can't be written down; separate fields only when they truly vary independently.

When you add state, check this list first. If a new `bool`/`Option` only makes sense
together with another one, it's a state machine: make it an enum (or one `Option` of a
struct) and add it here.

## Explicit (enums)

| Machine | Type | States | Notes |
|---|---|---|---|
| App lifecycle | `Stage` (`src/main.rs`) | Idle → Starting → Recording → Processing → Review ⇄ Exporting, Error | Transitions and invariants are documented on the type. Debug builds log broken invariants (`Clipper::stage_violations`). |
| Main window page while idle | `Screen` (`src/main.rs`) | Welcome(access), Library, Studio, Tools, Teleprompter | Only read in `Stage::Idle`; every other stage shows the editor (or the Export page while `export.open`). `reset` returns to Library. Welcome carries what each permission was last read as (`welcome::Welcome`), and is only entered at launch; the sidebar's "Screenshots" is Library with its filter set. |
| Column at the right (Record, editor) | `Panel` (`src/main.rs`) | Overview, and one per group of settings | On the Record page Overview is the page's own cards; the rest open from there and lead back. In the editor each one is a tab: Overview is the Captions tab (the transcript), and Captions, its settings, opens from there and leads back. |
| Header popover, Settings card | `HeaderMenu` (main window and `editor::view`) | None, More, Shortcuts, Settings (main window only) | One popover at a time; the discard dialog is `confirm_discard`. Settings opens from the sidebar's gear, on any page. |
| Automatic update | `updater::state::State` | Idle{offered}, Checking{asked}, Downloading{release, percent, asked}, Ready(release), Failed(problem), UpToDate | Pure `next(state, event)`, unit tested. `asked` is "Check now": only then do offline and feed errors show. A failed automatic check goes back to Idle. Ready leaves only through `Updater::apply`, which asks the gate (`updater::gate::may_apply`) with what `Clipper::busy` says is going on. |
| Tool pill flyout | `editor::view::Flyout` (in an `Option`) | none, Shapes, More | More holds the groups that don't fit the stage width. |
| Library overlay | `home::Overlay` | None, Create, Menu(path), Rename(path) | One menu or dialog over the grid at a time. |
| Library thumbnail | `home::Slot` (per item) | Loading, Ready, Failed | At most 4 in flight; Ready ones far from view are released. |
| Library delete | `home::Deleted` (in an `Option`) | none / waiting out the 5 s undo | A new delete finishes the previous one. |
| Pointer gesture (main window) | `timeline::Gesture` | None, Seek, Zoom, Blur, BlurBox, Trim, Cam, CamSize, Split, Knob | One gesture at a time. `Blur` drags a blur box's span on the timeline, `BlurBox` moves it, or resizes it by a corner (both axes) or an edge (one axis), on the preview (`redact::BoxDrag`, `redact::Grip`); both save `redactions.json` on release. `Cam` moves the floating webcam, `CamSize` resizes it by a corner (`Layout::resize_cam`; the opposite corner stays put), `Split` drags the edge between a split webcam and the screen (`Layout::set_split_edge`). `Trim` carries the edit from before the drag, which becomes a single undo step on release (`finish_gesture`). `holds_playback()` pauses preview playback and audio. |
| Idle webcam preview | `webcam::LivePreview` | Off, Running(Live), Failed | `Failed` sticks (no retry loop against a denied camera) until the device or switch changes (`restart_live`). Stopped whenever the window is closed. |
| Recording webcam bubble | `cam_bubble::Feed` | Waiting{until}, Running{live, since} | Retries a failed or frozen feed; waits after the webcam is switched back on. |
| Caption being typed | `captions_panel::CaptionEdit` (in an `Option`) | none / editing line i | The text field and the subscription that saves it on Enter or blur live and die together. |
| Export in progress | `export_page::Running` (in `Option`) | none / running {job, formats} | Set exactly while `Stage::Exporting`. |
| Editor canvas rendering | `editor::view::RenderState` | Idle, Running{draft, again} | One background render at a time; changes during a render queue one more; a draft (during a drag) is redone at full resolution after. Unit tested. |
| Video edit | `editing::EditList` + `editing::History` | kept segments; undo/redo stacks | Pure logic, unit tested. Saved as `edits.json` next to the recording. |
| Opening a recording | `Clipper::opening` (a task in an `Option`) | None, Some | The page on screen stays while it runs (about a tenth of a second); past 300 ms `Stage` goes to `Processing`, so the editor says it's getting ready. Starting a recording drops it. A second open while it runs is ignored. |
| The main loop's pace | `Clipper::next_beat` (computed, not stored) | 33 ms, 100 ms, 250 ms | What moves on screen, what only counts, and nothing. `pulse::ring` ends a sleep early. `beat` is the sleep going on, so `render` can tell that something started to move. |
| Frame decoding | `frames::FrameCache` (one each for the screen, webcam, timeline and zoom picker, in `reel::Reel`) | want list → decoded frames | Background worker; the UI lists the frames it wants, most urgent first, and says how many of them are on screen. Only those ring the main loop when they're ready. Nothing wanted: the worker sleeps, and its decoder is let go of after 1.5 s. |
| Region selector result | `selector::Then` | Set, Go | Keep the area for later, or record (capture) it right away. `region::Aspect` (Free, 16:9, 9:16) holds the selection's shape. |
| Region selector, editor drags | `selector::Drag`, `editor::view::Drag` | per-gesture enums | Already explicit. |
| Image tools mode | `tools::Mode` | Compress, Convert, Cutout, Pdf | One page; switching mode starts what that mode needs (`Tools::schedule`). |
| Picture compression | `tools::Job` (per item) | Idle, Running(rev), Done(rev, outcome), Failed(rev, error) | Keyed by the settings revision: a settings change bumps `compress_rev` and stale results are redone (debounced 300 ms), the selected picture first. |
| Picture conversion | `tools::Job` (per item, `Item::converted`) | Idle, Running(rev), Done(rev, outcome), Failed(rev, error) | As compression, with its own `convert_rev`. A file already in the target format is `Done` with `already` (nothing to save). The compare pair carries its mode, so Compress and Convert results never stand in for each other. |
| Picture background removal | `tools::Cut` (per item) | Idle, Running, Ready(mask, strokes, undone), Failed | Brush strokes and their redo stack live with the mask; the original is never changed. Switching engine resets every item to Idle. |
| Cutout preview render | `tools::PreviewState` | Idle, Running{again} | One render at a time; a change during a render asks for one more (like `RenderState`). |
| Image tools background work | `tools::Batch` (in an `Option`), `tools::PdfJob` (in an `Option`) | none / running {cancel, done, total} | One batch at a time (compress, cut out, save all) with Cancel; failures don't stop it. The PDF write is separate. |
| Library pick | `home::Library::picked` | ordered list of picked pictures | ⌘/⇧-click or the card's check; while picking, a click picks instead of opening. The order is the PDF page order. Esc clears. |
| After-capture card | `screenshot::cards::Card::leaving` | None, Some(since) | Set once its time is up; it fades and the next tick removes it. The countdown stops under the pointer, the fade doesn't. |
| Recording island | `island::machine::State` | Hidden, Countdown{at, secs}, Compact, Teleprompter, Paused{expanded}, Ended{at} | Pure transition function `next(state, event, script, now)`; any event in any state, mid-animation included. Unit tested. |
| Island content | `island::machine::Face` (`shown` in `island::view::Island`) | None, Countdown, Compact, Prompter, Saved | Lags the state while the shape morphs: `choreograph` fades the old content out (holding the shape while shrinking) and reveals the new one near its width. Unit tested. |
| Island press | `island::view::Press` (in an `Option`) | none / pressed (`Held`: the island or its speed slider; moved: click or drag) | A drag of the island ends in a snap point or a free spot (`layout::choose_anchor`), saved per display. |
| Teleprompter scroll | `teleprompter::scroll::Scroller` | word position + playing | Advanced by the recording clock (stands still while paused); the layout maps words to pixels. Unit tested. |

## Independent on purpose (left as separate fields)

| State | Why it's not one machine |
|---|---|
| Model download (`download`) and transcription (`stt`) | They run at the same time (you can download another model while transcribing). `cap_error` is the shared last-error slot. |
| Export estimate (`estimate`) and estimating (`estimating`) | Both at once is meaningful: the old sizes stay visible while new ones are worked out. |
| Editor export estimate (`editor::view::Estimate` `want` / `have`) | Same reason: the last size stays visible, marked "updating", while the one for the new settings or edit is computed. |
| Model download (`tools.download`) and cutouts | A model can download while other pictures are compressed or cut out with an installed engine. |
| Larger preview (`Tools::big`) and `Tools::brush` | Comparing uses the larger preview without a brush. A brush needs it, though: both change through `Tools::enlarge`, and closing the preview puts the brush down. |
| `playing` and `audio_restart` | `audio_restart` is a one-shot "restart audio at the playhead on the next tick" signal, not a phase. |
| `updater::gate::Saving` (a counter) and the update's state | Files being written in the background hold updates back; several can be written at once, in any window. Take a `Saving::start()` guard into any new detached save. |
| Background ffmpeg runs (`children`: running, work files, `quitting`) | Exports, estimates and previews can run side by side, so it's a list and not a phase. `quitting` is set once, by `children::quit`, and never cleared: nothing starts after it. |
| "Later" on the update toast (`Updater::later`) | Hides the toast until the next launch. The update stays Ready and the dot stays. |
| `shot_busy` | A single busy flag across the screenshot steps (delay, selection, capture). |
| `prompter_on` | Whether this session uses the teleprompter; independent of which script is active. Off at launch (never saved), so an old script doesn't show up uninvited. The island reads `Clipper::prompter_script()`, which is `None` while off; a recording opens the island (and its countdown) only when that is `Some`. |
| Recording bar size (`ControlBar::size`) and `alert_seen` | The size is what the window was last given; it follows the paused and webcam-lost states read from `Clipper`. `alert_seen` is "OK was pressed", cleared when the webcam comes back. |
| Menu bar presence (`menubar::window_hidden`) | A global fact read by the camera, microphone meter and animation code to stay off while the window is closed. |
| Selections (`selected` zoom, `blur_sel` blur box, `edit_sel` segment, `cap_selected`) | Different lists; clearing one doesn't imply the others. Selecting a blur box clears the zoom and segment selections (`select_blur`), and the other way round. |

## Checking

- `cargo test` covers the pure machines (`updater::state`, `editing`, `RenderState`, frame cache, captions remapping).
- Run a debug build (`cargo run`) and watch stderr for `state invariant broken:` lines.
