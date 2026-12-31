# AGENTS.md: Captus

Captus: screenshot, queue and paste tool for Windows and macOS (Tauri 2, Rust, TypeScript). Strategy and the plan live in the owner's private notes, not here. This repo is public: keep private details out of it.

## Rules that always hold
- No network code, no uploads, no telemetry. Screenshots can show confidential client screens.
- Never log or store image content, clipboard content or recognised text. Shots stay in memory and temp files are wiped, unless the user turned on a save folder. The `captus` command (`agent.rs`) is off by default and talks over a local socket file, never a network.
- Take ideas from ShareX, Shottr and CleanShot, never code. Do not read ShareX source (GPL-3.0).
- Only `main`. No branches, worktrees or pull requests. Commit only the paths you changed.
- Ask before publishing a release, signing anything, or spending money.

## Commands
- Run it: `npm run tauri dev`.
- Check the frontend: `npm run build`. Check Rust: `cargo check` and `cargo test --lib` in `src-tauri`.
- The installed Rust is 1.94. New crates must resolve for it: `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo check`.
- Install on the Mac: `npm run install:mac` (build, sign, replace, start).
- Nothing gates a push, so run the checks yourself.

## Where things are
- `docs/ARCHITECTURE.md`: module map, owners, contracts between modules. Read it before changing code.
- `docs/HANDOFF.md`: current state, next step, open questions. About 80 lines. Read it first, rewrite it when state changes.
