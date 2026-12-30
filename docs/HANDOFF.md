# Captus handoff

Updated 2026-12-30 on main.

## State

Working build on Windows. `npm run build` and `cargo test --lib` pass (51 tests, 5 ignored). The release exe builds with `npm run tauri build -- --no-bundle` and lands in `src-tauri/target/release/captus.exe`. No installer, no signing, no release.

The repo is public since 2026-12-30. The site is the `site/` folder, published to GitHub Pages by `.github/workflows/pages.yml` on every push that touches it. No licence file yet: the owner has not chosen one.

Built:
- Region overlay: frozen screen, window or panel under the pointer, drag a region, magnifier, moving dashed border, guide lines, mouse wheel steps to the enclosing rectangle.
- Queue: every capture joins it. Three paste modes (file list, one after another, one stitched image). The pill has three views: full, count only, hidden (`paste.pill`).
- Queue on normal paste (`paste.auto_queue`, on by default): the whole queue sits on the clipboard and empties about 1.5 s after the user's own paste keystroke.
- Scrolling capture (`scroll.rs`, default Ctrl+Alt+S): wheel steps, frames joined by row signatures, pinned header and footer kept once, a magenta seam where a join failed, Esc stops. Tall results are cut into page-sized pieces on empty rows (`capture.split_tall`, on by default).
- Editor, recording through ffmpeg, text reading with the Windows recogniser.
- Settings: sidebar with seven sections, search, toggles. Every action takes keys or a mouse side button (X1, X2).
- Look: shared tokens in `src/shared/ui.css`, same family as Lectus.

## Confirmed by the owner by hand

- Mouse 4 as the region trigger; the overlay border and guides.
- Queue on normal paste into Claude Code in Orca.
- Scrolling capture of a long page, in one picture and in six readable pieces.

## Not checked by hand

- The faster scrolling capture and the seam marker (changed after his last test).
- The new settings look inside the real app (checked in a test browser only).
- Two screens or mixed scaling, tray clicks, the editor in the real window.
- Recording a full 3440x1440 screen ran at about 14 frames per second.
- macOS: never compiled.

## Known limits

- The receiving app can reorder files inside one paste. File numbers are right; "One stitched image" avoids it.
- Pixel panel detection (`capture.pixel_panels`) is off by default. It split every window and broke plain window picks. Keep it off unless reworked.
- A piece cut can land inside a diagram when no empty row is near.

## Next step

Owner feedback on the look and the scroll speed. Then more settings (theme, start with Windows, a shortcut for "capture last region"), an icon in the accent green, then compile on the Mac.

## Open questions

- Which licence.
- Installer and signing (costs money, owner decides).
- Not built: pin to screen, shots from a recording, auto blur of sensitive text, queue to the other computer.
