# AGENTS.md: Captus

Captus: screenshot, queue and paste tool for Windows and macOS (Tauri 2, Rust, TypeScript). Strategy and the plan live in the cisco-brain vault (`10 - PROJECTS/_ideas/Captus Capture Queue and Tool Family.md`), not here.

## Rules that always hold
- No network code, no uploads, no telemetry. Screenshots can show confidential client screens.
- Never log or store image content, clipboard content or recognised text. Shots stay in memory; temp files are wiped.
- Take ideas from ShareX, Shottr and CleanShot, never code. Do not read ShareX source (GPL-3.0).
- Only `main`. No branches, worktrees or pull requests. Commit only the paths you changed.
- Ask before publishing a release, signing anything, or spending money.

## Commands
- Run it: `npm run tauri dev`.
- Check the frontend: `npm run build`. Check Rust: `cargo check` and `cargo test --lib` in `src-tauri`.
- The installed Rust is 1.94. New crates must resolve for it: `CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo check`.
- Nothing gates a push, so run the checks yourself.

## Where things are
- `docs/ARCHITECTURE.md`: module map, owners, contracts between modules. Read it before changing code.
- `docs/HANDOFF.md`: current state, next step, open questions. About 80 lines. Read it first, rewrite it when state changes.
