# Architecture

A fast Windows Explorer replacement for one person's daily use, in the spirit of Arke, Filesmash and RustyFiles.

## What it does

- Browses local NTFS folders in tabs and two panes.
- Details, grid and Miller-column views.
- Copy, move, rename, delete (to the Recycle Bin).
- Whole-drive filename search as you type.
- Preview pane and Spacebar Quick Look.
- Later: archives opened as folders, a launcher hotkey, taking over Win+E.

## What it does not do

Cloud drives, FTP, MTP phones, Git integration, file tagging, content (full-text) search, macOS. Instant search covers NTFS only; other filesystems fall back to a plain folder walk.

## Assumptions

| # | Assumption | Status |
|---|---|---|
| 1 | Windows 11 only, NTFS drives | assumed |
| 2 | Single user on the machine; no multi-user hardening | assumed |
| 3 | Delete goes to the Recycle Bin; permanent delete only on Shift+Delete with a confirm | assumed |
| 4 | No network calls, no telemetry, no auto-update | assumed |
| 5 | English UI, dark theme first | assumed |
| 6 | `FSCTL_ENUM_USN_DATA` enumerates a drive in a few seconds, so no hand-written `$MFT` parser is needed | spike it (milestone 2, first task) |
| 7 | A linear scan over ~2M in-memory filenames answers a query in under 50 ms, so no index structure is needed | spike it (same spike) |
| 8 | A virtualised list in WebView2 scrolls a 100k-entry folder smoothly | measured 2026-12-02, holds: 100k files, release build — scrolling 8.3 ms median / 12 ms worst frame with 23 rows in the DOM; folder load 330–680 ms from request to first rows (one JSON response). Debug builds take ~1.5 s for the same load. |
| 9 | The shell's `IFileOperation` is good enough for copy/move/delete (native progress, conflict prompts, undo) | assumed |

## Shape

Three processes, two boundaries.

```mermaid
flowchart LR
  UI["UI — WebView2, TypeScript<br/>views, tabs, panes, keyboard, preview"]
  Core["Core — Rust, normal user<br/>list dirs, file ops, icons, watch, launch helper"]
  Indexer["Indexer — Rust, elevated<br/>USN enumerate + journal, name table, search"]
  UI -- "Tauri commands" --> Core
  Core -- "named pipe (query only)" --> Indexer
```

### Trust boundary: Core ↔ Indexer

The indexer runs as administrator because raw NTFS access requires it. The UI and core never do. Therefore:

- The indexer is **query-only**. It answers "which paths match this text" and nothing else. It never opens, writes, deletes or executes anything for a caller. Widening this is off the table: it would turn a search helper into a privilege-escalation service.
- Its named pipe is ACL'd to the current user's SID.
- Accepted risk: results reveal the names of files in folders the user cannot open (Everything behaves the same). Acceptable on a single-user machine; revisit if assumption 2 changes.

Why not elevate the whole app: Windows blocks drag-and-drop between elevated and normal processes, and every file operation would run with admin rights.

### Failure modes designed for

| Failure | Response |
|---|---|
| UAC declined, or the indexer crashes | App works fully; search falls back to walking the current folder tree and says so. |
| USN journal wrapped or deleted while the app was closed | Indexer re-enumerates from scratch. No persisted index in v1, so nothing can go stale. |
| Folder changes behind the UI | `ReadDirectoryChangesW` watcher on visible folders; a missed event is fixed by F5. |
| Huge folder | The DOM only ever holds the visible rows. The listing arrives as one response: measured at about a third of a second for 100k files, so chunked streaming is deferred. |

### Expensive to reverse

1. **Tauri + web UI** rather than a native GPU UI. Reversing means rewriting every view. Accepted for build speed and a ~100–200 ms slower startup.
2. **Process split with a query-only elevated indexer.** Collapsing it is easy; widening it is the dangerous direction.
3. **Shell `IFileOperation` for file operations.** A custom copy engine (queue, pause, verify) would replace it wholesale. Build one only when the native dialog becomes the annoyance.

## Stack

| Choice | Reason |
|---|---|
| Tauri 2 | Rust for filesystem and NTFS work, WebView2 for UI; chosen over pure-Rust GPU UI to avoid hand-building every widget. |
| React + TypeScript + Vite | The UI libraries below are React-only and cover the hardest widgets here. |
| Virtuoso | Virtualised details and grid lists. |
| zustand | Tab, pane and selection state shared across views. |
| base-ui | Accessible menus, dialogs, popovers. |
| cmdk | Launcher palette (milestone 6). |
| shiki | Syntax highlighting in text preview (milestone 5). |
| Plain CSS | One stylesheet with custom properties is enough for one app. |
| `windows` crate | `IFileOperation`, shell icons and thumbnails, USN ioctls, named pipes: native APIs before dependencies. |
| `notify` crate | Folder watching over `ReadDirectoryChangesW`. |
| pnpm, `cargo test`, vitest | Defaults; vitest is added when the UI gains logic worth testing. |

One Rust crate (`src-tauri`) for now. The indexer becomes a second binary in the same workspace at milestone 2. Libraries are added in the milestone that first uses them, not before.

## Milestones

1. **Walking skeleton** — `list_dir`, details view, navigate, open a file. Settles assumption 8.
2. **Instant search** — spike assumptions 6–7, then indexer binary, pipe, search UI, fallback.
3. **File ops, tabs, dual pane** — `IFileOperation`, watcher, session restore.
4. **Views** — grid and Miller columns, shell icons and thumbnails.
5. **Preview** — pane and Spacebar Quick Look (images, video, PDF through WebView2; code through shiki).
6. **Extras** — archives as folders, launcher hotkey, Win+E takeover.

## Deferred

| Deferred | What would resolve it |
|---|---|
| Streaming a folder listing in chunks | A real folder taking visibly long to appear; 100k files loads in ~0.3–0.7 s without it. |
| File names that are not valid UTF-16 (unpaired surrogates) | They list with a replacement character and cannot be opened. Fix by passing paths as UTF-16 units when one is actually met. |
| Hiding system junctions and hidden files (`Application Data`, `My Documents`) | They list today and give "Access is denied" when opened. Belongs with view options in milestone 4. |
| Back keeps its entry when the previous folder fails to load | Today the entry is dropped before the load. Fix with tab history in milestone 3. |
| Persisted search index | Startup enumeration measured as too slow in the milestone 2 spike. |
| Indexer as a Windows service (no UAC prompt per launch) | The per-launch prompt becoming annoying in daily use. |
| Archive library choice | Milestone 6; decided against the formats actually needed. |
| Custom copy engine | See "Expensive to reverse" 3. |
| Installer, signing, auto-update | The app being given to someone else. |
