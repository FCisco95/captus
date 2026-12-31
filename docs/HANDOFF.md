# Captus handoff

Updated 2026-12-31 on main.

## State

Works on Windows. The macOS side now compiles, passes its tests and did the main jobs in a live test on an Apple silicon Mac (macOS 26, one Retina screen). It is not installed there yet: see "Next step".

Checks on 2026-12-31: `npm run build` passes; `cargo test --lib` on the Mac 62 passed, 6 ignored (they need permissions or files); a type check for Windows from the Mac passes. The changes have not been run on a Windows computer.

The repo is public. The site is `site/`, published to GitHub Pages on every push that touches it. It still says macOS is untested. No licence file yet.

New for macOS (`src-tauri/src/mac/`, `capture/macos.rs`):
- Pictures through ScreenCaptureKit, text through Vision, MP4 without ffmpeg (macOS 15). GIF needs ffmpeg.
- Menu bar icon with a menu, shortcuts and the queue count. No Dock icon.
- Settings: a Permissions page (Screen Recording, Accessibility) that opens by itself while one is missing, and "Open at login".
- Wheel and pinch made for a trackpad in the overlay and the editor.

New on both systems: "Capture last region" (default Ctrl+Alt+L).

## Tested live on the Mac, with synthetic input into a test window

- Overlay: covers the menu bar, picks a window, drag, Esc, focus returns. Opens in about 0.11 to 0.17 s.
- Mouse side button as the trigger; last region.
- Queue on normal paste: one shot as a picture, several as files, the pill goes away after.
- Text capture. MP4 and GIF through tests that record a corner of the screen.
- Scrolling capture: ran and gave five pieces. The joined picture itself was not looked at.

## Not checked on the Mac

- The permission page and prompts as an installed app (tests ran from a terminal that already had both permissions).
- Paste into Claude Code, a terminal, a browser. In one run a window click, a side-button drag and a last-region shot should have queued three shots; two arrived. The click also reached the test window, so the overlay was probably not up yet. Not explained: look at this first.
- The pill's looks, dragging it, dragging a shot out. The recorder bar. The editor and settings in the real window. The menu bar menu. Open at login.
- Two screens, mixed scaling.

## Not checked by hand on Windows

- The faster scrolling capture and the seam marker; the new settings look in the real app; two screens; tray clicks.
- Recording a full 3440x1440 screen ran at about 14 frames per second.

## Known limits

- The receiving app can reorder files inside one paste. "One stitched image" avoids it.
- Pixel panel detection (`capture.pixel_panels`) is off by default. Keep it off unless reworked. macOS has no panel detection, only windows.
- A piece cut can land inside a diagram when no empty row is near.
- macOS ties permissions to the exact build when the app is signed ad hoc: every new build needs them again.

## Next step

1. Owner decides how to sign the local Mac build. Tauri's plain bundle has a broken seal, so permissions may not stick.
2. Build with `npm run tauri build -- --bundles app`, sign, copy to `/Applications`, grant both permissions, restart.
3. Go through "Not checked on the Mac". Tests that send input take the keyboard, so run them only when the owner is away from the Mac. Dictation does not show up as key presses.

## Open questions

- Which licence. Installer and signing for release (costs money).
- Not built: pin to screen, shots from a recording, auto blur of sensitive text, queue to the other computer, a theme setting, start with Windows.
