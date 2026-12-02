# Architecture

## Overview <!-- trust: generated -->
A Tauri 2 desktop app at skeleton stage. One door in: `src-tauri/src/main.rs` calls `explorer_lib::run()` (`src-tauri/src/lib.rs`), which starts the Tauri runtime and loads the React UI built from `src/`. The UI (`src/main.tsx` → `src/App.tsx`) renders a placeholder and calls no Rust command yet. `src-tauri/src/listing.rs` holds the first piece of core logic, `list_dir`, unimplemented and not yet registered as a command. Dependencies point one way: UI → Tauri commands → Rust core.

## Module map <!-- trust: generated -->
| Module | What it does |
|---|---|
| `src-tauri/src/main.rs` | Windows entry point; calls `run()`. |
| `src-tauri/src/lib.rs` | Builds and runs the Tauri app; registers plugins (opener). |
| `src-tauri/src/listing.rs` | `Entry` and `list_dir` (directory listing, folders first); `todo!()` plus its failing test. |
| `src-tauri/build.rs` | `tauri_build::build()`. |
| `src/main.tsx` | Mounts React into `index.html`. |
| `src/App.tsx`, `src/App.css` | Root component and base styles (dark, Segoe UI). |
| `vite.config.ts` | Vite dev server on port 1420 for Tauri. |

## Key flows <!-- trust: generated -->
- Startup: `main.rs` → `explorer_lib::run()` → Tauri window "Explorer" → WebView2 loads `index.html` → `main.tsx` → `App`.
- Directory listing (planned, milestone 1): UI → Tauri command → `listing::list_dir` → entries back to the UI. Not wired yet.

## Decisions <!-- trust: verified -->
Full reasoning, assumptions, failure modes, milestones and deferred items: [docs/architecture.md](../../docs/architecture.md). That file is the source of truth; this is the short log.

- Tauri + web UI over a native GPU UI - personal daily driver, build speed matters more than the last 100–200 ms of startup - reversing means rewriting every view.
- Three processes: UI (WebView2), core (Rust, normal user), indexer (Rust, elevated) - raw NTFS access needs admin, drag-and-drop breaks if the whole app is elevated - the indexer is query-only over a named pipe ACL'd to the current user; it never opens, writes, deletes or executes for a caller, and that must not be widened.
- Shell `IFileOperation` for copy/move/delete - native progress, conflict prompts, undo, Recycle Bin for free - a custom copy engine later replaces it wholesale.
- React over Angular - the chosen UI libraries (Virtuoso, cmdk, base-ui, zustand) are React-only - UI layer rewrite if reversed.
- Search without an index structure or a hand-written `$MFT` parser - `FSCTL_ENUM_USN_DATA` plus a linear scan is assumed fast enough - to be confirmed by the milestone 2 spike before anything is built on it.
