# Captus

Take screenshots, queue them, paste them all in one go.

Captus is a small capture tool for people who feed pictures to AI tools all day. Capture six things, press paste once, and all six arrive.

Site: https://fcisco95.github.io/captus/

## What it does

- **Region capture.** The screen freezes, the window or panel under the pointer lights up, or you drag your own area. A magnifier and guide lines help with exact edges.
- **Queue.** Every capture joins a queue. Your normal paste sends the whole queue, as a list of files, one after another, or one stitched picture.
- **Scrolling capture.** Pick an area and Captus scrolls it and joins the frames. Long results are cut into page-sized pieces so an AI can still read them.
- **Editor.** Arrows, shapes, pen, highlighter, text, numbered steps, blur, pixelate, crop, undo.
- **Recording.** Record an area to MP4 or GIF (on Windows both need ffmpeg on PATH; on a Mac only GIF does, and MP4 needs macOS 15).
- **Text capture.** Read the text in an area with the recogniser built into Windows or macOS.
- **Your shortcuts.** Every action takes a key combination or a mouse side button.

## Privacy

Captus has no network code. No uploads, no telemetry, no account. Shots live in memory and temporary files are wiped.

## Status

Early build, used daily by its author. Windows works today. The macOS version builds and its main features work in first tests, but it has not had daily use yet. There is no installer yet, so you build it yourself.

## Build

You need Node, Rust 1.94 or newer and the Tauri 2 prerequisites.

```
npm install
npm run tauri build -- --no-bundle       # Windows
npm run tauri build -- --bundles app     # macOS 14 or newer
```

The program lands in `src-tauri/target/release/` (on a Mac in `bundle/macos/` there). macOS asks for two permissions, Screen Recording and Accessibility; the settings window explains both. For development use `npm run tauri dev`.

Engineering notes: `docs/ARCHITECTURE.md` and `docs/HANDOFF.md`.
