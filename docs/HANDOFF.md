# Captus handoff

Updated 2026-12-31 on main.

## State

Works on Windows. The macOS side now compiles, passes its tests and did the main jobs in a live test on an Apple silicon Mac (macOS 26, one Retina screen). It is installed there in `/Applications`, signed with a self-signed certificate; the owner opened it and its key and mouse watcher runs, so Accessibility is allowed.

Checks on 2026-12-31: `npm run build` passes; `cargo test --lib` on the Mac 110 passed, 9 ignored (they need permissions or files); a type check for Windows from the Mac passes. The changes have not been run on a Windows computer.

The repo is public. The site is `site/`, published to GitHub Pages on every push that touches it. It still says macOS is untested. No licence file yet.

New for macOS (`src-tauri/src/mac/`, `capture/macos.rs`):
- Pictures through ScreenCaptureKit, text through Vision, MP4 without ffmpeg. GIF needs ffmpeg.
- Menu bar icon with a menu, shortcuts and the queue count. No Dock icon.
- Settings: a Permissions page (Screen Recording, Accessibility) that opens by itself while one is missing, and "Open at login".
- Mouse buttons that type keys (`mac/mice.rs`): some mice send Ctrl+V or Ctrl+C for their side buttons instead of a button number. The recorder stores such a press as "Key:<modifiers>:<code>", and only that mouse triggers it; the same keys on a keyboard still work as usual. The owner confirmed it with a real mouse.
- "Paste, like Cmd+V" as an action for a mouse button (`queue::paste_clipboard`): a button that types Ctrl+V pastes only in terminals on a Mac.
- Wheel and pinch made for a trackpad in the overlay and the editor.

- `captus` command (`agent.rs`): shot, text, ask, queue, saved, windows. Off by default. Shots go to a private temp folder for a day, or to the saved shots with `--keep`.

- Shots survive dictation: a dictation app fills the clipboard, presses Cmd+V and puts back only text. Captus notices and puts the queue back (`queue::user_pasted`).
- "Never show Claude": windows on that list, and notifications, are left out of what the `captus` command sees. Checked with `a_hidden_window_is_not_in_the_picture`.

New on both systems: notes on shots (Ctrl+Alt+N, `note.rs`), old saved shots to the Trash (`library.rs`, off by default), "Capture last region" (Ctrl+Alt+L), "Bring back last shots" (Ctrl+Alt+B), "Open saved shots" in the menu, dated names for saved files.

Hardening round on 2026-12-31 (five areas, each reviewed), all of it checked by tests and reading, not on screen:
- Editor: "Hide secrets" (S) covers keys, passwords, cards, emails and recovery phrases. Look before sending: it misses a password on the line below its label.
- Queue: pasted shots leave at once; a capture right after a paste no longer brings them back; pasted files stay two minutes. Captus waits 600 ms after a paste before it writes the clipboard (a chosen value).
- Recording: one that ends by itself is kept. Overlay: closes on a screen change, after 4 s without a picture, or when a capture shortcut is pressed again. Failures show in the recorder bar.
- Settings survive a damaged file; each shortcut row says why it fails. The install script puts the old app back if anything fails.
- `captus`: private socket, limits for callers, hidden windows checked before and after each picture. Strict content policy and fewer window permissions. `docs/PRIVACY.md`.

## Confirmed by the owner on the Mac

- The installed app: a mouse side button opens the capture, and the shot pastes into Claude Code in Orca.
- The front mouse button pastes through "Paste, like Cmd+V" (2026-12-31).
- Both permissions survived the first update signed with the same certificate.

## Tested live on the Mac, with synthetic input into a test window

- Overlay: covers the menu bar, picks a window, drag, Esc, focus returns. Opens in about 0.11 to 0.17 s.
- Mouse side button as the trigger; last region.
- Queue: three shots and one paste, seven rounds, all arrived in order. Also into Terminal (three paths) and Chrome (three files). "Paste queue" works.
- Editor: draw, blur, number, text, undo, redo, save, Done. Recorder bar and menu bar icon look right.
- Scrolling capture: 99 lines, each once and in order. Text capture.
- Recording: a still screen keeps its full length (test `a_still_screen_keeps_its_length`).
- `captus` command: everything but `ask`, 0.03 to 0.35 s.

## Not checked on the Mac

- `captus ask`; the keyboard going back to the last app after the editor or the settings close; "Bring back last shots"; Stop in the recorder bar. Written, not yet tried on screen.
- Moving and shrinking the pill. The settings pages. The menu bar menu. Open at login.
- Two screens, mixed scaling.

- From the hardening round: Hide secrets in the real window; two fast pastes; a capture right after a paste; capture then dictation at once; Copy all then Cmd+V; Bring back with a note; stitched mode; a recording stopped by "Stop sharing"; the messages in the recorder bar; closing the editor and the note, and dragging the recorder bar, under the new window permissions.

## Not checked by hand on Windows

- The faster scrolling capture and the seam marker; the new settings look in the real app; two screens; tray clicks.
- Recording a full 3440x1440 screen ran at about 14 frames per second.

## Known limits

- The queue has no size limit: about 31 MB of memory for a full Retina screen.
- A note added while the same shot is open in the editor is lost when the edit is saved.
- Text copied within about 6 s after a dictation can be replaced by the queue.
- Any capture shortcut closes an open overlay, also a different one.
- The receiving app can reorder files inside one paste. "One stitched image" avoids it.
- Pixel panel detection (`capture.pixel_panels`) is off by default. Keep it off unless reworked. macOS has no panel detection, only windows.
- A piece cut can land inside a diagram when no empty row is near.
- Tauri's plain macOS bundle has a broken seal. Sign every build with the same certificate, or macOS asks for the permissions again.

## Next step

1. For each new build on the Mac: `npm run install:mac`. It refuses while shots wait in the queue.
2. Go through "Not checked on the Mac". Tests that send input take the keyboard, so run them only when the owner is away from the Mac. Dictation does not show up as key presses.

3. Then, in this order: keep a note that is added while the shot is open in the editor; run this version on the Windows PC; a memory limit for the queue.

## Open questions

- Which licence. Installer and signing for release (costs money).
- Not built: pin to screen, shots from a recording, queue to the other computer, a theme setting, start with Windows, the `captus` command on Windows, dragging a shot out of the queue, finding an old shot by its text (it would mean storing that text, which the privacy rules forbid today).
