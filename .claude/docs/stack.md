# Stack

## Detected <!-- trust: generated -->
| Area | Choice | Evidence |
|---|---|---|
| Build | pnpm + Vite `^8.0.16` (UI); Cargo (core); `pnpm tauri` ties them | `package.json`, `src-tauri/Cargo.toml` |
| Language | TypeScript `~6.0.3`; Rust edition 2024 | `package.json`, `tsconfig.json`, `src-tauri/Cargo.toml` |
| Framework | Tauri `2` (desktop shell); React `^19.1.0` | `src-tauri/Cargo.toml`, `package.json` |
| Plugins | `tauri-plugin-opener` `2`, `tauri-plugin-single-instance` `2` | `src-tauri/Cargo.toml` |
| Database | none detected | — |
| Migrations | none detected | — |
| Messaging | none detected | — |
| Cache / search | none detected | — |
| API surface | none detected (Tauri commands only, none registered yet) | `src-tauri/src/lib.rs` |
| CI/CD | none detected | — |
| Infrastructure | none detected | — |
| Telemetry | none detected | — |
| Auth | none detected | — |

Commands:
- Rust tests: `cargo test --manifest-path src-tauri/Cargo.toml` (the `fileops` tests send a few temp files to the Recycle Bin on every run). The core uses `windows-sys` for plain Win32 and the `windows` crate for the shell's COM interfaces (`IFileOperation`) the clipboard (`clipboard.rs`; no test touches the real clipboard) and shell icons (`icons.rs`, read through GDI and written with the `png` crate; two tests ask the real shell). The `watch` tests make and remove folders under the temp folder and wait on real change notifications (about 1.5 s in all).
- Indexer (separate crate, `windows-sys` + `memchr`): `cargo test --manifest-path indexer/Cargo.toml`; `cargo build --release --manifest-path indexer/Cargo.toml`; the app starts it elevated (`indexer serve <app process id>`); by hand it needs an elevated prompt
- UI type-check and build: `pnpm build`
- Whole app, debug, no installer: `pnpm tauri build --debug --no-bundle`
- Run: `pnpm tauri dev`
- UI tests: none yet; vitest is added when the UI gains logic.

## Sibling skills that apply <!-- trust: generated -->
- `typescript-patterns` — `tsconfig.json`
- `testing-patterns`, `architecture-review`, `mermaid` — any repo
- UI: `impeccable`, `animate`, `pick-ui-library` (React) — `react` in `package.json`
- No sibling skill covers Rust or Tauri; follow the surrounding code and the Tauri docs.

Consult one only when the task needs it.

## Notes <!-- trust: verified -->
- Windows 11 only. Needs Rust (MSVC toolchain), Visual Studio Build Tools with the C++ workload, and WebView2.
- A cold Rust build takes about 19 minutes on this machine; incremental builds about 35 seconds. Keep `src-tauri/target/`.
- UI libraries named in `docs/architecture.md` are added in the milestone that first uses them.
