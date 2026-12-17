# Stack

## Detected <!-- trust: generated -->
| Area | Choice | Evidence |
|---|---|---|
| Build | pnpm + Vite `^8.0.16` (UI); Cargo (core); `pnpm tauri` ties them | `package.json`, `src-tauri/Cargo.toml` |
| Language | TypeScript `~6.0.3`; Rust edition 2024 | `package.json`, `tsconfig.json`, `src-tauri/Cargo.toml` |
| Framework | Tauri `2` (desktop shell, `tray-icon` feature); React `^19.1.0` | `src-tauri/Cargo.toml`, `package.json` |
| UI libraries | `react-virtuoso` `^4.18.24` (virtualised lists and grid), `shiki` `^4.6.1` (code colours, in a web worker) | `package.json` |
| Plugins | `tauri-plugin-single-instance` `2` (registered); `tauri-plugin-opener` `2` (called from Rust only, not registered) | `src-tauri/Cargo.toml`, `src-tauri/src/lib.rs` |
| Native APIs | `windows-sys` `0.61` (Win32), `windows` `0.62` (shell COM), `png` `0.18` | `src-tauri/Cargo.toml`, `indexer/Cargo.toml` |
| Tests | Vitest `^5.1.2` + Testing Library `^16.3.3` on `jsdom` (UI); inline `cargo test` (both crates) | `package.json`, `vite.config.ts` |
| Database | none detected | — |
| Migrations | none detected | — |
| Messaging | none detected | — |
| Cache / search | none detected | — |
| API surface | none detected (no HTTP; 18 Tauri commands) | `src-tauri/src/lib.rs` |
| CI/CD | none detected | — |
| Infrastructure | none detected | — |
| Telemetry | none detected | — |
| Auth | none detected | — |

Commands:
- Rust tests: `cargo test --manifest-path src-tauri/Cargo.toml` (the `fileops` tests send a few temp files to the Recycle Bin on every run). The core uses `windows-sys` for plain Win32 and the `windows` crate for the shell's COM interfaces (`IFileOperation`), the clipboard (`clipboard.rs`; no test touches the real clipboard) and shell icons (`icons.rs`, read through GDI and written with the `png` crate; two tests ask the real shell). The `archive` and `unpack` tests make small archives in the temp folder, the 7z and tar ones with Windows' own `tar.exe`, and read them through the real shell. The `watch` tests make and remove folders under the temp folder and wait on real change notifications (about 1.5 s in all).
- Indexer (separate crate, `windows-sys` + `memchr`): `cargo test --manifest-path indexer/Cargo.toml`; `cargo build --release --manifest-path indexer/Cargo.toml`; the app starts it elevated (`indexer serve <app process id>`); by hand it needs an elevated prompt
- UI type-check and build: `pnpm build`
- Whole app, debug, no installer: `pnpm tauri build --debug --no-bundle`
- Run: `pnpm tauri dev`
- UI tests: `pnpm test` (Vitest, `src/App.test.tsx` and `src/Box.test.tsx`, Tauri `invoke` and the colouring worker mocked; `src/colour.test.ts`, the real shiki in Node; about 1.5 minutes)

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
