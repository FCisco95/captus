# Captus architecture

Captus is a tray app for Windows and macOS (Tauri 2, Rust, TypeScript with Vite, no UI framework). It takes screenshots, keeps them in a queue, and pastes the whole queue in one go. It also annotates, blurs, records and reads text. Windows was built first. The macOS code is in `src-tauri/src/mac/`, `capture/macos.rs` and the `macos` parts of each module.

Ideas come from ShareX, Shottr and CleanShot. No code does: ShareX is GPL-3.0, so nobody reads or ports its source.

## Hard rules

1. No network code (the socket file of `agent.rs` stays on this computer). No uploads, no telemetry, no update checks yet. Screenshots can hold confidential client screens.
2. Shots live in memory (`core::Store`), also the batch that left the queue last, for "Bring back last shots". A save folder is the user's choice. Temp files are allowed only for pasting, recording and the `captus` command, in a private folder under the system temp dir, and are wiped when the clipboard moves on, on clear and on exit. Files that were just pasted stay at least two minutes, because the receiving app may still read them.
3. Never log image content, clipboard content or recognised text.
4. Every finished capture goes through `core::deliver`. Nothing else adds capture results to the queue.
5. Rust does capture, clipboard, shortcuts and files. A webview only draws: selection over a frozen image, the editor canvas, small panels.

## How a capture flows

```text
shortcut / mouse button / tray        (hotkeys.rs, tray.rs)
  -> overlay::begin(app, Purpose)     (overlay.rs: freeze screens with capture::grab_all, open overlay-<n> windows)
  -> user hovers a window or drags    (src/overlay/)
  -> overlay crops the frozen image
       Purpose::Shot   -> core::deliver(app, image, Origin)  -> queue, clipboard, maybe editor
       Purpose::Text   -> ocr::recognize(&image) -> clipboard::write_text
       Purpose::Record -> recording::start(app, rect)
paste shortcut -> queue::paste_all(app) -> clipboard::write_files / write_image + clipboard::send_paste
```

## Modules and owners

Each area has one owner. Edit only your own files. The scaffold owns `core.rs`, `lib.rs`, `src/shared/api.ts` and this file.

| Area | Rust (`src-tauri/src/`) | Frontend | Window label |
|---|---|---|---|
| capture | `capture/` (`mod.rs`, `windows.rs`, `macos.rs`), `overlay.rs` | `src/overlay/`, `overlay.html` | `overlay-<n>` |
| queue | `queue.rs`, `clipboard.rs` | `src/pill/`, `pill.html` | `pill` |
| editor | `editor.rs` | `src/editor/`, `editor.html` | `editor` |
| shell | `tray.rs`, `hotkeys.rs`, `config.rs` | `src/settings/`, `settings.html` | `settings` |
| agent | `agent.rs`: the `captus` command and its socket (macOS) | | |
| library | `library.rs`: saved shots, their names, and old ones to the Trash | | |
| note | `note.rs`: a line of text above a shot | `src/note/`, `note.html` | `note` |
| recording | `recording.rs`, `ocr.rs` | `src/recorder/`, `recorder.html` | `recorder` |

Shared files, and the only way to touch them:

- `lib.rs`: add your commands on new lines directly under your `// [commands:<area>]` marker. Nothing else.
- `Cargo.toml`: add crates on new lines directly under your `# [deps:<area>]` marker. Windows API features go into the one shared `windows` feature list (the crate is pinned to 0.61; add the features you need, keep the list sorted).
- `config.rs`: the shell owner owns it. Others may add a field to their own section struct, with a default.
- `capabilities/default.json`: add a permission line when a window needs it.
- Make these edits small and exact (one `Edit` with a unique anchor), because other builders edit the same files at the same time.

## Contracts between modules

These functions already exist as stubs. Keep the signatures; fill in the bodies. Call other areas only through them.

