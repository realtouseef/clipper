# Island: manual capture and focus checklist

Run on each supported OS before a release. The automated part is
`cargo build && cargo test island::capture_tests -- --ignored --nocapture --test-threads=1`
(needs Screen Recording permission for the terminal).

## macOS

Setup: a script in Settings › Output › Teleprompter, countdown 3 s.

1. **Recording.** Record the full screen for ~10 s. During it: expand and collapse the
   island (click the pill, the collapse button, ⌥⇧T), drag it to each snap point and to the
   middle of the screen, pause and resume. Open the recording: the island is in no frame.
2. **Region and window.** Record a region that contains the island's spot. Not in the clip.
3. **Screenshots.** Take a full, region and window screenshot with Clipper while the island
   is up. Not in any of them.
4. **Other tools.** With the island up, take ⌘⇧3 and ⌘⇧5 screenshots and a QuickTime screen
   recording. The island should be missing (macOS honors `NSWindowSharingNone`); note the
   macOS version if it shows.
5. **Focus.** Start recording with TextEdit frontmost and the cursor in a document. Click the
   pill, click every control, scroll the script with the wheel, drag the island. Type: the
   text still goes to TextEdit and TextEdit stays the active app (its menu in the menu bar).
6. **Click-through.** Click just outside the island's shape (inside its transparent window):
   the click reaches the app below.
7. **Hotkeys.** With another app focused: ⌥⇧T expand/collapse, ⌥⇧Space play/pause, ⌥⇧= faster,
   ⌥⇧- slower, ⌥⇧R back 5 s, ⌥⇧0 start over. Each lights its control's ring.
8. **Multiple displays.** Record the second display: the island appears at the top center of
   that display; drag it to its corners, it stays fully on that display; its position there is
   remembered separately from the main display's.
9. **Reduce motion.** System Settings › Accessibility › Display › Reduce motion on: states
   cross-fade (no springs, no overshoot).
10. **Preview.** Settings › Preview teleprompter: the island shows with the script scrolling;
    Escape closes it; it's absent from a screenshot taken meanwhile.

## Windows

The app doesn't build for Windows yet (its recorder and hotkeys are macOS code). The island's
Windows behavior is written against the same trait (`island::platform`, `WDA_EXCLUDEFROMCAPTURE`,
`WS_EX_NOACTIVATE`, `WS_EX_TRANSPARENT`); run steps 1–7 there once the app builds.
