# Captus handoff

Updated 2026-12-31 on main.

## State

Works on Windows. The macOS side now compiles, passes its tests and did the main jobs in a live test on an Apple silicon Mac (macOS 26, one Retina screen). It is installed there in `/Applications`, signed with a self-signed certificate; the owner opened it and its key and mouse watcher runs, so Accessibility is allowed.

Checks on 2026-12-31: `npm run build` passes; `cargo test --lib` on the Mac 64 passed, 6 ignored (they need permissions or files); a type check for Windows from the Mac passes. The changes have not been run on a Windows computer.

The repo is public. The site is `site/`, published to GitHub Pages on every push that touches it. It still says macOS is untested. No licence file yet.

New for macOS (`src-tauri/src/mac/`, `capture/macos.rs`):
- Pictures through ScreenCaptureKit, text through Vision, MP4 without ffmpeg (macOS 15). GIF needs ffmpeg.
- Menu bar icon with a menu, shortcuts and the queue count. No Dock icon.
- Settings: a Permissions page (Screen Recording, Accessibility) that opens by itself while one is missing, and "Open at login".
- Mouse buttons that type keys (`mac/mice.rs`): some mice send Ctrl+V or Ctrl+C for their side buttons instead of a button number. The recorder stores such a press as "Key:<modifiers>:<code>", and only that mouse triggers it; the same keys on a keyboard still work as usual. The owner confirmed it with a real mouse.
- Wheel and pinch made for a trackpad in the overlay and the editor.

New on both systems: "Capture last region" (default Ctrl+Alt+L).

## Confirmed by the owner on the Mac

- The installed app: a mouse side button opens the capture, and the shot pastes into Claude Code in Orca.
- Both permissions survived the first update signed with the same certificate.

## Tested live on the Mac, with synthetic input into a test window

- Overlay: covers the menu bar, picks a window, drag, Esc, focus returns. Opens in about 0.11 to 0.17 s.
- Mouse side button as the trigger; last region.
- Queue on normal paste: one shot as a picture, several as files, the pill goes away after.
- Text capture. MP4 and GIF through tests that record a corner of the screen.
- Scrolling capture: ran and gave five pieces. The joined picture itself was not looked at.

## Not checked on the Mac

- Paste into a plain terminal and a browser. In one run three shots were expected and two arrived. From the log and the code: the click came before the overlay was up, so it went to the test window, and the side button then found that first overlay still open. No shot was lost. That was a debug build before opening was made faster; run it again to confirm.
- The pill's looks, dragging it, dragging a shot out. The recorder bar. The editor and settings in the real window. The menu bar menu. Open at login.
- Two screens, mixed scaling.

## Not checked by hand on Windows

- The faster scrolling capture and the seam marker; the new settings look in the real app; two screens; tray clicks.
- Recording a full 3440x1440 screen ran at about 14 frames per second.

## Known limits

- The receiving app can reorder files inside one paste. "One stitched image" avoids it.
- Pixel panel detection (`capture.pixel_panels`) is off by default. Keep it off unless reworked. macOS has no panel detection, only windows.
- A piece cut can land inside a diagram when no empty row is near.
- Tauri's plain macOS bundle has a broken seal. Sign every build with the same certificate, or macOS asks for the permissions again.

## Next step

1. For each new build: `npm run tauri build -- --bundles app`, then `codesign --force --timestamp=none --identifier app.captus.desktop --sign "Captus Local Signing" <Captus.app>`, then copy it to `/Applications`. Quit the running Captus first: opening the app again only brings the running one forward. Then delete the copy in `src-tauri/target`, so only one is left.
2. Go through "Not checked on the Mac". Tests that send input take the keyboard, so run them only when the owner is away from the Mac. Dictation does not show up as key presses.

## Open questions

- Which licence. Installer and signing for release (costs money).
- Not built: pin to screen, shots from a recording, auto blur of sensitive text, queue to the other computer, a theme setting, start with Windows.
