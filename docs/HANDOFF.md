# Captus handoff

Updated 2026-12-30 on main.

## State

First working build on Windows, made in one day by five parallel builders on the contracts in `docs/ARCHITECTURE.md`. `npm run build`, `cargo check` and `cargo test --lib` pass (41 tests, 4 ignored). The release exe builds with `npm run tauri build -- --no-bundle` and lands in `src-tauri/target/release/captus.exe`. No installer, no signing, no release.

Built:
- Region overlay: frozen screen, window or panel under the pointer, drag a region, magnifier, release confirms (hold Shift on release to adjust). Full screen and "last region" exist.
- Queue: every capture joins it; one shortcut pastes all. Three modes (file list, one after another, one stitched image). A small pill shows the queue and never takes focus.
- Editor: arrows, shapes, pen, highlighter, text, numbered steps, blur, pixelate, crop, undo. Enter saves back into the queue.
- Tray, settings window, global shortcuts, mouse 4 and 5 through a low-level hook.
- Recording a rectangle to MP4 or GIF through ffmpeg on PATH, with a stop bar kept out of the picture.
- Text reading with the recogniser built into Windows, on this computer only.

Default shortcuts: region Ctrl+Alt+A (and mouse 5), full screen Ctrl+Alt+F, paste queue Ctrl+Alt+V, clear queue Ctrl+Alt+X, record Ctrl+Alt+R, capture text Ctrl+Alt+T.

## Checked only by scripts, not by hand

- Overlay on one 3440x1440 screen at 100% scale. Two screens and mixed scaling: only the crop maths is tested.
- Pasting a queue into a real app (Claude desktop, a browser, a terminal). Windows Terminal takes one file from a file list, so terminals get paths as text or Alt+V.
- Physical mouse 4 and 5, tray clicks, the editor inside the real app window.
- Recording a full 3440x1440 screen ran at about 14 frames per second (gdigrab limit); 1080p held 30.
- macOS: never compiled. The Mac code is written to the same contracts and is untested.

## Confirmed by the owner by hand (2026-12-30)

- Mouse 4 as the region trigger, recorded in Settings (any action can take keys or a side button).
- The overlay with the moving dashed border and guide lines.
- Queue on normal paste: three captures, one Ctrl+V into Claude Code in Orca, all three landed and the queue emptied. The three arrived as 02, 01, 03, so the order inside one paste is not yet proven.

Added the same day: queue on normal paste (`paste.auto_queue`, a keyboard hook that only looks for the paste shortcut), pill views full, count only and hidden (`paste.pill`), tray switches for both.

## Next step

Check the order of shots inside one paste. Then the owner's next wishes, then compile on the Mac.

## Open questions

- Which paste mode should be the default per app.
- No shortcut is bound to "capture last region" yet.
- Not built: scrolling capture, pin to screen, the "scroll and capture this app" helper, queue to the other computer, accounts, installer, updates.
