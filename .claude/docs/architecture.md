# Architecture

## Overview <!-- trust: generated -->
A Tauri 2 desktop app. One door in: `src-tauri/src/main.rs` calls `explorer_lib::run()` (`src-tauri/src/lib.rs`), which starts the Tauri runtime, registers the commands `list_dir`, `open_path` and `search`, starts the elevated indexer in the background, and loads the React UI built from `src/`. The UI (`src/main.tsx` → `src/App.tsx`) is one virtualised file table with an address bar and a search box. Dependencies point one way: UI → Tauri commands → Rust core.

## Module map <!-- trust: generated -->
| Module | What it does |
|---|---|
| `src-tauri/src/main.rs` | Windows entry point; calls `run()`. |
| `src-tauri/src/lib.rs` | Builds and runs the Tauri app; the commands `list_dir`, `open_path` (existing files by full path only), `delete` (to the Recycle Bin), `rename`, `new_folder`, `copy` (to the clipboard), `paste` (from it, into a folder), `send` (named entries copied or moved into a listed folder, clipboard untouched), `watch` and `unwatch` (the folder in front in a pane, one watch per pane; sends the event `folder-changed`) `session_load` and `session_save` (the one session file in the app's config folder) and `search` (a newer search supersedes the walk of an older one). Serves the `icon` URI scheme (pictures from `icons.rs`, nothing else). Registers `tauri-plugin-single-instance` first: a second copy exits and this one's window comes forward. |
| `src-tauri/src/session.rs` | The session file: `load` (none if missing, damaged or another version; never changes it) and `save` (whole, beside it, then renamed over). |
| `src-tauri/src/icons.rs` | The icons Windows gives files and folders: `asked` (the path and size an `icon` address names; full plain paths, 16 or 32 px), `Icons` (pictures kept by path and size, each made once), `shell` (the shell's icon as a PNG), `png`. |
| `src-tauri/src/fileops.rs` | File operations through the shell (`IFileOperation`): `deletable` (which paths may be removed or renamed), `recycle` (to the Recycle Bin), `named` (which names are allowed), `rename`, `new_folder` (first free of "New folder", "New folder (2)", …) and `transfer` (copy or move into a folder). Each operation runs on a thread of its own. |
| `src-tauri/src/clipboard.rs` | File lists on the Windows clipboard, in Explorer's format: `pack` / `unpack` (`CF_HDROP` bytes), `moving` (copy or cut), `put`, `take`, `clear`. |
| `src-tauri/src/watch.rs` | `watch(folder, changed)`: calls back when the folder's contents change, bursts merged, and once when the folder itself is removed or renamed. Win32 change notifications on a thread of its own; dropping the `Watch` ends it. |
| `src-tauri/src/listing.rs` | `Entry`, `resolve` (typed path made absolute) and `list_dir` (folders first, then by name). |
| `src-tauri/src/search.rs` | `search`: walks a folder tree for names matching every word of a query, capped, skipping unreadable folders and never entering junctions. |
| `indexer/src/record.rs` | NTFS file records parsed from bytes: fixup check, every long name with its parent, extension records, `$MFT` extents. No disk access. |
| `indexer/src/index.rs` | `Index`: every name on one volume by record number, paths rebuilt from parent links, `search` with the same rules as `search.rs`. |
| `indexer/src/volume.rs` | Opens a volume read-only (needs admin) and reads its `$MFT` into an `Index`; lists the fixed drives. |
| `indexer/src/journal.rs` | A volume's change journal (USN), read only: parses its records, and `follow` keeps one drive's index current, reloading the drive if the journal loses its history. |
| `indexer/src/watch.rs` | Waits for the app's process to end, so the indexer can exit with it. |
| `indexer/src/serve.rs` | The named pipe: length-prefixed JSON frames, request validation, the pipe's access list, one client at a time. |
| `indexer/src/main.rs` | Command line: `indexer serve <app process id> [drive letters]` (answer on the pipe until that process ends; every fixed drive by default) or `indexer <drive letters> <limit> <query>...` (print). Separate crate, not linked to Tauri, query-only. |
| `src-tauri/src/indexer.rs` | `start()` launches the indexer elevated (UAC prompt) and remembers its process. Client of the pipe: `ask(query, limit)`, only if that process serves it, turning each hit into an `Entry`. Any failure means "no indexer". |
| `src-tauri/build.rs` | `tauri_build::build()`. |
| `src/main.tsx` | Mounts React into `index.html`. |
| `src/App.tsx`, `src/App.css` | The whole UI. `App`: one pane or two side by side, which is active (follows focus), the split key. `Pane`: its row of tabs, which one is in front, the tab keys. `Tab`: one folder's address bar, Back/Up, search box, file table and keyboard handling, with its own state; every tab stays mounted, the ones not in front hidden. `src/App.test.tsx` covers it against a mocked IPC. |
| `vite.config.ts` | Vite dev server on port 1420 for Tauri. |

## Key flows <!-- trust: generated -->
- Startup: `main.rs` → `explorer_lib::run()` → Tauri window "Explorer" → WebView2 loads `index.html` → `main.tsx` → `App`. In parallel: `indexer::start` → UAC prompt → `indexer serve <app pid>` loads every fixed drive (4–5 s) and serves the pipe; it exits when the app does.
- Directory listing: `App.go` → `list_dir` command → `listing::list_dir` on a blocking thread → `Listing` back to the table.
- Tabs: Ctrl+T (on the front tab's folder), Ctrl+W, Ctrl+Tab, taken on the window by the active `Pane`. Only the tab in front in each pane is watched and takes `folder-changed` and F5; a tab coming to the front lists its folder again and calls `watch`.
- Search: typing in the search box → 150 ms pause → `search` command with the tab's number (a new search stops only that tab's earlier walk) → `indexer::ask` over the pipe (every indexed drive), or on any failure `search::search` walking the current folder (reply marked `folderOnly`) → up to 500 `Entry` hits replace the table rows; Escape or navigating returns to the folder.
- Keeping current: per drive, `Journal::open` (before the file table is read) → `journal::follow` polls the volume's change journal (volume opened per poll, 0.3 s pause when idle) → `Index::apply` under that drive's write lock; queries take read locks. A drive without a journal stays a startup snapshot.
- Selection: click, Ctrl+click, Shift+click, Shift+arrows, Ctrl+A in `App.select`; held as row numbers, back to one row when another folder or new results replace the rows; it follows its entries when the open folder is listed again. Enter and F2 act on the row the keyboard is on.
- Delete: Delete key on the selected entries, all in one call → `delete` command → `fileops::deletable`, then `fileops::recycle` (the shell asks and reports in its own dialogs) → `true` lists the folder again or drops the search hit; `false` (cancelled) changes nothing.
- Rename: F2 turns the selected name into a text field (Enter applies, Escape or clicking away cancels) → `rename` command → `fileops::deletable` and `fileops::named`, a taken name refused, then the shell → the new full path; the folder is listed again with that row selected, or the search hit is patched. A refusal keeps the field open.
- New folder: Ctrl+Shift+N (not in search results) → `new_folder` command → `fileops::new_folder` → its full path; the folder is listed again, the new row selected and put into rename.
- Copy, cut: Ctrl+C / Ctrl+X on the selected entries → `copy` command → `fileops::targets`, then `clipboard::put`.
- Paste: Ctrl+V (not in search results) → `paste` command with the open folder only (refused unless `list_dir` answered for that folder among its last 8, `Listed` in `lib.rs`) → `clipboard::take` (the sources are never named by the UI) → `fileops::transfer` (copy or move through the shell; a copy into its own folder gets "name - Copy") → a pasted cut empties the clipboard → the folder is listed again.
- Icons: each row's `<img>` asks `http://icon.localhost/?path=…&size=16` (32 on a scaled display; files of one type share the address of the first one seen, folders and programs use their own) → the `icon` scheme in `lib.rs` → `icons::asked` (400 if refused) → `Icons::get` → `icons::shell` on a blocking thread → PNG, cacheable for ten minutes (404 if the shell has none). A picture that fails becomes a plain sheet in the page.
- Session: `App` calls `session_load` before showing a pane and starts from what it answers, put right where it makes no sense. Each `Pane` reports its tabs' folders and front tab; `App` calls `session_save` on every change of those, the split or the active pane, one save after the other. A tab's first folder that does not list falls back to the folder above it, then the home folder.
- Panes: Ctrl+Shift+S or the Split button mounts a second `Pane` on the first one's folder; closing it (the same key, or its last tab) unmounts it and calls `unwatch`. Tab in a file list focuses the other pane's list. Ctrl+Shift+C / Ctrl+Shift+X in a list → `send` with the selected paths and the other pane's front folder (refused unless listed, like `paste`) → `fileops::transfer` → the source lists again; the other pane follows from its own watch.
- Following outside changes: the UI calls `watch` with the open folder (refused unless listed, like `paste`) → `watch::watch` replaces the watch before it → a change, 300 ms later → event `folder-changed` with the folder's path → `App.refresh` lists it again if it is the open one, keeping the selection and a name being typed. F5 does the same by hand. The folder itself removed or renamed → the watch ends, event `folder-gone` → listed again: still there, `watch` is called again; no longer listing, its parent is opened.
- Open: double-click or Enter on a file → `open_path` → the shell's default app.

## Decisions <!-- trust: verified -->
Full reasoning, assumptions, failure modes, milestones and deferred items: [docs/architecture.md](../../docs/architecture.md). That file is the source of truth; this is the short log.

- Tauri + web UI over a native GPU UI - personal daily driver, build speed matters more than the last 100–200 ms of startup - reversing means rewriting every view.
- Three processes: UI (WebView2), core (Rust, normal user), indexer (Rust, elevated) - raw NTFS access needs admin, drag-and-drop breaks if the whole app is elevated - the indexer is query-only over a named pipe ACL'd to the current user; it never opens, writes, deletes or executes for a caller, and that must not be widened.
- Shell `IFileOperation` for copy/move/delete - native progress, conflict prompts, undo, Recycle Bin for free - a custom copy engine later replaces it wholesale.
- React over Angular - the chosen UI libraries (Virtuoso, cmdk, base-ui, zustand) are React-only - UI layer rewrite if reversed.
- Search without an index structure or a hand-written `$MFT` parser - `FSCTL_ENUM_USN_DATA` plus a linear scan is assumed fast enough - to be confirmed by the milestone 2 spike before anything is built on it.