| Function | Owner | Called by |
|---|---|---|
| `core::deliver(app, image, origin) -> u64`, `core::store(app)`, `core::changed(app)`, `core::png_bytes(&image)` | scaffold | everyone |
| `capture::monitors()`, `grab_monitor(id)`, `grab_all()`, `grab_rect(rect)`, `windows()` | capture | overlay, recording |
| `overlay::begin(app, Purpose)`, `overlay::fullscreen(app)`, `overlay::last_region(app)` | capture | shell, recording |
| `clipboard::write_image`, `write_text`, `write_files`, `send_paste` | queue | core, capture, recording |
| `queue::paste_all(app)`, `queue::clear(app)` | queue | shell |
| `editor::open(app, shot_id)` | editor | core, queue pill, shell |
| `recording::toggle(app)`, `start(app, rect)`, `stop(app)`, `is_recording(app)` | recording | shell, overlay |
| `ocr::recognize(&image) -> String` | recording | overlay, editor |
| `recording::notice(app, near, message)`: show a failure in the recorder bar | recording | overlay, scroll |
| `config::get(app)`, `config::set(app, config)` | shell | everyone |
| `tray::open_settings(app)` | shell | lib |
| `hotkeys::apply(app, &config)` | shell | config |

Events: `queue-changed` (payload `ShotMeta[]`), `config-changed` (payload the config). Frontend calls shared by all windows are in `src/shared/api.ts`. A window calls its own area's commands, plus the shared ones.

A dictation app also pastes: it fills the clipboard, presses Cmd+V, and may lose the shots that were there. `queue::user_pasted` tells such a paste by the process that sent it and puts the queue back on the clipboard. On Windows the key hook ignores keys sent by programs.

Old saved shots go to the Trash only if they carry the plain automatic name. "Captus kept ..." and renamed files stay. `agent.rs` leaves out windows on the user's list with `capture::grab_rect_without`; the user's own captures never do.

"Hide secrets" in the editor: `editor_secrets` calls `ocr::find_secrets`, with the rules in `ocr/secrets.rs`. The page gets only boxes, never the text. Covered secrets are flat boxes, drawn above every blur.

Settings: every save also writes `config.json.last`. A damaged file is kept as `config.json.bad` and repaired field by field; if the list of hidden apps was hurt, the `captus` command goes off.

Window permissions are in `src-tauri/capabilities/`: `default` is events only, the others name single windows. A page that uses a new Tauri window call needs its permission there, or the call fails at run time. What the app keeps is in `docs/PRIVACY.md`; update it when that changes.

Coordinates are always physical pixels of the virtual desktop (`capture::Rect`). Convert to logical pixels only at the window edge.

## macOS

- macOS counts in points. `mac::to_virtual` and `mac::to_points` are the only converters; `mac/mod.rs` lays the screens out as one desktop in pixels.
- `mac/permissions.rs`: Screen Recording and Accessibility, and opening at login. Screen Recording works only after a restart of the app.
- `mac/input.rs`: one event tap for side buttons, the user's own paste and Esc, and the sending of keys and wheel steps. Captus marks its own events so the tap skips them.
- `mac/mice.rs`: tells a key typed by a mouse from one typed on a keyboard, through two calls Apple does not document. They are looked up at run time, so only this feature depends on them.
- `mac/clipboard.rs`, `mac/ocr.rs`, `mac/record.rs`: pasteboard, Vision, and recording with ScreenCaptureKit frames written by AVAssetWriter. The ready-made SCRecordingOutput cuts off a still ending.
- `capture/macos.rs` keeps its ScreenCaptureKit filters until the screens or Captus's own windows change. Listing them again is slow after a pause.
- The overlay waits at 1% opacity, not 0: macOS does not draw a window nobody can see.

## Building while others build

- `npm run build` checks the frontend. `cargo check` (in `src-tauri`) checks Rust. `cargo test --lib` runs unit tests.
- Several builders share one `target` folder, so cargo waits for its lock. That is normal.
- If the check fails in a file you do not own, another builder is mid-edit. Wait a minute and retry. Do not fix or revert their file. If it still fails after three tries, note it in your report.
- Do not run `git add`, `git commit` or `git push`. The lead session commits.
- Keep Rust 1.94 working: after adding a crate run `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo check`.

## Not built yet

Pin to screen, the "scroll and capture this app" helper, sending a queue to another computer, accounts, signed installers, auto-update.
