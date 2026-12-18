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
| 6 | `FSCTL_ENUM_USN_DATA` enumerates a drive in a few seconds, so no hand-written `$MFT` parser is needed | measured 2026-12-02, **does not hold**: C: (2.20M entries) 20.8 s cold, 6.9–7.8 s warm; D: (2.23M entries) 35.3 s cold, 5.0–5.5 s warm. Reading `$MFT` directly takes 2.8–4.1 s per drive cold, so a parser is needed after all. See "Search spike". |
| 7 | A linear scan over ~2M in-memory filenames answers a query in under 50 ms, so no index structure is needed | measured 2026-12-02, holds with a result cap: a word scans in 3–13 ms per drive on one thread (1.5–4 ms across cores). Only a one-letter query is slow (39–80 ms), and that time is collecting 4M matches, which a cap removes. |
| 8 | A virtualised list in WebView2 scrolls a 100k-entry folder smoothly | measured 2026-12-02, holds: 100k files, release build — scrolling 8.3 ms median / 12 ms worst frame with 23 rows in the DOM; folder load 330–680 ms from request to first rows (one JSON response). Debug builds take ~1.5 s for the same load. |
| 9 | The shell's `IFileOperation` is good enough for copy/move/delete (native progress, conflict prompts, undo) | holds for delete, seen 2026-12-02 (milestone 3, slice 1); its dialogs are top-level windows, not owned by the app. Holds for copy and move, seen 2026-12-07 (slice 4): the shell's "Replace or Skip Files" and "Interrupted Action" windows come up as in Explorer. |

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
| zustand | Planned for tab, pane and selection state; not added. Each tab is a component that keeps its own state (milestone 3, slice 6). Panes (slice 7) did not need it either: the window keeps three small facts above them. |
| base-ui | Accessible menus, dialogs, popovers. |
| cmdk | Planned for the search box on the hotkey; weighed in milestone 6, slice 5, against a field and a short list of our own. |
| shiki | Syntax highlighting in text preview (milestone 5). |
| Plain CSS | One stylesheet with custom properties is enough for one app. |
| `windows` crate | `IFileOperation`, shell icons and thumbnails, USN ioctls, named pipes: native APIs before dependencies. |
| Win32 change notifications (`windows-sys`) | Folder watching. The `notify` crate was planned; `FindFirstChangeNotificationW` does what the open folder needs in one small module, without a dependency. |
| pnpm, `cargo test`, vitest | Defaults; vitest is added when the UI gains logic worth testing. |

Two Rust crates: `src-tauri` (the app's core) and `indexer` (the elevated search helper). They are deliberately not one workspace: the indexer must not link Tauri, and a shared workspace would move the core's build folder. The indexer uses `windows-sys` (the same Win32 API without wrappers) for its one ioctl and `memchr` for scanning. Libraries are added in the milestone that first uses them, not before.

## Milestones

1. **Walking skeleton** — `list_dir`, details view, navigate, open a file. Settles assumption 8.
2. **Instant search** — spike assumptions 6–7, then indexer binary, pipe, search UI, fallback.
3. **File ops, tabs, dual pane** — `IFileOperation`, watcher, session restore.
4. **Views** — grid and Miller columns, shell icons and thumbnails.
5. **Preview** — pane and Spacebar Quick Look (images, video, PDF through WebView2; code through shiki).
6. **Extras** — archives as folders, launcher hotkey, Win+E takeover.
7. **Daily use** — sorting, drag and drop, context menu, installer.

## Milestone 2: instant search

Done-state: typing in the search box shows matches from every NTFS drive within a keystroke's delay, results stay correct as files change, and with admin rights declined the same box searches the current folder tree.

A query is a case-insensitive substring of the file name; several words must all match; a word containing `\` matches the full path. Results replace the folder listing; Esc returns to the folder.

### Search spike (2026-12-02)

Throwaway program, release build, run elevated on this machine (22 cores, two NVMe NTFS volumes, 4.4M entries in total).

| Measure | C: | D: |
|---|---|---|
| Entries (folders) | 2,195,519 (421,649) | 2,229,054 (178,371) |
| Enumerate, first run | 20.8 s | 35.3 s |
| Enumerate, repeat runs | 6.9–7.8 s | 5.0–5.5 s |
| Index in memory (two name arenas, records, id order) | 189 MB | 168 MB |
| Scan for a word, one thread, worst of 20 | 13.6 ms | 6.5 ms |
| Scan for a word, all cores, worst of 20 | 5.8 ms | 2.5 ms |
| Scan for one letter (4M matches, no cap) | 80 ms | 50 ms |
| Rebuild 200 full paths from parent links | 1.0 ms | 0.9 ms |

Conclusions:
- Scanning is not the problem. No index structure is needed; cap the results and stop early.
- Enumeration through `FSCTL_ENUM_USN_DATA` is the problem. A cold first run of 20–35 s per drive is too slow to repeat on every launch.
- Memory is about 80 MB per million entries as measured; a single name arena with case-insensitive matching would roughly halve the name share.

### Second spike: reading `$MFT` directly (2026-12-02)

Same machine, release build, elevated. The volume is opened unbuffered, so every pass pays real disk time and the numbers stand for a cold start. Record 0 gives the table's extents; the table is read in 8 MB chunks and each 1 KB record is parsed on one thread.

| Measure | C: | D: |
|---|---|---|
| `$MFT` size (extents) | 2,315 MB (10) | 3,308 MB (14) |
| Read + parse, three passes | 2.75–3.00 s | 3.82–4.07 s |
| of which reading | 2.0 s | 3.2 s |
| of which parsing (one thread) | 0.8–1.0 s | 0.6–0.8 s |
| Entries found | 2,137,065 | 2,115,640 |
| Index in memory (one name arena, arrays by record number) | 79 MB | 70 MB |

Conclusions:
- Direct reading is 7–9 times faster than the enumeration ioctl from cold and stays under the ~5 s threshold on both drives. Reading two drives in parallel and parsing on more than one thread would shorten it further; neither was measured.
- The spike found 3–5% fewer entries than the ioctl (58k on C:, 113k on D:). It ignores extension records, where a file with many attributes keeps its name. The real parser must follow them; that fix is known but not measured.
- Record number is the array index, so parent lookups need no sort and no map.
- Proposed: the indexer reads `$MFT` directly and keeps no state between launches. A persisted index and a long-lived indexer stay deferred. The cost is owning an NTFS record parser (update-sequence fixups, data runs, `$FILE_NAME` attributes, extension records).

### Slices

| # | Slice | Depends on | State |
|---|---|---|---|
| 1 | Spikes: measure assumptions 6 and 7, then direct `$MFT` reading | — | done |
| 2 | Search the current folder tree, no admin (later the fallback) | — | done: one answer per search, capped at 500 results, 150 ms after the last keystroke |
| 3 | Indexer reads `$MFT` into an index and answers a query from the command line | 1 | done, see "Slice 3 measurements" |
| 4 | Indexer answers queries over the pipe; the app uses it when present | 2, 3 | done, see "Slice 4: the pipe" |
| 5 | App starts the indexer and survives without it | 4 | done, see "Slice 5: starting the indexer" |
| 6 | Index follows the disk (USN journal, from a position taken before the read) | 3 | done for volumes that keep a journal, see "Slice 6: following the disk" |

Slice 3 parser scenarios, each testable on record bytes without admin rights: a record with a Win32 name is indexed under its parent; a DOS-only short name is skipped in favour of the long one; a name held in an extension record is attributed to its base record; a record failing its fixup check is skipped, not trusted; a free record is skipped; data runs with negative offsets resolve to the right clusters; a `$MFT` whose own extents overflow record 0 is reported as unsupported instead of indexing half the disk.

### Slice 3 measurements (2026-12-02)

The `indexer` crate, release build, run elevated on the same machine: `indexer CD 500 <queries>`.

| Measure | C: | D: |
|---|---|---|
| Read + parse, three runs (both drives at once) | 3.0–3.6 s | 4.2–4.6 s |
| Both drives ready | 4.2–4.6 s | |
| Files and folders indexed | 2,195,666 | 2,229,414 |
| Further names through hard links | 436,927 | 3,408 |

| Query over both drives (4.87M names, one thread) | Time |
|---|---|
| Common word, stops at 500 hits (`json`, `package.json`) | 4–5 ms |
| Word with few or no matches, whole scan | 80–250 ms across two runs (80–95 ms in the quieter one) |
| Name word plus path word (`windows\system32\ notepad`) | 83–250 ms |
| Path word only, no match (`zzz\qqq`) | 3.6–5.2 s |

Checks on the answers: `explorer\src\ .tsx` returned exactly the three `.tsx` files in this repository's `src`; `C:\Windows\System32\notepad.exe` is among the hits for `windows\system32\ notepad`; of the first 500 paths for `package.json`, 491 existed when checked without admin rights (the rest were deleted since or unreadable to a normal user).

What this settles:
- The under-count of the second spike is gone: the entry counts are within 0.02% of the enumeration ioctl's (2,195,519 and 2,229,054 earlier the same day), now that names in extension records are attributed to their base record.
- Hard links matter on a system drive: 437k extra names on C:, because most of `System32` is hard-linked from `WinSxS`. Indexing only a file's first name made `System32\notepad.exe` unfindable, so every long name is indexed.
- A full scan is 80–250 ms, not the 3–13 ms per drive of the first spike. The index stores each name as shown and lowercased, side by side, and walks one slot per file record. It is still inside a keystroke; scanning the drives in parallel and keeping the lowercase names contiguous are the known ways down.
- A query made only of path words builds every path on both drives: 3.6–5.2 s when nothing matches. Left as is, with a comment in `index.rs`; a per-folder path cache is the fix if it is ever typed in practice.
- Not measured: memory in use.

### Slice 4: the pipe (2026-12-02)

`indexer serve <drive letters>` loads the index and then answers on `\\.\pipe\explorer-indexer-v1`. The core's `search` command asks it first and walks the current folder on any failure; the reply says which happened, and the UI adds "Showing matches under this folder only" for the walk.

How the boundary is held:
- A request is `{"query", "limit"}` and nothing else: frames over 4 KB, unknown fields, wrong types and non-object JSON get one error reply and a hang-up; the limit is clamped to 1000.
- The pipe's access list names SYSTEM and the user the indexer runs as. That user gets read and write-data rights only, not the right to create another instance of the pipe; the core asks for exactly those rights. The pipe is created first-instance-only with one instance, refuses remote clients, and carries a medium integrity label so a normal-rights process, and nothing below it, can read and write it.
- The core keeps only hits shaped like `X:\...` and no more than it asked for: whatever serves the pipe is not yet verified, and a share path would make the core sign in to a host of the sender's choosing.
- The core connects with identification-only impersonation and reads at most 16 MB of reply.
- One client at a time, one connection per query; the core serialises its own queries.

Seen running (debug app at normal rights, release indexer elevated):

| Check | Result |
|---|---|
| Normal-rights app connects to the elevated pipe | yes |
| `notepad.exe` in the search box | 19 hits across C: in 292 ms, of which 150 ms is the typing pause |
| `windows\system32\ notepad.exe` | `C:\Windows\System32\notepad.exe` with size and date, 262 ms |
| A word with no match | "No results" in 231 ms (slice 2's walk from the home folder: 93 s) |
| The `search` command alone | 54–101 ms, including one `metadata` call per hit |
| Second `indexer serve` while one runs | refused: "Access is denied", exit 1 |
| Indexer ended, then a search | folder walk, with the folder-only line |

Known limits, left for when they are met:
- No time limit on either side: an indexer that stops answering holds later searches, and a client that never reads its reply holds the pipe. The app cannot end an elevated indexer; a timed read is the fix.

### Slice 5: starting the indexer (2026-12-02)

At startup the core starts `indexer.exe` (beside the app's exe; a debug build also looks in `indexer/target/release/`) through the shell's `runas` verb, hidden, as `indexer serve <app process id>`. That is one UAC prompt per launch. The window does not wait for it.

- **Drives**: with no letters given the indexer takes every fixed drive; one that is not NTFS fails to load and is left out.
- **Stopping**: a normal-rights app cannot end an elevated process, so the indexer watches the app. It opens the process whose id it was given, with the right to wait on it and no other, and exits when that process ends. The id comes from the command line, never from the pipe. This is the only thing the elevated process does besides reading volumes and answering queries.
- **Who serves the pipe**: after opening the pipe and before sending a byte, the core asks Windows which process created it and compares that with the process it started (whose handle it keeps for its whole life, so the id cannot be reused). No started indexer, or another process: the pipe is not used and search walks the folder.
- A hand-started indexer is therefore not used by the app.

Seen running (debug app, release indexer):

| Check | Result |
|---|---|
| Prompt accepted | indexed answers 19 s after launch, most of it the prompt waiting to be answered; loading itself is 4–5 s |
| App ended | the indexer was gone within 0.6 s |
| A normal-rights process already holding the pipe name, answering with a made-up path | it saw 3 connections and 0 bytes; the app showed folder-walk results only; the real indexer started, could not take the name and exited |
| Prompt declined | no indexer started, no error shown; the app kept running and search walked the folder with the folder-only line |

Known limits:
- A second copy of the app prompts again; its indexer cannot take the pipe name, so that copy walks folders.
- An indexer that dies is not started again.
- The indexer is elevated from wherever the app's exe is. In a folder the user can write, any program of that user can replace it and wait for the next prompt to be accepted; see Deferred.

### Slice 6: following the disk (2026-12-02)

While serving, the indexer follows each volume's change journal: one thread per drive polls `FSCTL_READ_USN_JOURNAL` and applies what comes back to that drive's index, which sits behind a read-write lock. Each poll opens the volume, reads without waiting and closes it again, pausing 0.3 s after a read that brought nothing; a volume kept open all session could not be checked, dismounted or safely removed. The position is taken (`FSCTL_QUERY_USN_JOURNAL`) before the file table is read, and the changes are applied so that replaying one the table already showed does nothing.

- The journal is only read. The indexer never creates, resizes or deletes one. **A volume without a journal stays the snapshot taken at startup**; the indexer says so on its error output, which nobody sees while the app starts it hidden.
- A change is applied from the journal record alone (record number, parent, name, folder flag, reason): created or renamed-to adds a name, renamed-from removes that name, deleted removes every name of the record. Renaming a folder moves everything under it for free, because paths are built from parent links.
- Journal bytes are parsed like file records: every read bounds-checked, a record that does not fit ends the batch.
- If the journal no longer holds our position (wrapped, deleted, recreated), the drive is read again from scratch and its index swapped in; a second failure straight after a reload stops following instead of looping. The journal's id is not compared by hand: a recreated journal answers the old id with "invalid parameter" (87), which counts as lost.
- The index grows by at most about a million records past the file table it was loaded with; a change for a record number beyond that, or removed names piling up past 3 GiB, makes the follower read the drive again, which sizes the index to the table as it now is and keeps only the live names.
- **Hard links**: making and removing a link write the same record (the link's name, "hard link change | close" — read from a real journal with `fsutil usn readjournal`). So a name the record already has is taken as removed, one it lacks as made.

Seen running (debug app, release indexer; each time is from the change on disk to the first search showing it, and includes the poll pause of up to 0.3 s and the search itself, 0.1–0.25 s on this loaded machine):

| Change on C: | Result |
|---|---|
| File created while the index was still loading | found once serving |
| File created | found, 0.46 s |
| Renamed | new name found, old name gone, 0.70 s |
| Moved into a subfolder; that folder renamed | path follows each time, 0.43–0.61 s |
| Hard link made, then removed | two names, then one |
| First name removed while a link remains | the link is still found |
| Deleted | gone, 0.39 s |
| 20,000 files created, then deleted | the last one found 0.49 s after the loop; all gone 0.52 s after the delete; search kept answering |
| Indexer memory (working set) | 354 MB after loading, 355 MB after the 20,000 |
| App closed | the indexer was gone within 2 s |

| Not seen | Why |
|---|---|
| Changes on D: | D: keeps no change journal on this machine ("Error 1179: The volume change journal is not active"), so it stays a startup snapshot: a file created there was not found. `fsutil usn createjournal` on D: from an elevated prompt would turn it on; that is a write to the volume and left to the user. |
| Reload after a lost journal | Cannot be provoked without deleting a journal. Only the decision is tested. |
| Reload of an index the drive outgrew | Needs a million new file records or 3 GiB of names. Only the index's side (it reports itself worn) is tested. |
| A hard-link change while another program holds the file open | Not tried: the rule counts the change at the "close" record, which then comes later. |

Known limits:
- A hard link made or removed during the seconds the file table is being read can come out the wrong way round until the next start.
- A file renamed twice through one open handle keeps its middle name until the next start.
- Removed names are not reclaimed from memory until a reload.
- A volume that cannot be opened for one poll (locked by `chkdsk /f`, a format, BitLocker) is no longer followed for the rest of the session; retrying the open would fix it.
- The file table is read past the cache. A change still unwritten at the moment the journal position is taken, and not touched again, could be missed until the next start. Not observed; replaying older journal history would close it but widens the hard-link window above.
- The app cannot tell the user that a drive is not being followed.

Milestone 2 is complete with this slice.

### Decisions that are expensive to reverse

1. **Pipe protocol**: length-prefixed JSON frames, protocol version in the pipe name. JSON is slower than binary, which does not matter for a few hundred results per query.
2. **How admin rights are obtained**: the core starts the indexer through the shell's "run as administrator" path; the indexer exits with the app. One prompt per launch; a service removes it and is deferred.
3. **What the elevated process accepts**: search text and a result limit, nothing else. Pipe restricted to the current user and created first-instance only, every frame size-capped and validated, and the core checks the pipe's server is the process it started.

## Milestone 3: file operations, tabs, dual pane

Done when: in the running app you can delete, rename, copy and move files with the shell's own progress and conflict dialogs, work in several tabs and two panes, see a folder update when something else changes it, and get the same tabs back after a restart.

Out of scope: drag-and-drop (in or out), permanent delete (Shift+Delete), undo inside the app (the shell's Ctrl+Z in Explorer still undoes), a copy queue, context menus, more than two panes, tabs torn off into windows.

Assumed, not asked:
- Copy, cut and paste use the Windows clipboard (a file list), so files copied here paste in Explorer and the other way round.
- Tabs belong to a pane; each pane has its own row of tabs.
- Session restore brings back folders and the active tab, not selection, scroll position or search text.

### Decisions that are expensive to reverse

1. **File operations run in the core, through the shell's `IFileOperation`, on a thread of their own.** Never in the indexer. Trade-off: the shell's dialogs and Recycle Bin for free, no queue or pause of our own (assumption 9; slice 1 settles it).
2. **The session file**: versioned JSON in the app's config folder. A file that is missing, unreadable or of an unknown version starts an empty session; it is never repaired in place. Its own slice, because it is the first format this app persists.

Everything else (where tab state lives, key bindings, the pane layout) is decided inside its slice and cheap to change.

### Slices

| # | Slice | Depends on | Status |
|---|---|---|---|
| 1 | Delete to the Recycle Bin | — | done, see "Slice 1: delete" |
| 2 | Rename in place, new folder | 1 | done, see "Slice 2: rename and new folder" |
| 3 | Selecting several entries | 1 | done, see "Slice 3: selecting several entries" |
| 4 | Copy, cut, paste | 1, 3 | done, see "Slice 4: copy, cut, paste" |
| 5 | A folder changed from outside refreshes | — | done, see "Slice 5: following outside changes" |
| 6 | Tabs | — | done, see "Slice 6: tabs" |
| 7 | Two panes | 6 | done, see "Slice 7: two panes" |
| 8 | Session restore, one app instance | 6, 7 | done, see "Slice 8: session restore, one app instance" |

Slice 1 comes first because it carries the one unknown: driving `IFileOperation` (COM, its own thread, its own dialogs) from a Tauri command. If that cannot be made to work, or its dialogs cannot be parented to the app's window, slices 2 and 4 are re-planned around another API before anything is built on it.

**1. Delete to the Recycle Bin** — Delete key on the selected entry → `delete` command → `IFileOperation` with the recycle flag → the folder is listed again.
- Given a file is selected, when Delete is pressed, then it is gone from the list and is in the Recycle Bin.
- Given a folder with contents is selected, when Delete is pressed, then the folder is gone and can be restored whole.
- Given the shell asks for confirmation and the user answers No, then nothing is removed and no error is shown.
- Given the file is open in another program, when Delete is pressed, then the file stays and the reason reaches the UI.
- Given a path that is not absolute or does not exist, when the command is called, then it is refused before the shell is asked.
- Given search results are showing, when Delete is pressed on a hit, then that file is deleted and the hit leaves the list.

**2. Rename in place, new folder** — F2 turns the name into a text field; Ctrl+Shift+N makes a folder and starts renaming it.
- Given a file is selected, when F2, a new name and Enter, then the list shows the new name, still selected.
- Given a rename is being typed, when Escape, then nothing changes.
- Given the new name is taken, or holds `\ / : * ? " < > |`, or is empty, then the file keeps its name and the reason is shown.
- Given Ctrl+Shift+N, then "New folder" exists, is selected and is being renamed; a second one gets a different name.

**3. Selecting several entries** — Ctrl+click, Shift+click, Shift+arrows, Ctrl+A; Delete acts on all of them in one shell operation.
- Given three entries, when the first is clicked and the third Shift+clicked, then all three are selected.
- Given a selection, when another entry is Ctrl+clicked, then it joins; Ctrl+clicked again, it leaves.
- Given a selection of several, when a plain arrow key is pressed, then only the entry moved to is selected.
- Given five selected entries, when Delete is pressed, then one confirmation covers all five.

**4. Copy, cut, paste** — Ctrl+C / Ctrl+X put the selection on the Windows clipboard; Ctrl+V pastes into the current folder through the shell.
- Given files copied here, when pasted into another folder, then copies exist in both.
- Given files cut here, when pasted, then they exist only in the target.
- Given a name already exists in the target, then the shell's conflict dialog decides, and Cancel changes nothing.
- Given files copied in Explorer, when pasted here, then they arrive; and the other way round.
- Given the clipboard holds text, when Ctrl+V is pressed, then nothing happens.
- Given a folder pasted into itself, then it is refused with the shell's message.

**5–8, one line each until they are next:**
- **5. Refresh on outside change** — a file made, renamed or removed by another program shows in the open folder within about a second (a watch on the folder on screen only); F5 lists again; a watched folder that disappears moves the view to its parent.
- **6. Tabs** — Ctrl+T, Ctrl+W, Ctrl+Tab; each tab keeps its own folder, history, selection and search; closing the last tab leaves one fresh tab. Fixes "Back keeps its entry when the previous folder fails to load".
- **7. Two panes** — a second pane beside the first, each with its tabs; Tab switches the active pane; copy and move to the other pane's folder with one key.
- **8. Session restore, one app instance** — the session file (decision 2) written on change and read at start; a folder that no longer exists opens its nearest existing parent; starting the app a second time brings the first window forward instead.

### Slice 1: delete (2026-12-02)

The Delete key sends the selected entry to the Recycle Bin: `delete` command → `fileops::recycle` → the shell's `IFileOperation`, on a thread made for the one operation. The core refuses an empty list and any path that does not exist, is a drive root, contains `..`, or is not of the form `C:\…` or `\\server\share\…`, before the shell is asked. The UI runs one delete at a time, lists the folder again afterwards even when the shell reports a cancel (part may already be gone), and leaves the view alone if another folder was opened while a shell dialog was up. The `windows` crate (already in the lock file through Tauri) is used for the COM interfaces.

Seen running (debug app, files made for the purpose in a scratch folder):

| Check | Result |
|---|---|
| Delete on a file | gone from the list and the disk; in the Recycle Bin; restored from there with its content |
| Delete on a folder with a subfolder and a file | gone; restored whole |
| Delete on a file another program holds open | the shell shows "File In Use"; closing it leaves the file, the list and no error |
| The app while that dialog is open | still lists a folder (6 ms) |
| Delete on a search hit | file gone, hit leaves the list, the search text stays |

| Not seen | Why |
|---|---|
| A delete confirmation answered No | This machine shows none for the Recycle Bin. Cancelling "File In Use" goes through the same path. |
| A file too big for the Recycle Bin | Not tried; the shell's warning flag is set. |

Found: **the shell's dialog is not owned by the app's window.** `SetOwnerWindow` is called with it, yet "File In Use" comes up as a top-level window of its own (owner 0), as Explorer's own progress windows do. It can end up behind the app. It does not block the app, and nothing in slices 2 and 4 depends on ownership.

Known limits:
- After a delete in search results the list is trimmed, not searched again: what was inside a deleted folder stays listed until the next search.
- The core's `fileops` tests really recycle a few temp files on every run.

### Slice 2: rename and new folder (2026-12-07)

F2 turns the selected name into a text field, the name without its extension selected; Enter renames, Escape or clicking away leaves it (Explorer applies on clicking away; cancelling is the safer of the two). Ctrl+Shift+N makes "New folder" (or "New folder (2)", …) in the open folder, selects it and starts renaming it; it does nothing while search results are showing. Both go through `IFileOperation` like delete, with the undo record set.

The core checks the name before the shell is asked, so the reason shows in the app and the field stays open: empty, `\ / : * ? " < > |` or a control character, `.` and `..`, a trailing dot or space, a device name (`NUL`, `COM1`, `con.txt`), and a name already taken in that folder (a change of capitals only is allowed). `rename` takes a path under the same rule as delete and a single name, never a path; `new_folder` takes an existing folder given as `C:\…` or `\\server\share\…`. While a name is being typed, keys go to the field only. One file operation runs at a time. An operation that finishes after the user has moved on (to the search box, the address, another rename) leaves the keyboard where it is; search results arriving end a rename in progress.

Seen running (debug app, files made for the purpose in a scratch folder):

| Check | Result |
|---|---|
| F2, a new name, Enter | renamed on disk with its content; the row still selected, the list holding the keyboard |
| F2, a new name, Escape | nothing changed |
| Rename to a name that is taken | "… already exists in this folder" shown, field still open, both files intact |
| Rename of a file another program holds open | the shell shows "File In Use"; closing it leaves the name, the field closed, no error |
| Ctrl+Shift+N twice | "New folder", then "New folder (2)", each selected and in rename; the second renamed where it was made |
| F2 on a search hit | renamed on disk, the hit shows the new name, the search text stays |

| Not seen | Why |
|---|---|
| Ctrl+Z in Explorer undoing a rename done here | Not tried; the undo flags are set. |
| A rename with Explorer's "hide extensions for known file types" on | Not tried with the setting known; if the shell kept the old extension, the path the core returns would not match the disk. |
| Enter on a rename while another operation is still running | Does nothing and says nothing; the field stays open. |

Known limits:
- A renamed search hit is patched in the list, not searched again: what is inside a renamed folder keeps its old path until the next search.
- The check for a taken name and the rename are two steps; a file created in between is left to the shell's own conflict dialog.

### Slice 3: selecting several entries (2026-12-07)

Click selects one entry; Ctrl+click adds one or takes it out; Shift+click and Shift+Up/Down select from the last plainly clicked or Ctrl+clicked entry to the one reached; Ctrl+A selects the whole list; a plain arrow goes back to one. Delete sends every selected entry to the Recycle Bin in one `delete` call, which is one shell operation. It is a UI change: the `delete` command has taken a list since slice 1.

Enter and F2 act on one entry, the one the keyboard is on, whatever else is selected (Explorer opens or renames all of them); F2 also reduces the selection to it. The selection is held as row numbers and goes back to one row whenever other rows replace the ones shown: another folder, new search results. (Since slice 5 it follows its entries when the open folder is listed again.)

Seen running (debug app, files made for the purpose in a scratch folder, real mouse clicks):

| Check | Result |
|---|---|
| Click the first, Shift+click the third | three rows selected; no text selected in the page |
| Ctrl+click the second | it leaves the selection, the other two stay |
| Ctrl+A, then Delete, on five files | all five gone from the list and the disk and in the Recycle Bin; no shell window came up |
| Delete on two files, one held open by another program | one "File In Use" window; closing it leaves the held file listed and selected, the other is in the Recycle Bin, no error |
| Two of three search hits selected, Delete | both gone from disk and from the results, the third selected, the search text stays |

| Not seen | Why |
|---|---|
| One confirmation covering several entries | This machine shows none for the Recycle Bin. |

Known limits:
- No way to move the keyboard without changing the selection (Ctrl+arrows, Ctrl+Space), and no rectangle selection with the mouse.

### Slice 4: copy, cut, paste (2026-12-07)

Ctrl+C and Ctrl+X put the selected entries on the Windows clipboard as Explorer does: a `CF_HDROP` file list and a "Preferred DropEffect" value (copy or move). Ctrl+V reads the clipboard in the core and copies or moves what is there into the open folder as one `IFileOperation`. Ctrl+V does nothing in search results, with text on the clipboard, or while another file operation runs. The Tauri clipboard plugin was not used: it handles text and images, not files.

The UI never names what is pasted: `paste` takes the target folder only (an existing folder given as `C:\…` or `\\server\share\…`), and the sources come from the clipboard. `copy` checks its paths with the same rule as delete. A copy into the folder it came from gets "name - Copy", then "name - Copy (2)", chosen by the core; a cut pasted where it already is does nothing. After a cut is pasted the clipboard is emptied, unless its change count shows something else was put there meanwhile.

Seen running (debug app, two scratch folders, real mouse clicks, the clipboard read and set from PowerShell):

| Check | Result |
|---|---|
| Ctrl+C on two files, read outside the app | both paths on the clipboard, drop effect 1 (copy) |
| Paste in another folder | copies in both folders, same content |
| Ctrl+X on a file, paste in another folder | drop effect 2 (move); the file exists only in the target; the clipboard holds no file list afterwards |
| Copy pasted into its own folder | "… - Copy.txt" appears |
| Paste where the name exists | the shell's "Replace or Skip Files" window; closing it leaves the target's file as it was, no error |
| A file list put on the clipboard by PowerShell's `Set-Clipboard -Path` | pastes here |
| Text on the clipboard, Ctrl+V | nothing changes, no window, no error, the text stays |
| A folder pasted into itself | the shell's "1 Interrupted Action" window; closing it leaves the folder as it was, no error |

| Not seen | Why |
|---|---|
| A copy made in Explorer itself pasted here, and the other way round | The file list was set and read through PowerShell, which uses the same clipboard formats; Explorer's own windows were not driven. |
| A copy big enough for the shell's progress window | Only small files were used. |
| A paste from a program that puts files on the clipboard only as a data object without `CF_HDROP` | None at hand. |

Known limits:
- Entries that were cut are not dimmed.
- A paste goes into the open folder only, not into a selected folder.
- After a paste the pasted entries are not selected.
- The paths on the clipboard are taken as they are: they come from whatever program put them there. One written in another form (`\\?\C:\…`, a short name) is not recognised as "already in this folder" and goes to the shell, which shows its own message.
- If one of the copied files is gone by the time of the paste, nothing is pasted and the error does not name the file.
- `paste` goes only into a folder `list_dir` answered for recently (the last 8, so a slow listing, and later tabs and panes, do not get a paste refused): the UI picks neither what is pasted nor an arbitrary place for it. Seen running: a folder never listed is refused with "Not a folder that is open here", one just listed takes the paste. A folder left 9 listings ago can no longer be pasted into without opening it again, which the UI never asks for.

### Slice 5: following outside changes (2026-12-07)

The core watches the one folder on screen (`watch.rs`): a Win32 change notification on the folder itself, not what is under it, for names, sizes and write times. It says only that something changed; 300 ms later, so that a burst is one report, the core sends the event `folder-changed` with the folder's path, and the UI lists the folder again if it is still the open one. A second notification on the parent catches the folder itself being renamed or moved, which nothing inside it shows. A folder that is removed or renamed ends its watch, and the event is then `folder-gone`: if the folder still lists (removed and made again), the UI asks for a new watch. The UI names the folder to watch each time it changes (`watch`, only a folder `list_dir` answered for recently, as for `paste`); the watch before it ends.

F5 lists the open folder again, from anywhere in the window, and no longer reloads the page as the webview would. When the open folder no longer lists (removed, renamed, moved), its parent is opened, without an entry in Back.

Whenever the open folder is listed again (an outside change, F5, after this app's own delete, rename or paste) the selection and the keyboard's row follow their entries to the new rows; an entry that is gone drops out. This replaces slice 3's "back to one row". A name being typed stays. Search results are not touched; the folder under them is kept current.

The `notify` crate named in the first design was not added: the notification API is already in `windows-sys`, and the folder is listed again whatever changed, so nothing needs to know which entry it was.

Seen running (debug app, a scratch folder, files made, renamed and removed by another process):

| Check | Result |
|---|---|
| A file created outside | listed 342 ms later |
| Renamed outside; deleted outside | the new name 340 ms later; gone 337 ms later |
| Two entries selected, a file arrives that sorts above them | the same two selected, one row lower |
| F2 with "typed" in the field, a file arrives above | the field still holds "typed.txt" and the keyboard |
| 2,000 files written in 0.7 s | all 2,005 rows shown 0.5 s after the last write; the folder was listed 3 times |
| Another folder opened, then a change in the first | nothing listed |
| F5 | one listing; the page was not loaded again |
| The open folder removed from outside | the removal went through at once; the view was in the parent 342 ms later, no error |
| The open folder renamed from outside | the rename went through; the view was in the parent 46 ms later, no error |
| The open folder removed and made again at once, as a build does to its output folder | the view stays in it, now empty; a file made in it afterwards shows 323 ms later |
| `watch` on a folder never listed | refused: "Not a folder that is open here" |

| Not seen | Why |
|---|---|
| A network share or a removable drive | None at hand. A share that sends no notifications does not update by itself; F5 still lists it. |
| A folder with tens of thousands of entries under steady change | Each report lists the whole folder again (330–680 ms for 100k entries, assumption 8). |
| The open folder sent to the Recycle Bin from Explorer | Removed and renamed from a script instead; the Recycle Bin is a move, which the rename check covers. |

Found by running it, not by the tests: a change report that arrived while another folder was opening drew the old folder's rows under the new address. Opening a folder now records it as the open one at once, and a test holds that.

Known limits:
- A change inside a sub-folder may list the open folder once more, when it changes the sub-folder's own date.
- If the parent of a vanished folder is gone too, the error is shown and the view stays; it does not climb further.
- A failed listing after a change opens the parent whatever the reason, so a share that drops for a moment does the same.
- A folder renamed from outside while open is left, not followed to its new name.
- Two folders opened within a moment of each other could leave the older one watched; opening a folder or F5 puts it right. Not seen.
- An outside rename of the selected entry leaves the keyboard on its old row, not on the renamed entry.

### Slice 6: tabs (2026-12-07)

A row of tabs above the address bar, each named for its folder (a drive shows its path), each with a close button, and a + at the end. Ctrl+T opens a tab on the folder of the tab in front and moves to it; Ctrl+W closes the tab in front; Ctrl+Tab and Ctrl+Shift+Tab go to the next and the previous tab, round at the ends. A new tab goes at the end; closing the tab in front brings the one after it forward, or the one before; closing the last tab leaves a fresh one on the home folder. The tab keys are taken on the window before anything else sees them, so they work from the text fields.

What was the whole screen is now one `Tab` component, and every tab stays in the page: the ones not in front are hidden but still laid out, stacked under the one in front. A tab's folder, Back history, selection, scroll position and search therefore keep themselves, with nothing moved into a store. zustand, named in the first design for this, was not added. `App` above them knows only the list of tabs, which is in front, and each tab's folder (for its name, and for session restore later).

Only the tab in front is live: the core's one watch is on its folder, and it alone answers F5 and change reports. A tab that comes to the front lists its folder again, so what changed meanwhile shows with the selection following its entries, and asks for the watch.

The core's `search` now takes the tab's number and a new search stops only that tab's earlier folder walk. Before, any search stopped the walk before it, and the stopped one answered "no results", which would have shown in the tab left behind. This matters only when the indexer is not running.

Back now drops its entry only once the folder has opened, so one that fails can be tried again (deferred since milestone 1).

Seen running (debug app, a scratch folder of 500 files and another of one, keys and clicks sent to the page):

| Check | Result |
|---|---|
| Ctrl+T | a second tab on the same folder, in front; the list has the keyboard and an arrow moves the selection |
| Another folder opened in tab 2; Ctrl+Tab, Ctrl+Shift+Tab | each tab shows its own folder, address and name; the list has the keyboard after each switch |
| Scrolled to 6000 px with two rows selected, away and back | the same scroll position and the same two rows |
| A file made in the front tab's folder | listed 343 ms later |
| A file made in a hidden tab's folder | there when that tab comes to the front; one made after that shows by itself 346 ms later, so the watch moved with the tab |
| Ctrl+T while the address field has the keyboard | a third tab |
| Ctrl+W three times from three tabs | two tabs, then one, then one fresh tab on the home folder; the window stays open |

| Not seen | Why |
|---|---|
| The keys from a real keyboard | They were sent through the debugger. WebView2 could keep a key for itself before the page sees it; none of these did when sent this way. |
| A search kept through a tab switch, in the running app | Covered by a test only. |
| Two searches walking folders in two tabs at once | The indexer was running, so nothing walks. A core test covers the counters. |
| Many tabs (the strip scrolls sideways) | Three at most were open. |

Known limits:
- Tabs cannot be reordered, and there is no way to reopen a closed one.
- A closed tab is gone at once, even with a file operation of its own still running; the operation finishes, unseen. A folder walk still searching for it is stopped.
- "One file operation at a time" holds per tab, not for the window: a paste can run in one tab while another deletes, as two Explorer windows would. Deleting the same entry from two tabs at once leaves the second to the shell, which says the file is not there.
- A hidden tab does not notice its folder being removed until it comes to the front, and then opens the parent.
- Each tab's rows stay in memory while it is hidden (the 25 or so in view, and its whole listing).
- Quick switching makes the slice 5 limit "two watch requests finishing out of order" a little more likely; the next switch or F5 puts it right. Not seen.

### Slice 7: two panes (2026-12-07)

Ctrl+Shift+S, or the Split button at the right of the tab row, puts a second pane beside the first, on the folder the first is in; the same key or button closes it, with its tabs. Each pane has its own row of tabs, and Ctrl+T, Ctrl+W and Ctrl+Tab act on the pane with the keyboard. Closing the last tab of the second pane closes that pane; the first always keeps a tab. Tab and Shift+Tab in a file list move the keyboard to the other pane's list; with one pane the key is left alone. Ctrl+Shift+C copies the selected entries into the folder in front in the other pane and Ctrl+Shift+X moves them, through the shell as a paste does, without touching the clipboard.

The tab shell of slice 6 is now a `Pane` component and `App` shows one or two. `App` keeps only whether the window is split, which pane is active, and the folder in front in each (the target of a copy or move). The active pane is the one the keyboard is in, or that was clicked in last: it follows focus, so nothing else has to be kept in step. The second pane exists only while the window is split; closing it discards its tabs. Tab numbers come from one counter for the window, because the core tells searches apart by tab number.

In the core, `Watching` holds a watch per pane number (0 or 1) instead of one in all: `watch(pane, path)` replaces that pane's, `unwatch(pane)` ends it when the pane closes. The events are unchanged. The new command `send(paths, dest, moving)` is built from what was there: the rule for named entries that `delete` and `copy` apply (`fileops::targets`), the rule for a target folder that `paste` applies (one this app listed recently), then the same shell operation as a paste (`fileops::transfer`).

Review outcome: the core remembers only the last 8 folders listed, and with two panes the folder showing in one can fall out of that while the other pane is browsed; a copy, move or paste into it was then refused. A folder a pane is watching now counts as open here for as long as it is watched (`open_here`), for `send` and `paste` alike. Covered by a core test; not run again in the app.

Seen running (debug app, a scratch folder with two sub-folders, keys and clicks sent to the page, window 800 px wide):

| Check | Result |
|---|---|
| Ctrl+Shift+S | a second pane on the same folder, 400 and 401 px wide; its list has the keyboard |
| Tab, Tab, Shift+Tab | the keyboard goes to the left list, the right, the left; the active pane follows |
| Two files selected on the left, Ctrl+Shift+C | both in both folders with the same content; shown on the right 660 ms later; the clipboard still held what it held before |
| One file selected, Ctrl+Shift+X | on disk only in the right folder; gone from the left pane, shown on the right |
| Ctrl+Shift+C where the name exists | the shell's "Replace or Skip Files" window comes up |
| A file made from outside in the right pane's folder while the left has the keyboard, then one in the left's | each shows in its own pane only, 322 and 342 ms later |
| `send` asked for a folder never listed | refused: "Not a folder that is open here"; nothing copied |
| Ctrl+Shift+S again | one pane, its list has the keyboard; a file made in the folder the closed pane showed lists nothing, and the left pane still follows its own folder |

| Not seen | Why |
|---|---|
| Closing the "Replace or Skip Files" window leaves the target as it was | On the day, something on this machine answered that window by itself a second or two after it opened, and the file was replaced. It did the same for a copy started from PowerShell through the Windows shell, with this app not involved, so it is not this app; what it is was not found. Seen for a paste in slice 4. |
| The keys from a real keyboard | Sent through the debugger. In a debug build WebView2 may keep Ctrl+Shift+C for its developer tools; it did not when sent this way. |
| A move or copy of search hits, and a failing one, in the running app | Covered by tests only. |
| Panes in a narrow window | 800 px only; the panes are equal halves and do not stack. |

Known limits:
- Two panes at most, in equal halves side by side; no divider to drag, and the split is not remembered (slice 8).
- With the same folder in front in both panes, each change is listed once per pane.
- The other pane learns of a copy or move from its own watch, 300 ms later; a folder that cannot be watched (some network shares) shows it only after F5.
- A pane closed while its watch request is still on its way can leave that watch running until the pane is opened again; its reports are ignored unless the other pane shows the same folder, which then lists once more than needed.
- A pane's folder that cannot be watched (some network shares) is still forgotten after 8 other folders are listed; a copy, move or paste into it is then refused until F5 lists it again.
- Ctrl+Shift+C and Ctrl+Shift+X work from the file list only, and do nothing with one pane or before the other pane has listed a folder.
- A move of search hits trims them from the results; what was inside a moved folder stays listed until the next search (as for a delete).

### Slice 8: session restore, one app instance (2026-12-07)

The tabs and panes are saved as they change and come back at the next start: the same tabs in the same order, in one pane or two, the same tab in front in each, the same pane active. Selection, scroll position, search text and Back history are not kept. Starting the app while it runs opens no second window: the running one comes forward, from the tray too (milestone 6, slice 4).

The session file is `session.json` in the app's config folder (`%APPDATA%\dev.local.explorer\`), read and written only by the core (`src-tauri/src/session.rs`, commands `session_load` and `session_save`):

```json
{ "version": 1, "split": true, "active": 1,
  "panes": [ { "tabs": ["C:\\Users", null], "front": 1 }, { "tabs": ["D:\\Work"], "front": 0 } ] }
```

A tab with `null` opens the home folder. A file that is missing, unreadable, not of this shape, or of another version gives no session, and loading never changes it. It is written whole, beside itself and then renamed over, so a crash partway leaves the one before. The UI cannot name the file and what it sends is typed, so `session_save` can put nothing but a session there; the folders in it are opened through `list_dir` like a typed address, so the file gives no new reach.

In the UI, `App` asks for the session before it shows a pane, puts right what makes no sense in it (a front tab that is not there, a pane with no tabs, two panes not marked split), and starts from it. Each `Pane` reports its tabs' folders and which is in front; `App` saves when that, the split or the active pane changes, one save after the other. Nothing happens at exit, so a crash loses at most the last change. A tab still opening its folder is saved as the folder it is opening.

A tab's first folder that does not open (deleted, renamed, a drive not there) falls back to the folder above it, and so on up, then to the home folder. Each try is an ordinary listing off the main thread, per tab, so one dead share does not hold up the start or the other tabs.

One instance is `tauri-plugin-single-instance`, registered first: a second copy hands over and exits before it opens a window, asks for the indexer or reads the session, and the first un-minimises and focuses its window. It was chosen over our own mutex for one edge: Windows lets only the process just started bring a window forward, and the plugin has the second copy pass that right on.

Seen running (debug app, scratch folders, keys sent to the page, the app ended by killing its process):

| Check | Result |
|---|---|
| Two tabs on the left (A, B in front), split, C on the right, keyboard on the right; app killed | `session.json` names the three folders, `front` 1 and 0, `split` true, `active` 1 |
| Started again | the same tabs, front tabs and folders; the right pane active with the keyboard in its list |
| Folder B deleted while the app was closed, started again | that tab shows the folder above B, no error; the session is saved with it |
| The app minimised, then started a second time | the second process exits by itself; one copy running; the window is restored and in front; no new indexer process and no elevation prompt |
| Started again after that | the session is as it was |
| `session.json` replaced by text that is not a session, started | one tab on the home folder |

| Not seen | Why |
|---|---|
| A damaged file left as it is until something changes | It is not changed by loading (a core test), but the start itself is a change: the file was replaced by the new one-tab session as soon as the home folder listed. |
| A saved folder on a network share or removable drive that is gone at start | None at hand. Each folder above it is tried in turn, and each try can take as long as the share takes to fail. |
| The app closed by its close button | It was killed instead, which is the harder case for a file saved on change. |

Known limits:
- A session saved by a newer build is not read by this one, and is overwritten at the first change here.
- A network path that is gone is tried at each level up to the server before the home folder opens.
- The session is saved on every tab, folder and pane change, with no pause in between; the file is a few hundred bytes.
- A second start only brings the window forward; a folder given on its command line is not opened.
- Window size and position are not kept.
- A tab that fell back is saved at the folder it fell back to. A drive not plugged in at one start is therefore not that tab's folder at the next, even with the drive back.
- The file is not flushed to disk before it is renamed into place: a power cut right after a save can leave it empty, which starts as no session.
- A save that fails (the file held open by another program) is logged, not shown, and not tried again until the next change.
- Nothing limits how many tabs a session file may name; each is opened at start.

Review outcome: nothing blocking. Taken: while a folder that is gone is still being looked for, level by level, no error is shown (before, the first failure stayed on screen until a folder opened); a failed save is logged. Tests added for a second pane opened again after a restored one, and for a folder opened by hand while the fallback is still looking. These were not run again in the app.

## Milestone 4: views, icons and thumbnails

Done when: in the running app every entry shows the icon Windows gives it, a tab can be switched between details, a grid of large icons with thumbnails for pictures, and Miller columns, and the view each tab was in comes back after a restart.

Out of scope: sorting by column and grouping, an icon-size slider, per-folder view memory (the view belongs to the tab), column widths that can be dragged, a preview pane (milestone 5), custom icons or icon themes, thumbnails made by this app (only what the Windows shell provides).

Assumed, not asked:
- The view belongs to the tab: it stays as the tab goes from folder to folder, and a new tab starts in the view of the tab it was opened from.
- Keys: Ctrl+1 details, Ctrl+2 grid, Ctrl+3 columns, and three buttons beside the search box. Cheap to change.
- Every file operation, selection rule and search of milestone 3 works the same in each view.
- Icons and thumbnails come from the Windows shell, so they match Explorer, including its thumbnail cache.
- Hidden and system entries are hidden by default once there is a view option for them (deferred since milestone 1); Ctrl+H shows them.

### Decisions that are expensive to reverse

1. **Pictures reach the UI through a URI scheme the core serves** (`icon://…` with the path and a size), not through a command that returns bytes. An `<img>` then asks only for what is on screen, the webview caches and cancels by itself, and nothing is held in the UI's memory as text. Trade-off: every view is written around image addresses, and the handler can show the UI a small picture of any file's content (a thumbnail), which no command could before. The UI is this app's own bundled page with no remote content, so that is accepted; it is the reason the scheme serves pictures at a few fixed sizes and nothing else.
2. **The shell makes the pictures** (`IShellItemImageFactory`, one API for icons and thumbnails), in the core, never in the indexer. Trade-off: Explorer's icons and its thumbnail cache for free; the speed is the shell's, and slice 1 measures it.
3. **The view is kept in the session file as an added, optional field** (`views`, one per tab, beside `tabs`); the version stays 1. A file without it loads as details; an older build ignores it. Trade-off: no version bump and no migration, at the price of two lists that must stay the same length (a mismatch falls back to details). A change to a persisted format, so it is its own slice.

Everything else (the grid's cell size, the keys, how columns scroll) is decided inside its slice and cheap to change.

### Slices

| # | Slice | Depends on | Status |
|---|---|---|---|
| 1 | Shell icons in the details view | — | done |
| 2 | Grid view | 1 | done |
| 3 | Thumbnails in the grid | 1, 2 | done |
| 4 | The view is kept in the session | 2 | done |
| 5 | Miller columns | 1 | done, see "Slice 5: Miller columns" |
| 6 | Hidden and system entries | — | done, see "Slice 6: hidden entries" |

Slice 1 comes first because it carries the unknown: how long the shell takes to hand over an icon, and whether a picture per row keeps a 100k-file folder scrolling as measured in assumption 8. It starts with that measurement. If a cold icon costs more than about 20 ms, or scrolling frames go over 16 ms, slices 1–3 are re-planned: icons by file type only, asked from the shell without touching the file, and thumbnails behind an explicit queue.

**1. Shell icons in the details view** — each row's name is preceded by its icon: `<img>` → `icon` scheme → core → shell → picture bytes.
- Given a folder with a text file, a folder and a program, when it is listed, then each row shows the icon Explorer shows for it, the program its own.
- Given two files of the same type, when they are listed, then the shell is asked once for both.
- Given search results are showing, then each hit has its icon.
- Given a file that is removed before its icon is asked for, then its row shows the plain file icon and no error.
- Given an address that is not an absolute path, or a size the scheme does not serve, when the scheme is asked, then it is refused.
- Given a folder of 100,000 files, when it is scrolled, then frames stay within the budget of assumption 8 (measured, with the number written down).

**2. Grid view** — Ctrl+2 or its button shows the tab's entries as a grid of large icons with names; Ctrl+1 goes back to details.
- Given a tab in details, when Ctrl+2 is pressed, then the same entries show as a grid, the same ones selected, and the list has the keyboard.
- Given the grid, when an arrow key is pressed, then the selection moves one cell that way, and Shift extends it; at a row's end, Right goes to the next row's first cell.
- Given the grid, when an entry is double-clicked, renamed, deleted, copied or sent to the other pane, then it behaves as in details.
- Given the tab opens another folder, then it is still a grid; another tab is unaffected.
- Given a folder of 100,000 files in the grid, then only the cells in view are in the page.
- Given a new tab opened from a grid tab, then it starts as a grid.

**3. Thumbnails in the grid** — a picture, video or PDF shows its thumbnail in place of its icon, asked for only while its cell is in view.
- Given a folder of photos in the grid, then each cell shows the photo, as Explorer's large icons do.
- Given a file type with no thumbnail, then its cell keeps the type's icon.
- Given a picture that cannot be read, then its cell keeps the icon and no error is shown.
- Given a long folder of photos scrolled quickly, then the list stays responsive and cells scrolled past are not waited for.
- Given a file changed on disk, when the folder lists again, then its thumbnail is the new one.

**4–6, one line each until they are next:**
- **4. The view is kept in the session** — decision 3: each tab's view saved beside its folder and restored at start; a session without views, or with a view this build does not know, opens in details.
- **5. Miller columns** — Ctrl+3: the folder as a column, a selected folder opening as the next column to the right; Left and Right move between columns, the address shows the deepest folder, and file operations act on the column with the keyboard. Likely two `/implement`s: moving through columns, then operations and search in them.
- **6. Hidden and system entries** — the listing says which entries are hidden or system; they are left out by default and Ctrl+H shows them, dimmed; the choice is kept with the session.

### Slice 1: shell icons in the details view (2026-12-09)

Each row, and each search hit, has its 16 px Windows icon before the name. `<img src="http://icon.localhost/?path=…&size=16">` → the `icon` URI scheme registered in the core → `icons::asked` (the address) → `Icons::get` (the cache) → `icons::shell` (`IShellItemImageFactory::GetImage`, icon only, on a blocking thread) → PNG.

What the scheme serves: an icon of a full, plain path (the rule of `fileops::ordinary`) at 16 or 32 px (48 and 96 since slice 2; 192, and a thumbnail in place of the icon, since slice 3). Anything else is answered 400, a path the shell has no icon for 404. Nothing in capabilities changed.

Asked once, in three places:
- The page: ordinary files of one type share one address, that of the first such file seen. Folders and `.exe .lnk .ico .cur .ani .scr .url .msi .appref-ms` are asked by their own path. A stand-in whose icon failed is replaced by the next file of its type to be drawn.
- The webview: answers carry `Cache-Control: private, max-age=600`. Without it a scroll through 100,000 files of five types sent 400–900 requests; with it 0–90.
- The core: up to 2,000 pictures by path and size, emptied when full. Each picture has its own lock while it is made, so a burst of requests for one picture makes it once (the page was seen sending some 80 at once for five addresses) and a file the shell is slow over, as on a share that has gone away, holds up no other icon.

Consequences: an icon changed on disk shows after a restart, and up to ten minutes later than that if the webview still holds it. A failed icon shows a plain sheet built into the page and is not asked for again until the app restarts; an ordinary file then takes the icon of another file of its type. A name that is all extension (`.gitignore`) is of that type, as Windows has it.

Measured (debug build, 120 Hz display, the build before this slice and the one with it started in turn, three rounds, 300 frames each):

| Scrolling 100,000 files of five types | Median frame | 95th | Runs with a frame over 33 ms |
|---|---|---|---|
| Without icons | 8.3 ms | 8.4–25 ms | 3 of 6 (117–175 ms, once each) |
| With icons | 8.3 ms | 8.4–17 ms | 3 of 6 (142–183 ms, once each) |

`C:\Windows\System32` (about 4,800 entries, some 860 icons asked in one pass): 8.3 ms median, worst frame 17–25 ms in four runs. The one long frame a run sometimes has is there without icons too, so it is the machine and not this slice. The re-plan trigger (frames over 16 ms because of icons) did not fire: slices 2 and 3 go ahead as sliced. Assumption 8's release figure (8.3 ms median) was not re-measured in a release build.

Not verified in the running app: an icon asked for a file removed in the same moment (the scheme's 404 and the page's fallback were each checked on their own).

### Slice 2: grid view (2026-12-09)

Ctrl+2, or the Grid button beside the search box, shows the tab's entries as a grid: a 48 px icon over each name, two lines of name. Ctrl+1 or Details goes back. The same entries, the same selection, the same file operations and search in both; only how they are drawn and how the arrows move differs.

- **Where the view lives:** in `Pane`, per tab, beside the tab's folder (`Open.view`), handed to `Tab` as `mode`. A new tab takes the view of the tab it was opened from. It is kept over a restart since slice 4.
- **Drawing:** `VirtuosoGrid` (react-virtuoso, as the table), so only the cells in view are in the page: 42 for a folder of 100,000 files in an 800 × 600 window.
- **Cells are one size**, 104 × 100 px (`CELL`; 120 × 148 px since slice 3). The arrow keys count cells in a row as list width ÷ cell width, read when a key is pressed; bringing a cell into view is arithmetic on the same numbers. Up and Down stay put where there is no row; under a short last row Down goes to the last cell. Trade-off: no size slider, names cut after two lines.
- **Keys** Ctrl+1 and Ctrl+2 are taken on the window by the active pane, like the tab keys, so they work from the address and search boxes. They are matched by the key's place (`Digit1`, `Numpad1`), not by what it prints: on a French keyboard the digit row gives digits only with Shift. Pressed while a name is being edited, they drop the edit, as clicking away does.
- **Switching** makes a new list, which starts at the selected entry (`initialTopMostItemIndex`); scrolling a list that has just been made does nothing, as it has no size yet.
- **Icons:** the `icon` scheme serves 48 and 96 px too (`icons::SIZES`); nothing else about it changed.
- A search hit's cell has its full path as its tooltip; the grid has no room for it.

Measured (debug build, 120 Hz display, 100,000 files): scrolling the grid one row a frame and the whole list in 300 frames, 8.3 ms median, 8.4–8.5 ms 95th, 8.6 ms worst in both, as in details. The re-plan trigger (median over 16 ms) did not fire.

Checked in the running app: the look (screenshot), arrow keys against the real layout across a row boundary, rename and delete done on disk, search hits as cells, a new tab from a grid tab, Ctrl+1 on one tab leaving the other, a selection 117 rows down still in view after Ctrl+2 and after Ctrl+1, twelve Down presses in the 100,000-file folder keeping the selected cell in view.

### Slice 3: thumbnails in the grid (2026-12-09)

In the grid a picture, a video or a PDF shows what is in it. Grid pictures are 96 px now (they were 48), in cells of 120 × 148 px (the picture and two full lines of name): 6 to a row in an 800 px window.

- **Thumbnail, else icon:** `icons::shell(path, size, thumbnail)` asks `IShellItemImageFactory::GetImage` for the thumbnail only, fitted within the size, and for the icon where Windows has none. So a type without a thumbnail, and a picture that cannot be read, come back as their icon rather than as an error. The two are asked for apart because their pixels differ: an icon's colours come multiplied by alpha, a thumbnail's do not (a test with a half see-through picture showed it).
- **The address:** `http://icon.localhost/?path=…&size=96&thumb=1&v=<modified time>`. `thumb=1` asks for the thumbnail; `v` is ignored by the core and makes a changed file a new address, so the page does not show the old picture. Sizes served: 16, 32, 48, 96, 192.
- **What the scheme may now show the page:** a small picture of the content of any file at a full plain path. Nothing else changed in what it serves, and nothing in capabilities.
- **Not kept in the core:** a thumbnail is made on each request. Windows keeps its own thumbnail cache and the webview keeps the answer for ten minutes. Icons are kept as before.
- **Which files are asked:** by type, in the page (`THUMBS` in `src/App.tsx`: common picture and video types and `pdf`). Every other file keeps sharing its type's icon. A type missing from the list shows its icon; adding one is one word.
- **A pause before asking:** a cell (`Picture`) shows the type's icon and asks for its thumbnail 120 ms later (`THUMB_PAUSE`). A cell scrolled past is gone by then and has asked for nothing. There is no queue in the core and nothing to cancel.
- **A thumbnail that fails** goes back to the icon and is not asked for again until the app closes or the file changes.
- **A thumbnail with no alpha at all** (one of a format without transparency can come that way) is written as opaque, a black one included.
- **Risk taken knowingly:** making a thumbnail runs the thumbnail handler Windows has for that type (codecs, some from other vendors) inside the app, as Explorer does inside itself. A broken handler can stall or crash the app when its folder is shown as a grid. The details view asks for no thumbnails.

Measured (debug build, 120 Hz display, 800 × 600 window):

- 600 small pictures: the first screen makes 23 requests for its 23 picture files. Scrolling the whole list in 300 frames (about a screen every 100 ms): 8.3 ms median frame, 8.5 ms worst, and 454 of the 578 pictures not yet seen were asked for. At that speed a cell lives about as long as the pause, so the pause saves little.
- 300 pictures of 3000 × 2000 that Windows had never seen: the whole list in 60 frames asked for none. Then the list in 162 frames asked for 246; frames stayed at 8.3 ms median, 8.5 ms worst, during the scroll and while the thumbnails were being made, and all were answered within 3.4 s. The app held 109 MB and 198 threads afterwards (the pool of blocking threads grows with the burst).
- The re-plan trigger (median frame over 16 ms, or the app stalling) did not fire.

Checked in the running app: the look (screenshot: each picture its own colour and proportions, the folder and a text-in-a-png file their icons, no error line), a picture replaced on disk redrawn in its new colour without a key pressed, pictures at rest all with their thumbnail, the details view of the same folder making no thumbnail request.

Not checked: videos and PDFs (they depend on what is installed), a thumbnail handler that hangs.

### Slice 4: the view is kept in the session (2026-12-09)

A tab left as a grid is a grid after a restart. Switching a tab's view saves the session, as opening a folder does.

- **The file:** each pane gains a list `views` beside `tabs`, one name per tab in the same order: `{"tabs":["C:\\Users",null],"views":["grid","details"],"front":0}`.
- **The version stays 1.** `views` is optional when read (`#[serde(default)]` in `session::Pane`), so a file from before this slice loads as it did, every tab in details, and an older build reading a newer file skips the list. Trade-off: two lists that must stay in step, each kept so in one place (`kept` in `Pane` when saving, `sane` when loading), against a tab as an object, which would have needed a new version and dropped the sessions already on disk.
- **The core keeps `views` as it comes and does not judge it** (`serde_json::Value`): a list of the wrong things, or not a list at all, still loads the tabs. The page judges, in `sane`: anything but a view it knows (`"grid"`, and since slice 5 `"columns"`) is details. So a view this build does not know (a later build's, or a hand edit) costs that tab its view, not the session. A tab the loader drops takes its view with it.

Checked in the running app: the session file written before this slice opened as before, in details, with no error; a grid tab and a details tab were written as `"views":["grid","details"]`; after the app was closed and started again both came back as left (cells in one, rows in the other).

### Slice 5: Miller columns (2026-12-09)

Ctrl+3, or the Columns button, shows the tab's folder as a column: the folders above it as columns to its left, each with the folder on the way marked, and the contents of the folder selected in it as a column to its right. Right goes into the selected folder, Left to the folder above with the folder just left selected; a click on an entry in another column makes that column the tab's, with the entry selected. One `/implement`, not the two the slicing guessed.

- **The column with the keyboard is the tab's folder.** The address, Back, the session, the folder the core watches and the folder the other pane sends to are that folder, as in the other views; Right, Left and a click in another column are `go`, the same call as opening a folder, with the entry to select on arrival. So selection, rename, delete, new folder, copy, cut, paste, send, search and F5 are the code the other views use, untouched. **This is not the slice's first sketch**, which had the address show the deepest folder: the deepest column here is a look into the selected folder, and the address names the folder that Delete, paste and new folder act on. Trade-off: one more Right than Finder to act inside the folder being looked at.
- **The other columns are listed by the page** with `list_dir`, into a small map kept in `Tab` (`beside`), holding only the folders on screen: the folders above are asked once and again only when new; the selected folder is asked after it has been selected for 150 ms (`NEXT_PAUSE`), so holding Down lists only the folder stopped on.
- **They can be stale.** The core watches the tab's folder only. The columns beside it are listed again on F5; a folder that leaves the screen and comes back is listed again. Trade-off: a file another program makes in a folder above shows after F5, against the core watching several folders per pane.
- **A folder above that cannot be listed is left out**, with no error line: it is context, not the folder asked for.
- **One width, 220 px** (`COLUMN`), names cut with an ellipsis, each column a react-virtuoso `Virtuoso`, so only the rows in view are in the page. The list scrolls sideways to its end whenever the columns change, which keeps the tab's column and the one after it in view. Trade-off: scrolling left by hand to look at a folder above lasts until the next move.
- **The keyboard stays with the list**, not with a column: a click focuses the column's own scroller, and the list takes the focus back (a rename field keeps it). Columns come and go as folders are opened; the list does not.
- **Search** shows its hits as the one column, each hit's folder in its tooltip; Left and Right do nothing there.
- **The session:** `"columns"` is a view name `sane` accepts; a build from before this slice opens such a tab in details (slice 4's rule).

Measured in the debug build, on the 100,000-file folder as a column: 20 rows in the page; 300 frames scrolling 100 px a frame and 300 jumping 8,665 px a frame both at a median of 8.3 ms, none over 16 ms, the same as details. From a Right or Left key press to the column drawn: 15–30 ms on local folders (170 ms the first time after the view is entered, when nine folders above are listed). The re-plan trigger (over 16 ms median, or over 100 ms a move) did not fire.

Checked in the running app: the look (screenshot: three columns in view of ten, the folder on the way marked paler than the selection); Right three times and Left three times with real key presses, the address and the keyboard's column right after each, that column in view each time; a file renamed with F2 and another deleted in a column, both done on disk; a click in the next column and in one two to the left; a search as one column and the columns back after it; closed and started again, the tab came back in columns.

Found in review and fixed the same day: every column is a `list_dir`, and the core remembered only the last 8 folders listed (`Listed::KEPT` in `src-tauri/src/lib.rs`) when deciding where a paste or a send may go, so eight or more columns deep the columns pushed the tab's own folder out, and a paste into a folder that cannot be watched (some network shares) was refused. The core now keeps 32. Trade-off: a folder stays acceptable to paste into for longer after it has left the screen; it is still only a folder this app listed. A path over about 30 folders deep in columns, in a folder that cannot be watched, would meet the old refusal again.

Not checked: network folders (a slow share would make each new column wait on its listing), a path deeper than about ten folders by eye.

### Slice 6: hidden entries (2026-12-09)

A folder no longer lists what Windows marks hidden. Ctrl+H, or the Hidden button beside the view buttons, shows those entries, dimmed, and hides them again. One choice for the window: both panes, every tab, all three views and the columns beside a folder. It is kept in the session. This closes milestone 4.

- **Hidden means the hidden attribute, not system.** The plan said "hidden or system"; the running app showed why not: on this machine `AppData\Local` is marked system and not hidden, and so is any folder Windows gives its own icon. Explorer shows those, and so does this. The system's own files (`NTUSER.DAT`, `desktop.ini`, `$Recycle.Bin`, the old junctions `Application Data` and `My Documents` that answer "Access is denied") are hidden as well as system, so they go with the rest. There is one switch, not Explorer's two.
- **The flag** is `Entry.hidden`, read from the metadata the folder read already returns (`listing::hidden`): no extra call per file.
- **The core leaves them out**: `list_dir` takes `hidden` (show them) and drops flagged entries otherwise. The page holds the choice (`Hidden` context in `src/App.tsx`, set by `App`), passes it with every listing, and on a switch lists again through `reload`, which keeps the selection by path. Trade-off: a switch costs one folder read, against filtering in the page, which would be instant but would have every row number in `Tab` remapped.
- **A tab behind** lists again when it comes to the front, as it already did. A folder still opening when the switch is pressed is listed again when it arrives. So is a column still being listed. A rename in progress is ended by the switch, since its entry may leave the list.
- **Search is not filtered** (see Deferred). A hit carries the flag (the walk through `Entry::read`, the indexer's hits through `indexer::entry` in the core, which reads the entry's own attributes, not those of what a link leads to) and is dimmed.
- **Columns:** with hidden entries off, a hidden folder above the tab's folder is not in its parent's column, so nothing is marked there, and Left out of it lands on the first entry.
- **The session** gains `"hidden": true|false` at the top, optional when read (`#[serde(default)]`): the version stays 1 and a file from before loads with them left out.
- **Dimmed** is the class `faint` (half opacity) on the row, cell or column row.

Measured in the debug build: the home folder listed 112 entries without and 134 with, the same counts as `Get-ChildItem` without and with `-Force`. On the 100,000-file folder a switch took 754–812 ms from the key to the list drawn again, the same as opening that folder (734–773 ms); in the longer check run, where the folder had just been opened after other views, the first switch took 1.4 s both times it was measured, and why is not known. So the re-plan trigger (over 1 s) fired in two readings of eight; filtering in the page instead is the way out if it grates.

Checked in the running app: the home folder without `AppData` and with it dimmed, by a real Ctrl+H, the list keeping the keyboard; a selected file still selected after the switch put a hidden file above it; hidden files dimmed in details (screenshot), grid and columns; in columns under `AppData\Local` with them off, the home folder's column without `AppData`; closed and started again with them shown, they were shown.

Not checked: a network folder, where the attribute may not mean the same; a search with a hidden hit in the running app (tests only).

## Milestone 5: preview

Done when: in the running app Space on a selected file shows what is in it, large, over the window (a picture, a video, a sound, a PDF, or text with code coloured), the arrow keys go on to the next file and Space or Escape closes it; and Alt+P shows the same beside the files in a pane that follows the selection and comes back after a restart.

Out of scope: Office files, archives, fonts and 3D models; Windows' own preview handlers; rendering Markdown or HTML (both show as text); editing; zoom and pan; search inside a preview; printing; a preview of several files at once; converting a format WebView2 cannot decode.

Assumed, not asked:
- One preview for the window, not one per pane: it shows the entry the keyboard is on in the active pane's front tab, search hits included.
- Keys: Space for Quick Look, as on a Mac; Alt+P for the pane, as in Explorer. Cheap to change.
- A folder, or a file of a type not listed, shows its large icon, name, size and date. Nothing in it is read.
- A file kept online only (OneDrive) is not read, since reading it would download it (assumption 4); the preview says so.

### Decisions that are expensive to reverse

1. **Pictures, video, sound and PDF reach the page through a second URI scheme the core serves** (`content`), answering byte ranges. Not through `icon`, which stays small pictures at fixed sizes, and not through Tauri's built-in asset protocol, which would serve any file in its scope, web pages and scripts included, as whatever type it looks like. Ours serves a fixed list of types by extension, sends the type from that list with `nosniff`, takes only full plain paths (`fileops::ordinary`) and opens files read-only. Trade-off: we own range handling (about a screen of code), and the page can now be shown the whole of such a file, where it could only get a thumbnail before. The page is this app's own, with no remote content, so that is accepted; widening the list to anything that can run script in a frame (`html`, `svg` outside an `<img>`) is not.
2. **Text reaches the page through a command** that returns the first part of the file, already decoded, not through the scheme. Trade-off: one size limit and one place that decides what is text, at the price of not scrolling to the end of a huge log. The page puts it in as text, never as markup.
3. **The pane's state is an added, optional field in the session file** (`preview`), the version staying 1, as `views` and `hidden` were.

Everything else (the size of the overlay, the side the pane is on, the limits in numbers) is decided inside its slice.

### Slices

| # | Slice | Depends on | Status |
|---|---|---|---|
| 1 | Quick Look for pictures | — | done, see "Slice 1: Quick Look for pictures" |
| 2 | Video, sound and PDF | 1 | done, see "Slice 2: video, sound and PDF in Quick Look" |
| 3 | Text and code, uncoloured | 1 | done, see "Slice 3: text and code in Quick Look" |
| 4 | Code colours | 3 | done, see "Slice 4: code colours" |
| 5 | The preview pane | 1 | done, see "Slice 5: the preview pane" |
| 6 | The pane is kept in the session | 5 | done, see "Slice 6: the pane is kept in the session" |

Slice 1 comes first because it carries the unknown: whether WebView2 plays and seeks a video, and opens its PDF viewer in a frame, from a scheme the app serves. It starts by trying both by hand with a throwaway page, and writes down the answer, the time to the first frame of a video over 1 GB and the app's memory while it plays. If seeking does not work or a large file is read whole, slice 2 is re-planned around a server on the loopback address or WebView2's folder mapping; if the PDF viewer does not open, PDF shows its large thumbnail instead, or pdf.js is weighed as a dependency. Pictures and text do not depend on the answer.

**1. Quick Look for pictures** — Space → overlay → `<img>` → `content` scheme → core → the file's bytes.
- Given a picture is selected, when Space is pressed, then it shows over the window, fitted and never enlarged past its own size, with its name.
- Given Quick Look is open, when Space or Escape is pressed, then it closes and the list has the keyboard, the same entry selected; Escape does not also clear a search.
- Given Quick Look is open, when an arrow key is pressed, then the selection moves as it would in the list and the preview follows it.
- Given Quick Look is open, when Delete, F2, Enter or Ctrl+V is pressed, then no file is touched or opened.
- Given a name is being typed (rename, address, search), when Space is pressed, then it types a space.
- Given a folder or a type not previewed, when Space is pressed, then its large icon, name, size and date show and its content is not asked for.
- Given a picture that cannot be decoded, is removed meanwhile or may not be read, then the preview says it cannot be shown and the app goes on.
- Given a path that is not a full plain one, a folder, or a type not on the list, when the scheme is asked, then it is refused.
- Given a file kept online only, when the scheme is asked, then it is refused without being read and the preview says why.
- Given a picture is open in Quick Look, when another program renames or deletes it, then it can: no handle is held.

**2. Video, sound and PDF** — the same overlay, with the webview's own player and PDF viewer.
- Given a video is selected, when Space is pressed, then it plays with its controls; when the preview closes or moves on, then it stops.
- Given a range is asked for, then only those bytes are read and the answer is a 206 naming them; given one past the end, then a 416.
- Given a video over 1 GB, when the player is dragged near its end, then it goes on from there and the app's memory does not grow by the file's size.
- Given a format WebView2 cannot decode, then the preview says so and shows the file's icon.
- Given a PDF, when Space is pressed, then its pages show and can be scrolled, and Escape still closes the preview.

Escape inside the PDF viewer is the trap here: its frame takes the keyboard.

**3. Text and code, uncoloured** — Space on a text file → a command → the first part of it as text.
- Given a UTF-8 file, with or without a byte order mark, or a UTF-16 file with one, when Space is pressed, then its text shows in a fixed-width font, its letters right.
- Given a file larger than the limit, then its first part shows and the preview says it is cut; a letter split by the cut is left out.
- Given a file with a text name and binary content, then it shows as a type not previewed.
- Given a file holding `<script>` or HTML, then it shows as written and nothing runs.
- Given an empty file, then the preview says it is empty.
- Given the selection moves on before the text arrives, then the late answer is dropped.
- Given a path the scheme would refuse, then the command refuses it too.

**4–6, one line each until they are next:**
- **4. Code colours** — shiki, loaded when the first code file is previewed, colouring by extension with the theme the app uses; the plain text shows first and stays if colouring fails or the file is too long to colour without a stall (the length is measured in the slice).
- **5. The preview pane** — Alt+P or its button shows the same preview beside the panes, following the selection after a short pause so that holding Down asks for nothing on the way; video does not start by itself there; the list keeps the keyboard.
- **6. The pane is kept in the session** — decision 3: shown or not is saved and restored; a session without the field opens without the pane.

### Video and PDF from a scheme (2026-12-16)

A throwaway app (debug build, WebView2) with a scheme answering byte ranges, each answer capped. The video: 1.6 GB, 1080p at 80 Mbit/s, its index at the end of the file.

| Measure | 1 MB answers | 8 MB answers |
|---|---|---|
| First frame | 54 ms | 163 ms |
| Seek to 95% of the length | about 1.9 s | about 0.7 s |
| Core's memory while playing | 7 MB | 7 MB |
| All the app's processes, before and while playing | 160 and 471 MB | 154 and 491 MB |

- The player asks for an open-ended range, takes the shorter answer and asks on from there; the file is never read whole. No frames were dropped.
- A PDF opens in WebView2's own viewer in a frame. Once clicked, the viewer has the keyboard and **Escape does not reach the page**; slice 2 has to solve that.
- The re-plan trigger did not fire: slice 2 stays as designed.

### Slice 1: Quick Look for pictures (2026-12-16)

Space shows the entry the keyboard is on over the window: a picture whole, anything else its large icon, name, size and date. The arrow keys move the selection as in the list and the preview follows; Space, Escape or a click beside the picture closes it.

- **The scheme:** `http://content.localhost/?path=…&v=<modified time>` (`src-tauri/src/content.rs`). `asked` takes only full plain paths whose type is on a fixed list (jpg, jpeg, png, gif, bmp, webp, avif, ico) and answers with that type and `nosniff`; anything else is a 400. `v` is for the page alone: a changed file is a new address. SVG is left out because it can carry script, TIFF and HEIC because WebView2 does not decode them; they show as any other file.
- **Read whole, at most 200 MB**, so that a huge file named `.jpg` cannot fill the memory. No ranges yet: slice 2 brings them with the video that needs them. No handle is kept.
- **Online-only files:** an `<img>` cannot say why it failed, so the listing says it up front: `Entry.online`, from the attributes the folder read already returns. The page then asks for nothing. The core refuses such a file too.
- **The window over the list is the browser's own modal `<dialog>`**, so nothing behind it takes a click or a key. Its key handler gives arrows to the list's own handler and ignores the rest, so Delete, F2, Enter and paste do nothing. The keys taken on the window (tabs, views, split, hidden entries) wait while a dialog is open (`covered`); F5 still works.
- **A pause of 120 ms before a picture is asked for**, the thumbnails' pause. Trade-off: every picture comes that much later, the first one too.

Measured in the debug build on twenty photos of 8000 × 6000 (33 MB each), 120 Hz display, Down held at a keyboard's rate:

| | Without the pause | With it |
|---|---|---|
| Worst frame | 508 ms | 25 ms |
| Last photo shown after the key was let go | 3.1 s | 0.34 s |

One such photo shows 0.43 s after the key, 0.31 s without the pause. The core stays at about 20 MB.

Checked in the running app: the look (screenshots of a small picture at its own size, a large one fitted, a file kept online only); a picture renamed by another program while shown; a torn picture; Delete, Enter and Ctrl+W with the preview open, the folder untouched; Space and Escape closing it with the list keeping the keyboard and the selection; the scheme refusing a text file and an online-only one asked for from the page.

Review outcome: nothing blocking. Taken: a second stream inside a file (`a.html:x.png`) is refused; a file that grows while it is read is cut at the limit; a folder kept online only is not called a file; the preview closes when its folder is removed and the one above opens. Checking the review's questions in the app found that Tab took the keyboard out of the preview for good, with nothing in it to go to; Tab now does nothing there (slice 2, with a player's controls in it, has to look at this again). A click on the picture keeps the keyboard. Left: for a link to an online-only file the folder's preview says the picture cannot be shown where a search hit's says why; neither reads it.

Seen once: a run of the core's tests never ended. Its preview tests had finished; which test hung is not known, and 145 runs since have passed.

Not checked: a real OneDrive placeholder (the offline attribute, set by hand, stood in for it), the grid and columns by eye (tests only), a display scaled above 100%.

### Slice 2: video, sound and PDF in Quick Look (2026-12-16)

Space on a video or a sound plays it, with the webview's own controls; on a PDF it opens the webview's own viewer in a frame. Closing the preview or moving on takes the player away and stops the sound.

- **Types:** mp4, m4v, mov, mkv, webm; mp3, wav, flac, ogg, opus, m4a, aac; pdf. Each was seen playing. HEVC in an mp4 played on this machine, which needs Windows' decoder. avi, wmv and wma do not play in WebView2 and show as any other file; one of the listed types with a codec it cannot decode says it cannot be shown.
- **Byte ranges** (`content::answer`): a `Range` gets a 206 with at most 4 MB, and the player asks on from there; each piece opens and closes the file. A range past the end is a 416; one that makes no sense, or several at once, is ignored, as HTTP says. The 200 MB limit is for whole answers only, so it applies to pictures and PDFs, which are asked for whole, and not to what plays.
- **The keyboard stays with the preview:** arrows go to the next file, Space and Escape close, whatever was clicked last. A PDF's viewer takes the keyboard when it opens or is clicked and no key then reaches the page, so the page takes it back when its window loses it to the frame. Trade-off: a player and the viewer are worked with the mouse and wheel only, and nothing can be typed in the viewer's page box or search.
- **Escape in a full-screen video** leaves full screen; the next one closes the preview.
- **PDF is the one type on the list that is not inert.** It runs in the browser's viewer, in a frame of another origin. A web page named `.pdf` is answered as a PDF with `nosniff` and the viewer refuses it; its script did not run. A link in a PDF opens nothing, clicked with or without Ctrl or Shift, and neither does an address or a script run when it opens (tried against a local server, which was never asked). Should a viewer ever allow it, `index.html` lets a frame load only the core's `content` scheme (`frame-src`); a frame sent elsewhere by hand loaded before that line and does not since.
- **No Download in the player's menu:** it would ask for the file whole, which one over 200 MB is not answered.

Measured in the debug build: a 1.6 GB video (1920 × 1080, 80 Mbit/s) seeks to 95% in 0.8 to 1.1 s, with the core at 14 to 16 MB before and after.

Checked in the running app: every type above played on Space without a click; all of 24 players passed over or closed stopped within 50 ms; a video paused by a click, then the arrow keys; a PDF clicked and scrolled, then the arrow keys; full screen and Escape; a video renamed by another program while it played (it starts again under its new name); a torn video and a missing PDF, which say they cannot be shown; a damaged PDF, which shows the viewer's own message, since a frame does not report failure.

Review outcome: nothing blocking. Taken: a test that several ranges at once do not get a large file whole; the two points above about frames and Download. Left: a file cut short between its size being read and its bytes gets a 416 with the old length, and shows as a failure until the listing catches up. Opening the file first would cure that, but opening an online-only file can start its download.

Not checked: the viewer's keyboard after switching to another program and back; Print and Save in the viewer; a machine without the HEVC decoder; a display scaled above 100%.

### Slice 3: text and code in Quick Look (2026-12-16)

Space on a text file shows its first 512 KB, as written, in a fixed-width font with long lines wrapped. Page Up, Page Down, Home and End scroll it; the arrow keys go to the next file as before.

- **The command:** `read_text` (`content::text`) takes the paths the `content` scheme would take, of any type, and reads at most 512 KB. It answers with the decoded text and whether there is more, with nothing if the file holds no text, or with an error if it may not be read.
- **What is text:** the page asks for a file by its type (`SHOWN`: text, data, markup and code types, and names without an extension); the core then looks inside. A NUL character means it is something else, the rule git uses, and the file shows as a type not previewed: so does an MPEG video named `.ts`. Trade-off: the list is in the page only, so the core hands the page the start of any plain file that holds text. The page is this app's own, with no remote content, and can already open or delete any file.
- **Encodings:** UTF-8, and UTF-16 that starts with its mark. Anything older shows its accents as replacement characters (a `shortcut:` comment names the way out); UTF-16 without a mark counts as no text.
- **Markup is never run:** the text is put in as text. HTML and SVG show as source.
- **Blocks of 100 lines, those off screen skipped** (`content-visibility: auto`). In one piece a text is far too slow to scroll. A block cannot help a file that is one endless line, and that set the limit.

Worst frame while scrolling, measured in WebView2 before anything was built, in steps of up to a twentieth of the text (the first row in fortieths):

| Held as | 256 KB of code | 1 MB of code |
|---|---|---|
| One piece | 601 ms | 5,871 ms |
| Blocks of 100 lines | 32 ms | 103 ms |
| Blocks of 100 lines, skipped off screen | 21 ms | 28 ms |
| One endless line, in either | 120 ms | 1,463 ms (331 ms at 512 KB) |

In the app (debug build): a 100 MB log shows 0.27 s after the key, the pause included, with the core at 11 MB; turning the wheel over it and over 67 KB of code, no frame took more than 11 ms.

Checked in the running app: UTF-8 with a mark and both kinds of UTF-16, with Windows line endings; the end of a cut log; a file of one line; HTML with a script and a failing image, neither of which ran; an empty file; a program named `.txt`; a name without an extension; a file renamed by another program while shown; Page Down, End and Home; text selected with the mouse and let go beside it, the preview staying open and the lines coming back as written.

- **A file written to while it is shown** is read again and the text stays where it was scrolled. The other previews start afresh when their file changes; done so, a log written every 300 ms was off the screen 38% of the time and went back to its start at every write. Now it is never off, and a log in use can be followed. A text that could not be read is tried again the same way.

Review outcome: nothing blocking. Taken: the log above, which the review asked about; an empty block after a text of exactly 100, 200, … lines, which made the scrollbar too long; a letter split by the cut, left in if a bad byte came earlier in the file. A second look at those fixes found that a shown text which was emptied, locked or replaced by something else took the keyboard with it; the preview now takes it back, seen in the app.

Not checked: a network folder; a display scaled above 100%.

### Slice 4: code colours (2026-12-16)

Code in a preview is coloured with shiki in VS Code's dark colours (`dark-plus`; the app is dark only). The plain text shows first, as before; the colours come from the top down, and the text stays plain where there are none.

- **In a worker** (`src/colour.worker.ts`), one for the window, kept with the languages it has loaded. Done in the page, the first 100 lines of a language not used before would hold the window for up to a quarter of a second.
- **Block by block:** the text's blocks of 100 lines are coloured in order, shiki's grammar state carried from one to the next, so a comment goes on across them. What is done is handed over about every 16 ms, and between two such stints a newer request, or the preview closing, ends the work.
- **Only the first 256 KB is coloured** (about 6,000 lines). More costs nothing while it shows, but taking it off the screen does: with 512 KB in colour, closing held the window for 48 to 79 ms; with 256 KB, for 28 to 66 ms, mostly under 50.
- **Which language:** by the file's type, or its whole name (`Makefile`); shiki knows most types, `LANGUAGES` in `src/colour.ts` adds the rest. Logs, CSV and TSV stay plain, and so does any line of 5,000 letters or more.
- **All of shiki's languages come along**, loaded one by one as needed: 8.8 MB of files, 1.7 MB in the debug program. Trade-off: no list of ours to keep, for languages nobody here will open.
- **A file saved while it is shown:** a block whose text is the same keeps its colours until new ones come, so nothing blinks but what changed. One touched but not changed is not coloured again.
- **Pieces go into the page as text** in `<span>`s, never as the HTML shiki can make.

Why the WebAssembly engine, on 512 KB of real source in each of nine languages, in headless Edge:

| | JavaScript engine | WebAssembly engine |
|---|---|---|
| First 100 lines, language not used before | 26–1,239 ms | 5–245 ms |
| Each later 100 lines, median | 2–10 ms | 2–14 ms |
| All 512 KB | 0.7–4.2 s | 0.7–5.0 s |

In the app (debug build): first colours 0.2 to 0.8 s after the key on a fresh start, the 120 ms pause included, and 0.15 to 0.2 s once the language is loaded (one reading of 1.1 s, where the plain text was as late). While a 512 KB file was being coloured the worst frame was mostly 14 to 53 ms. Down held through twenty code files: 13 ms. All the app's processes together grew from about 690 to 860 MB over one of each kind of file.

Seen once and not explained: a first file still without colours after 1.5 s. Fifteen fresh starts since, and 300 rounds of quick requests, lost none; most likely a slow start.

A file that is one endless line takes the window about 0.3 s to show. It gets no colours; this is the browser laying the line out, as since slice 3.

Checked in the running app, with screenshots: TypeScript, Rust, CSS, Markdown, a C header, HTML and a Makefile; the end of a cut file; a file saved while shown, the scroll position and the keyboard staying.

Known limits, found in review and left:

- Text selected in a block before its colours arrive loses the selection when they do, as it does in a block that changes when the file is saved.
- A stop is seen only between blocks. Dense generated code takes up to 5.6 s per 100 KB (C++, in Node; ordinary lines 2 s or less), so after such a file the next one's colours can be seconds late. A shorter line limit does not help: 1,000 letters cost as much per KB as 4,900.
- The worker starts with the first text of any kind, since it is what decides the language; shiki itself and its languages load with the first code file.
- If shiki cannot be loaded, text stays plain until the app is started again.

### Slice 5: the preview pane (2026-12-16)

Alt+P, or the Preview button beside Split, shows the preview in a pane on the right, 35% of the window wide. It follows the selection of the tab in front of the active pane, search hits included. The core did not change.

- **Who draws it:** `App` draws an empty `<aside>`; the tab whose entry it is fills it through a portal (`Beside`). Nothing is passed up, so an arrow key does not draw the whole window again. React's events still go up through the tab and its pane, so `App` ignores a click or focus outside a pane when it decides which one is active.
- **It settles first:** the pane moves on once the selection has held for 120 ms, the last file staying until then. Holding Down asks for nothing on the way.
- **The same `Preview` as Quick Look**, with `beside`: video and sound wait for their play button, and a text does not take the keyboard. While Quick Look is open the pane is empty, so that nothing plays twice.
- **The keyboard stays with the list.** A click in a text or a player, or with one pane Tab, takes it there, to scroll or copy; Escape, a click beside it, or its going away gives it back. A PDF's viewer gives it back at once to whatever had it, since no key reaches the app from there: a PDF is scrolled with the wheel.
- **A narrow list** (under 360 px, as with two panes beside a preview in an 800 px window) drops its Modified column. The toolbar goes on to a second line where the address would have no room, with or without a preview.

Trade-off: with the pane open, every file stopped on is read, the first in each folder opened included. Files kept online only are not.

Measured in the app (debug build, 800 × 600): Down held through 100 pictures, videos, PDFs and code files, worst frame 12 ms; the same files one by one, each shown, 38 ms. All the app's processes together came to about 1 GB after 100 files and stayed there for 300 more; half of that is the indexer. A PDF opening beside a field being typed in does not take the keyboard: no letter lost in six tries.

Checked in the running app, with screenshots: every kind of file; Quick Look over a playing video; a video renamed and a text deleted by another program while shown; a PDF clicked, then the arrow keys; a search whose first hit is a PDF; two panes; Escape in a full-screen video, which leaves full screen first; F5 with the keyboard in the text, which stays there.

Left out: dragging the pane's width, the pane below the files, several selected files at once.

### Slice 6: the pane is kept in the session (2026-12-16)

Whether the preview pane is open is a field of the session file (`preview`), kept and brought back as `hidden` is. The version stays 1: a file from before it opens without the pane and is not written again for it, and an older build ignores the field and drops it at its next save.

Started 20 times by turns in the app (debug build), with a picture as the first file: the files are there after 512 ms with the pane and 513 ms without (median). Trade-off: with the pane kept open, the first file of the folder started in is read, unless it is kept online only.

Checked in the running app: a session file from before the field; the pane open, then closed, each across a restart; two panes with the pane open on a PDF or a video, the keyboard in the list it was in; and the milestone's "done when" from end to end, on a picture, a video, a sound, a PDF and code.

## Milestone 6: extras

Done when: in the running app Enter on a zip, 7z, rar or tar shows what is in it like a folder, and its files can be looked at, opened and copied out; with the window closed, Alt+Space in any program opens a small box that finds a file on any drive and opens it; and Win+E brings up this app, while it runs, until that is switched off again.

Decided with the user (2026-12-16): the hotkey opens a small search box of its own, not the window; closing the window leaves the app in the tray, and it does not start with Windows; archives are read only.

Out of scope: adding to, renaming in or deleting from an archive, and making one; an archive inside an archive (it opens with its own program); archives behind a password (the app says so); search inside an archive; starting programs, sums or commands from the box; choosing other keys; starting with Windows; taking over folders opened by other programs.

Assumed, not asked:
- Enter or a double click goes into an archive. Ctrl+Enter opens it with its own program, as Enter did until now.
- Files that are archives underneath but not used as such (`docx`, `jar`, `apk`) open with their program, as before. So does a `gz` that is not a `tar.gz`.
- Alt+Space is the key. If another program has it, the tray menu says so and the box opens from there.
- Win+E brings the window forward as it was left, rather than opening a new tab.

### What was checked first (2026-12-16)

Through the shell's own objects, from a script, Windows 11 build 26300:

| | zip | 7z | tar.gz |
|---|---|---|---|
| Opens as a folder | yes | yes | yes |
| Letters such as `ả` right | not tried | not tried | yes |
| A path into it (`t.7z\d`) opens | yes | yes | yes |
| A file copied out of it | yes | yes | yes |
| The copy keeps the mark of a downloaded file | yes | yes | yes |

A zip of 200 files opened in 0.2 s; **one of 50,000 files took 11 s the first time**, and one folder of it 21 ms after that. A zip cut short opened as an empty folder, with no error. No `rar` was at hand. `tar.exe`, which also comes with Windows, listed the 50,000 in 0.5 s, but skipped every name with a letter such as `ả`.

Win+E goes through a registered class (`{52205fd8-5dfb-447d-801a-d0b52f2e83e1}`, `shell\opennewwindow\command`) that a user's own registry entry can stand in front of, without administrator rights. Tried in slice 6: this build ignores it.

### Decisions that are expensive to reverse

1. **Archives are read by the Windows shell**, through the same interfaces that copy and delete files here, not by libraries of our own. No dependency, the formats Explorer has, its password and damage handling, and the mark of a downloaded file kept. Trade-off: it is slow to open a very large zip, and what it cannot do, we cannot do. Reading is behind one module, so a library for zip alone could take over there.
2. **A path into an archive is written as Windows writes it**, `C:\a.zip\folder\file`, in the address field, the history and the session file. The core finds where the archive ends by looking for the part that is a file. Trade-off: every command that takes a path has to decide about such a one. Those that change something refuse it.
3. **The app outlives its window.** Closing hides it, with its tabs; the tray icon shows it or quits. Trade-off: about 500 MB stay in use, most of it the index, for a box that answers at once. The indexer stays query-only and ends when the app does, as now.
4. **Win+E is caught by a keyboard hook while the app runs**, switched on and off in the tray menu. It was to be a key in the registry, which Windows turned out to ignore (slice 6). Trade-off: Win+E cannot start the app, and every key typed passes through the app while it is on; nothing is left behind when the app ends.

### Slices

| # | Slice | Depends on | Status |
|---|---|---|---|
| 1 | An archive opens as a folder | — | done, see "Slice 1: an archive opens as a folder" |
| 2 | Looking at and opening a file in an archive | 1 | done, see "Slice 2: looking at and opening a file in an archive" |
| 3 | Copying out of an archive | 1 | done, see "Slice 3: copying out of an archive" |
| 4 | The app stays in the tray | — | done, see "Slice 4: the app stays in the tray" |
| 5 | The search box on Alt+Space | 4 | done, see "Slice 5: the search box on Alt+Space" |
| 6 | Win+E | 4 | done, see "Slice 6: Win+E" |

Slice 1 comes first: every archive slice rests on the shell being usable from the core, and fast enough. It starts by measuring that from Rust, for a zip of 50,000 files and for a `rar`. If a zip of some thousand files takes over a second, zip gets a library, weighed there; the other formats stay with the shell. Slice 6 starts by trying the registry entry by hand, which needs the user's yes; if this build ignores it, the choice is between catching the key while the app runs and dropping the slice.

**1. An archive opens as a folder** — Enter on an archive → `list_dir` → the shell → the same views.
- Given a zip, 7z, rar or tar, when Enter is pressed on it or it is double-clicked, then its entries show with name, size and date, folders first; Enter goes into a folder in it, and Back, Up, the address field and the columns view work as for folders.
- Given an archive is open, when Up is pressed at its top, then the folder it lies in shows with the archive selected.
- Given a name with letters such as `ả`, then it shows right.
- Given an archive is open, when Delete, F2, Ctrl+X, Ctrl+V or Ctrl+Shift+N is pressed, then nothing changes and the app says that archives are read only; the core refuses them too.
- Given a large archive is being opened, then the window goes on working, and going elsewhere does not wait for it.
- Given a file that is not the archive its name says, or is damaged, then the app says it cannot be read, or shows it empty where Windows reports no error.
- Given a tab in an archive, when the app starts again, then the tab is back in it, or in the folder above if the archive is gone.
- Given an entry whose name would lead out of the archive (`..\x`), then it is not followed.
- Given Ctrl+Enter on an archive, then it opens with its own program.

**2. Looking at and opening a file in an archive** — the file is copied out to a folder of the app's own, then shown or opened from there.
- Given a file in an archive is selected, when Space is pressed or the preview pane is open, then it shows as it would in a folder.
- Given Enter on a file in an archive, then it opens with its program from a copy, which keeps the mark of a downloaded file.
- Given a file too large to copy out without a wait (the size is measured in the slice), then the preview says so rather than copying it.
- Given the selection moves on before the copy is there, then the late one is not shown.
- Given the app quits, or starts after it was ended, then the copies it made are gone, and nothing else is.

**3. Copying out of an archive** — the copy keys there are, into a folder.
- Given entries in an archive, when they are copied and pasted into a folder here, or sent to the other pane, then they are there, folders with what is in them, with Windows' own progress and questions.
- Given they are pasted in Explorer, then they arrive there too.
- Given the archive is the target, then nothing happens and the app says why.
- Given an archive behind a password, then the app says it cannot be read; no empty file is left.

**4–6, one line each until they are next:**
- **4. The app stays in the tray** — closing the window hides it with its tabs and stops what plays; a click on the tray icon, or starting the app again, brings it back as it was; Quit in its menu ends the app and the indexer; signing out is not held up.
- **5. The search box on Alt+Space** — a small window over any program, the keyboard in it; hits from all drives as one types; Enter opens, Ctrl+Enter shows the file in the app, Escape or a click elsewhere closes; the key taken by another program is said, not fatal.
- **6. Win+E** — a tray menu entry that switches it on and off; on, Win+E brings the window up while the app runs; off, Windows' Explorer is back as it was.

### Slice 1: an archive opens as a folder (2026-12-16)

Enter, or a double click, on a `zip`, `7z`, `rar`, `tar`, `tgz` or `tar.gz` goes into it, in all three views; Ctrl+Enter opens it with its own program.

- **The core** (`archive.rs`): `holding` finds the archive in a path, the part that is a file with such a name, and asks the disk about parts with such a name only. `list` reads one folder of it through `IShellItem`, on a thread of its own. `listing::list_dir` hands over to it and marks the listing and its entries `packed`; the page goes by that mark, not by the path.
- **Names** that are more than one name (`..\x`, `C:x`) are not listed, whatever the shell makes of them.
- **Read only:** every command that changes something already asks for a path that is on the disk, so the core refuses one in an archive; tests pin that. The page refuses first, in one sentence; a paste or a move into one from elsewhere gets the same from the core.
- **Icons go by type:** the `icon` scheme also takes `type=txt` or `folder=1` and asks Windows about a made-up file (`IFileSystemBindData`). Asking for an entry's own path would open the archive once for every row.
- **Up selects the folder just left**, for plain folders too, as Explorer does. And when the folder above is gone with the open one, the nearest one left opens, where the old list stayed up before.

Timed from Rust (release build), one folder of the archive at a time:

| Archive | First time | Every step after |
|---|---|---|
| zip, 200 files | 0.1 s | 0.05 s |
| zip, 3,000 files | 0.4–0.8 s | 0.25 s |
| zip, 10,000 files | 1.5 s | 0.7–0.8 s |
| zip, 50,000 files | 7 s | not measured |
| rar, 3,000 files; tgz, 10,000 | 0.1 s | 0.05–0.2 s |

So zip got no library: of 2,817 on this machine's D: drive, the median holds 12 files and 15 hold over 3,000. The `zip` crate reads the 10,000 in about 20 ms, and would go into `archive.rs` if such zips are opened often. The window goes on working meanwhile: worst frame 15 ms while the 10,000 opened (debug build).

Known limits: nothing shows that a large archive is being opened; a `7z` that is none shows one empty entry, with no error from Windows; an archive changed by another program is noticed on F5, not by itself; a folder in a zip often has no date, since the zip has none.

Checked in the running app: all six endings, names with `ả`, a zip and a `rar` behind a password (the zip lists its names; a `rar` with hidden names says it is encrypted), a torn and a fake one, going elsewhere while one opens, an archive deleted while open, and a restart inside one. The archive was unchanged after every key that would change a folder.

### Slice 2: looking at and opening a file in an archive (2026-12-16)

Space, the preview pane and Enter work on a file in an archive, from a copy in `%LOCALAPPDATA%\dev.local.explorer\unpacked\<number>\`.

- **The copy** (`unpack.rs`, `archive::copy_out`) is made by the shell's own copy, which works for every format and takes the mark of a downloaded file along. Reading a file as a stream, without a copy, worked for zip only.
- **Previews** are limited to 50 MB to unpack: of the file itself, and in the formats other than zip of the whole archive too, since they are unpacked from the start up to the file. Both, because a 200 KB `tgz` can hold 200 MB of zeros (found in review); a zip that lies about a size is refused by Windows. They are made one at a time, and of those waiting only the newest. The last eight copies are kept and serve again.
- **Enter has no limit.** Windows shows its progress, which can be cancelled, and asks for a password where it can: a zip's classic encryption. For the newer kind (AES, and any `7z` or `rar`) it only has an "Unspecified error", so its error window is off and the app says what it may be, and that Ctrl+Enter opens the archive in its own program.
- **Copies are write-protected**, so that a program asks where to save instead of saving into a file about to go. They go when the app quits, and at the next start if it was ended; one that a program holds waits for the start after.
- **Only plain files.** A `tar` can hold a link posing as a file, to any file there is. Windows makes the link where it is allowed to, and the app would then have shown, opened or write-protected the file it leads to. Found by a test; refused since.

Timed from Rust (release build), one file copied out:

| | Time |
|---|---|
| Small file: zip of 200 files, `tgz`, small `7z` or `rar` | 0.1 s |
| Small file: zip of 3,000 / 10,000 files | 0.6 / 1.3 s |
| 20 / 100 / 400 MB from a 290 MB zip | 0.3 / 1.2 / 4.7 s |
| Any file of a 273 MB `rar` packed as one piece | 3–7 s |
| First / last file of a 277 MB `7z` | 0.1 / 17 s |

Trade-off: with the preview pane open, the first file of an archive is unpacked as soon as the archive is entered, if its type has a preview.

Checked in the running app: picture, video, sound, PDF, code and text out of a zip, `rar`, `7z` and `tgz`; a file over the limit; both kinds of password; Down held through 50 pictures (worst frame 15 ms); a text opened in the editor; a slow one cancelled; the copies gone after a normal quit and after an end by force. Not tried: starting a program from an archive.

### Slice 3: copying out of an archive (2026-12-16)

Ctrl+C and Ctrl+Shift+C work in an archive: into a folder here, into the other pane, and into Explorer.

- **The copy** is the one every paste makes (`fileops::transfer`), with Windows' own progress and questions. `fileops::sources` says what may be copied: what is on the disk, or a plain path into an archive. Moving out of one is refused, also when another program put the cut on the clipboard.
- **The clipboard holds two lists for entries in an archive.** Explorer takes nothing from a list of paths that lead into one, and does not say so. It takes the shell's own list ("Shell IDList Array"), so that goes beside the paths, which a paste here reads. Trade-off: a program that reads paths only may say the file is not there. Ordinary files keep the one list.
- **When not everything arrives** the app says so, and names a password and the folder as what it may be. Windows reports the same for both: done, with something left out. Its own error window is off, since for a password it only has "Unspecified error". What did arrive stays, folders that stayed empty too; no empty file is left. Cancelling and skipping say nothing. Telling the causes apart needs a listener for each file (`IFileOperationProgressSink`).
- **Links in a `tar`:** Windows refused those to a full path, a drive path or a share. One relative to its own place arrives as a link, as it does in Explorer.
- **Many entries at once** are looked up from their folder: by whole path, 3,000 in a zip took 13 s before the copy began, now 0.7 s. The copy itself is Windows' and takes 26 s for 3,000 selected one by one.

Checked in the running app: zip, `7z`, `rar` and `tgz`, by paste here, with Ctrl+V in an Explorer window, and to the other pane; the mark of a download; a taken name replaced, skipped and cancelled; a 2 GB copy cancelled (nothing partial left, worst frame 10 ms); each kind of password, an old zip's only as far as cancelling Windows' question; an archive as the target. Not tried: a full disk.

Known limit: what is copied from a zip in Explorer cannot be pasted here, since Explorer puts no paths on the clipboard for it.

### Slice 4: the app stays in the tray (2026-12-17)

Closing the window hides it. A click on the icon in the notification area, or starting the app again, brings it back with its tabs, selection, size and place, the keyboard in the list. Quit, in the icon's menu (right click), ends the app and with it the indexer.

- **The page is hidden with the window** (`tray::hide`). A page is not told that its window is hidden: what plays went on. Hidden itself, it gets `visibilitychange`, and `App` pauses every player, and one that starts only then (a video still being unpacked); they stay paused when the window is back. Minimised or covered, it does not count as hidden, and music plays on.
- **Work goes on while hidden:** a copy finishes, with Windows' progress and questions on screen, and the open folder is followed.
- **Quit asks nothing.** A copy still running ends with it, as it did when closing ended the app.
- **No icon, no hiding:** if the icon cannot be made, closing ends the app as before, so it never runs on out of reach.
- **Signing out** does not go through closing: the app agrees at once and ends, removing its copies from archives.

Tauri's own `tray-icon` feature, already in the lock file.

Checked in the running app: two panes, closed and brought back, also maximised and minimised; a second start while hidden; a file added meanwhile; a sound in Quick Look; a 12 GB copy; a "replace or skip" question left open; Quit with a copy from an archive there; the end of the session as Windows' Restart Manager asks for it (0.1 s); the indexer, running on while hidden and ended 2 s after Quit. The click and the menu were driven by the messages Windows sends for them, not by hand. Not tried: a real sign-out; restarting the taskbar, after which the library puts the icon back by its source.

### Slice 5: the search box on Alt+Space (2026-12-17)

Alt+Space in any program opens a small box, on the screen the mouse is on, with the keyboard in it. It finds names on every indexed drive as one types. Enter opens a file, or shows a folder or an archive in the app; Ctrl+Enter shows the entry in its folder in the app; Escape, Alt+Space again or a click elsewhere closes it, and the keyboard goes back to the program before.

- **The key** is Windows' own `RegisterHotKey`, on a thread of its own, rather than Tauri's plugin: one call, no dependency. If another program has it, "Search" in the tray menu says so and opens the box. Without a box the key is not taken.
- **The box is a second window, made at start and hidden.** Made at first use, it lost the keyboard at once and closed itself. Cost, debug build, median of 6 starts: the first rows after 557 ms instead of 496, and 51 MB.
- **It asks the index only.** Without one it says so: a walk through one folder would not be every drive.
- **Best names first:** the name itself, then names that start with the text, then the rest, 50 of them. Known limit: the index gives 500 in no useful order, so for a word in very many names the right one may not be among them. The fix is an order in the indexer.
- **Enter before the hits are there** waits for them and opens the first, never one left from the text before.
- **What is shown in the app** comes in a tab of its own in the active pane (event `show-entry`); an open Quick Look closes. With hidden entries off, a hidden one is not selected, only its folder opens.
- **Closing the main window** no longer ends the app by itself, with the box there: without a tray icon it now quits.

Found on the way: going Up in a long list selected the folder left but did not bring it into view. `go` now does, for every way in.

Checked in the real app with real key presses and the index running: the box over another program, with the main window open and closed, in front 2 to 9 ms after the key; text typed at once arrives; Enter at once, Ctrl+Enter, Enter on a folder, Escape, the key twice, a click elsewhere, a right click in the field; the tray menu, Quit (the indexer ends too), and the key held by another program. The core answers in 35 to 150 ms, once 333 for a first search.

Two faults only the real app showed, not the tests:

- WebView2's `scrollIntoView` returns a promise. Returned from an effect, React called it to clean up, and the box stayed blank after its first search. The tests' stand-in now returns one as well.
- The list of a tab just opened has no height for its first four or so frames, and measures with a row that looks like the selected one. The jump to the selected row repeats until the list can scroll. No test covers this: the test page has no layout.

Not checked: a second screen with another scale, and an input method's list of candidates.

### Slice 6: Win+E (2026-12-17)

"Win+E opens this app" in the tray menu, off at first. On, Win+E brings the window forward as it was left, in place of Windows' Explorer. The choice holds for the next start.

**The registry entry was tried first, with the user's yes, and does not work here.** On Windows 11 26300.10251 an entry of the user's own at `HKCU\Software\Classes\CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command` was ignored by Win+E, pressed once about three seconds after it was written; starting `explorer.exe` with no folder did follow it. The entry was removed.

- **A low-level keyboard hook** (`WH_KEYBOARD_LL`), since Windows does not give Win+E to `RegisterHotKey`. It is there only while the entry is on, on a thread of its own: every key typed waits for it. It looks at E and at Win, Shift, Ctrl and Alt, and keeps and writes nothing.
- **Win is masked** by a key that means nothing (0xE8). Without the E, Windows saw Win pressed alone and opened the Start menu.
- **`device_event_filter(Always)`.** The window library listens to the keyboard itself, and the hook got nothing while the app's own window was in front. The app uses none of those events.
- **An E is whose it was as it went down**, until it is up. Otherwise a program where E was held when Win was pressed would never hear of its release.
- **The choice is an empty file, `win-e`**, beside `session.json`: there means on. It follows what came of the switch, not what was asked.

Known limits: without the app running, or with a program running as administrator in front, Win+E opens Windows' Explorer. Windows drops a hook that answers too slowly, without telling; off and on again sets it anew.

Checked in the real app with real key presses: from behind, the tray, minimised, with the app in front and over the search box, the window is in front after 125 to 172 ms, with no Explorer window and no Start menu; typing, Win+Shift+E, Win+D, Alt+Space and Ctrl+T as before; off, and after Quit, Windows' Explorer; still on after a restart. Not checked: a program running as administrator in front, and a hook dropped by Windows.

## Milestone 7: daily use

Done when: in the running app, installed under `Program Files`, a click on a column header sorts the folder by it and the tab still has that order after a restart; files can be dragged between this app and other programs in both directions, and between its panes; and a right click on an entry offers what can be done with it, Windows' own entries included.

Order agreed with the user (2026-12-17): sorting, drag and drop, context menu, installer.

Out of scope: grouping; more columns (type, date created); sorting search hits, which are only the first 500 of what there is; permanent delete and in-app undo; dragging into an archive; dragging with the right button; signing, auto-update and an installer for anyone else; starting with Windows and the indexer as a service.

Assumed, not asked:
- Folders stay above files whatever the order is.
- Each tab has an order of its own, as it has a view. A new tab takes the order of the tab it was opened from.
- Names sort as in Explorer: `file2` before `file10`.
- A drop does what Explorer's does: it moves on the same drive and copies to another; Ctrl copies, Shift moves.
- The installer is for this machine. Its "unknown publisher" warning stays.

### What was checked first (2026-12-17)

Read in the code and the documentation, not tried:

- The core sorts by lower-cased name (`listing::list_dir`). The page never sorts: row numbers stand for entries in the selection, the scroll position and the keyboard, so a new order has to carry the selection over by path, as `reload` does.
- On Windows, Tauri puts its own drop handler in place of WebView2's. While it is there, dragging as web pages do it does not work inside the window, not even from pane to pane. It gives the page the paths and the position, not the keys held, and offers "copy" as the only effect.
- Nothing in Tauri starts a drag out of the window. That is Windows' `DoDragDrop`, called by the core.
- `send` already copies and moves named entries into a folder, but only into one that is open here (`open_here`). A folder's row is not.
- The tray already uses Tauri's native menus, which can also be opened at the mouse.
- The indexer is started from the folder the app lies in (`indexer::beside`), and only a debug build looks elsewhere. The bundle does not contain it yet: an installed app today would have no instant search.
- The installed app and `pnpm tauri dev` would have the same identifier. The second one started would hand over to the first and exit, and they would share one session file.

### Decisions that are expensive to reverse

1. **The core orders by name, the page by anything else.** Names need Windows' own order (its sort keys, see slice 1); dates and sizes are numbers the page already has. So a click on a header does not read the folder again. Trade-off: two places know about order.
2. **Every drag is a Windows drag**, also from one pane to the other. One way in and one way out, and other programs see real files. Trade-off: the page cannot draw the drag itself, and tests of the page stop at the calls to the core.
3. **A drop may go into a folder shown in an open folder**, not only into the open one. The core checks that the parent is open here and that the target is a real folder. This widens what the page may name as a target by one level, and no further.
4. **Windows' own menu runs inside this app's process**, with the extensions other programs put into it. That is the only way to have "Open with", "Properties" or 7-Zip's entries. Trade-off: a bad extension can take the app down. It is therefore behind an entry of our own menu and loaded only when asked for.
5. **The app is installed for the whole machine** (`perMachine`, NSIS), so that only an administrator can replace `indexer.exe`. Trade-off: every update asks for administrator rights.

The session file gets one more list per pane, beside `views`. Older files load without it, and older builds ignore it. The indexer does not change in this milestone.

### Slices

| # | Slice | Depends on | Status |
|---|---|---|---|
| 1 | Sort by column | — | done, see "Slice 1: sort by column" |
| 2 | The order is kept in the session | 1 | done, see "Slice 2: the order is kept in the session" |
| 3 | Dragging files in | — | done, see "Slice 3: dragging files in" |
| 4 | Dragging files out, and between panes | 3 | done, see "Slice 4: dragging files out" |
| 5 | A menu on the right click | — | done, see "Slice 5: a menu on the right click" |
| 6 | Windows' own menu | 5 | done, see "Slice 6: Windows' own menu" |
| 7 | Installed under `Program Files` | — | next |

The riskiest unknown is in slice 4: whether a drag started by the core, off a mouse press that WebView2 has, runs without holding up the window. Slice 3 therefore starts with a throwaway try of both directions. If a drag out does not work, slice 4 is cut to what does, and `send`'s keys stay the way between panes. Slices 1, 2, 5, 6 and 7 do not depend on the answer, which is why sorting can come first.

Slice 7 can be done at any time, and should come first if the app is used daily from a build folder already: a replaced `indexer.exe` there would be elevated by the next accepted prompt.

**1. Sort by column** — a click on Name, Modified or Size in the details view → the page's order of the open folder.
- Given a folder with `file10`, `file2` and a folder `b`, when it is listed, then `b` comes first, then `file2`, then `file10`.
- Given a folder in the details view, when Size is clicked, then files go by size, folders stay above them, and the header says which column and direction; a second click turns the order round.
- Given files of the same size or date, then they stay in order of name.
- Given entries are selected, when the order changes, then the same entries are selected, and the keyboard's one is in view. Given none was selected by hand, then the new order shows from its start.
- Given a folder sorted by date, when it changes from outside, F5 is pressed or a file is renamed, then it is listed in that order again, with the selection kept.
- Given a sorted tab, when another folder is opened in it or its view changes, then the order holds, in the grid and in every column as well.
- Given search hits are shown, then the headers do nothing and say so to a screen reader; back in the folder the order is as before.
- Given the headers, then they can be reached and pressed with the keyboard.
- Given 100,000 files, when a header is clicked, then the new order shows within 300 ms (release build, measured).

**2. The order is kept in the session** — one more list per pane in the session file.
- Given tabs sorted differently, when the app starts again, then each has its order.
- Given a session file from before this slice, or an order this build does not know, then the tab loads, sorted by name.

**3. Dragging files in** — from another program onto a pane.
- First, thrown away after: a drag in and a drag out by hand, in a release build. To answer: does the drag out start, does the window go on drawing, what does Explorer do with its file after a drop answered with "copy", and how are the keys held read.
- Given files dragged from Explorer onto a pane, when they are dropped, then they are in its folder, moved or copied as assumed above, with Windows' own progress and questions.
- Given the drag is over a folder's row, then that row is marked, and the drop goes into it.
- Given the window is split, then the drop goes into the pane under the mouse, not the active one.
- Given a drag over an archive, search hits or a folder that is gone, then the cursor says "not here" and the pane says why. (Changed in the slice: where the cursor says so, Windows delivers no drop to answer.)
- Given a folder dropped into itself or where it already is, then nothing changes.
- Given a target whose parent is not open here, then the core refuses it.
- Given the drag leaves the window or Escape is pressed, then no mark is left and nothing happened.

**4. Dragging files out, and between panes** — the core starts the drag with the entries selected.
- Given selected entries, when they are dragged into Explorer or onto a program, then it receives all of them.
- Given a drag from one pane to the other, or onto a folder's row, then it does what slice 3 does.
- Given an entry that is not selected is dragged, then it alone is selected and dragged.
- Given a press that moves only a few pixels, then it is a click, and a double click still opens.
- Given entries in an archive, then they can be dragged out and are copied, never moved.
- Given Escape or a drop where nothing takes it, then nothing changed, and the list has the keyboard. (The try in slice 3: Escape was not heard, and the files were moved.)
- Given a name being typed or a drag in the preview, then no file drag starts.

**5. A menu on the right click** — Tauri's native menu, weighed in the slice against one drawn by the page.
- Given an entry, when it is right-clicked, then it is selected, and the menu offers Open, Cut, Copy, Rename and Delete with their keys; each does what its key does.
- Given several entries are selected, when one of them is right-clicked, then all stay selected and the menu is for all.
- Given the empty part of a folder, then the menu offers Paste, New folder and Refresh.
- Given an archive or search hits, then what cannot be done there is not on offer.
- Given the menu key or Shift+F10, then the menu opens at the selected entry.
- Given the menu is closed without a choice, then nothing changed and the list has the keyboard.

**6. Windows' own menu** — "More options" in the menu of slice 5.
- Given a file, when "More options" is chosen, then Windows' menu for it opens, with "Open with", "Properties" and what other programs added.
- Given several entries of one folder, then it is for all of them.
- Given an entry there changes the folder, then the list follows.
- Given an extension that takes seconds to load, then the window goes on working meanwhile.
- Given an entry in an archive, or one that is gone, then "More options" is not on offer, or the app says why.
- Given a path that is not full and plain, then the core refuses it.

**7. Installed under `Program Files`** — one NSIS installer with the app and the indexer.
- Given the installer is run, then the app is in the Start menu and starts as a normal user, and instant search works after the usual prompt.
- Given the installed folder, when a normal user's program tries to replace `indexer.exe`, then Windows refuses.
- Given a newer installer is run over it, with the app in the tray, then both programs are replaced and the session is kept.
- Given it is uninstalled, then both programs are gone, and no process is left.
- Given the installed app is running, when `pnpm tauri dev` is started, then it opens a window of its own with a session of its own.
- Given no network, then it installs all the same.
- Running the installer on this machine needs the user's yes at the time.

### Slice 1: sort by column (2026-12-17)

A click on Name, Modified or Size in the details view sorts the folder by it; a second click turns the order round. Ctrl+Shift+1, 2 and 3 do the same in every view: the grid and the columns have no headers, and with two panes Tab goes to the other pane. Modified starts with the newest and Size with the largest, as in Explorer. Each tab has its order, and a new tab takes it over.

- **Names are sorted by Windows' sort keys** (`LCMapStringEx`, digits as numbers, case ignored), not by `StrCmpLogicalW`. Both gave the same order for all 124,750 pairs of 500 awkward names. Rust's sort may panic on a comparison that contradicts itself, which would end the release build; keys cannot do that. 100,000 keys take 47 ms.
- **The page sorts a listing before it keeps it** (`hold`), since the selection goes by row. The core's order is kept beside it, so going back to names asks nothing of the core.
- **Folders have no size**, so by size they stay in order of name. What is alike stays in order of name both ways.
- **The selection follows its entries only if it was made by hand.** A folder just opened has its first row selected; followed, a click on Size showed the end of the list instead of the largest files. Only the real app showed this.
- **Search hits are not sorted**: they are the first 500 of what there is. The headers are disabled meanwhile.

Measured in the real app (debug build, whose page is the production one), 100,000 files, click to the new order on screen: 25 to 110 ms.

Checked in the real app with real clicks and keys: each header twice, the keys in the grid and the columns, a file added from outside and a rename while sorted by date, two panes with orders of their own. Not checked: the order of names beside an Explorer window, only against the function Explorer uses.

### Slice 2: the order is kept in the session (2026-12-17)

A sorted tab is sorted the same way after a restart. Changing a tab's order saves the session, as changing its view does.

- **The file:** each pane gains a list `orders` beside `views`, one per tab: `"orders":[{"by":"size","down":true}]`. It is handled as `views` is (milestone 4, slice 4): the version stays 1, the core keeps the list as it comes, and the page judges it in `sane`. An order it does not know becomes by name, and the tab stays.
- **An older build drops the list** when it next saves. Going back to one and forward again loses the orders, nothing else.

Checked in the running app: a file written without `orders` opened by name and was left as it was until a header was clicked; two tabs sorted by size and by date, oldest first, came back so after the app was ended and started again; an unknown order opened by name, with the other tab in its own.

### Slice 3: dragging files in (2026-12-17)

Files dragged from another program are dropped into the folder under the mouse: a folder's row, cell or column, else the open folder of that pane.

Tried first, in a throwaway app (release build, real mouse input, real Explorer windows):

| Question | Answer |
|---|---|
| Does a drag out, started by the core, work and leave the window alive? | Yes. No frame over 12 ms. Commands waited up to 1.1 s with the drag on the main thread, 27 ms on a thread of its own with its input attached (one run of that). |
| Does Escape end it? | **No**: the files were moved all the same. Slice 4 has to look at the key itself. |
| What does Explorer do with its file after a drop? | Nothing, whether it is answered copy, move, nothing, or not at all. The app does the moving. |
| Is Tauri's drop handler good enough? | No. It shows "copy" always, does not pass on the keys, and leaves the answer to a drop as Windows handed it in: copied, moved and linked. A program that believes "moved" may delete its originals. |

- **A drop target of our own** (`drop.rs`), registered on WebView2's windows each time a page has loaded; Tauri's is switched off. The search box has one too, and refuses everything.
- **The page names only the folder.** The core sends it the position, the page finds the element (`data-drop`) and names its folder (`drag_target`); on a drop it only passes on the drop's number (`drop_here`). The files, the keys held and the folder the cursor showed stay in the core, which uses them once, and not for another drop.
- **A target is a folder that is open here, or directly in one** (`drop::target`), checked during the drag and again on the drop.
- **The other program is never told "moved"**, only "copied" or nothing.
- **Not into itself:** a folder over itself or a folder below it is "not here". A file moved to where it is stays as it is; with Ctrl it is copied beside itself, as in Explorer. Alt and Ctrl+Shift, which make a shortcut there, do nothing here.
- **The files are fetched after the drop was answered**, so that a long copy holds up neither program. Files that exist only while the drag lasts may be gone by then: Windows says so, and nothing is lost. See the `shortcut:` in `drop.rs`.

Left out: the files' ghost picture over our window, the menu of a drag with the right button, shortcuts, opening a folder by resting on it, scrolling at the edge, dropping on a tab.

Checked in the running app with real drags from Explorer: into the folder, onto a row, with Ctrl and Shift, a folder, with Alt, into the other pane on another drive, ended by Escape, over the search box, over an archive and over hits. Not checked: programs other than Explorer, a network share, a screen scaled to other than 100%.

### Slice 4: dragging files out, and between panes (2026-12-17)

The entries selected are dragged with the mouse, from any of the three views, into another program, the other pane or a folder's row. One that is not selected is selected alone and dragged. Between panes it is slice 3's drop that puts the files there.

- **The page starts it, the core runs it.** More than 4 px from where an entry was pressed, the page names the entries to `drag_out`; `drag.rs` runs Windows' own drag on a thread of its own, and answers when it is over. Commands took 5 to 9 ms meanwhile.
- **Escape is asked for by the drag itself** (`GetAsyncKeyState`): the key press goes to WebView2, which is why slice 3's try did not hear it. Meanwhile the page passes no key on to its list.
- **Let go just as the drag begins,** Windows noticed only at the next movement of the mouse, 0.7 s later in the try, and would have dropped there. The core therefore moves the mouse by nothing for the first second; it was then noticed within 130 ms, mostly 20. Already let go before that, or let go and pressed on something else, no drag starts (the list of 3,000 files takes 64 ms to make; the second press was not caught in the running app, only in a test).
- **What is in an archive can only be copied.** It is offered as the shell's own list, as on the clipboard (`archive::data`). Explorer took 80 MB out of a zip after the drag's thread had ended.
- **Nothing is deleted here.** Explorer moves the files itself. A program that answers "moved" and leaves the deleting to us leaves the file in both places.

Left out: dragging from the columns above and beside the tab's own, with the right button, and selecting by drawing a box. Search hits moved away by a drag stay listed until the next search.

Checked in the running app with real drags: one and two files into Explorer, with Ctrl, 3,000 onto a row, 80 MB out of a zip, a search hit; one into the other pane on another drive and back with Shift, onto a row, where it is already, out of a zip; Escape over Explorer, over a pane and with hits shown, which stay; 3 px, a double click, quick flicks. Not checked: programs other than Explorer, a screen scaled to other than 100%, a mouse with its buttons swapped.

### Slice 5: a menu on the right click (2026-12-17)

| Where | On offer |
|---|---|
| One entry, also a search hit | Open, Cut, Copy, Rename, Delete |
| Several | Cut, Copy, Delete, for all of them |
| Beside the entries | Paste, New folder, Refresh |
| In an archive | Open, Copy; beside the entries Refresh |
| Beside search hits, or in the columns of other folders | no menu |

Slice 6 added "More options" to the first two.

- **Windows' native menu, opened by the page** (`@tauri-apps/api/menu`), weighed against one drawn by the page: it reaches beyond the window, has the keyboard and screen readers built in, and slice 6 needs a native one. It took no Rust and no permission that was not there. Trade-off: Windows' looks, light also over the dark window.
- **Each entry calls what its key calls** (`choose` in `Tab`), on the tab as last drawn. If what was selected has changed since the menu was opened, nothing is done and the pane says so: Delete would otherwise fall on the next file.
- **One menu call at a time, in the whole window** (`lastMenu`). Tauri's `popup` holds the lock on the page's menus until the menu closes, and making or releasing one waits for that lock on the window's own thread: the first build released the last menu while the next one opened, and the window hung for good. A menu is released before the next one is made, and not earlier, since a choice is reported after its menu has closed.
- **The list is not drawn again while a menu is open**; commands are answered. A file deleted meanwhile is thus still the one the choice is for, and the core refuses it.
- **The menu key and Shift+F10** open it at the selected entry.
- **Text fields keep the web view's own menu**, to paste into; so do the tabs and the bar.

Left out: Open for several entries (Enter opens one), greying out Paste when the clipboard holds no files, a menu on tabs.

Checked in the running app with a real mouse and keys: on an entry, two entries, beside them, in an archive and below the window's edge; Escape and a click elsewhere, then the arrow keys; Rename, Copy, Open, Paste, New folder, Delete and Refresh chosen by their letters; Shift+F10 and the menu key; a file deleted by another program meanwhile. Not checked there: Cut, search hits, the grid and the columns, a screen scaled to other than 100%.

### Slice 6: Windows' own menu (2026-12-17)

"More options", last in the menu for entries of one folder, opens Windows' own menu for them, with "Open with", "Properties" and what other programs added. Not for what is in an archive, and not for search hits from several folders: Windows has no menu for those.

Measured in a program of its own, with the extensions of this machine: 1.7 s for the first file and 0.2 to 1.1 s after that, 4 to 5 s for 300 files. In the running app 0.9 s at first and 0.2 s later.

- **On a thread of its own** (`shell_menu.rs`), with a hidden window of its own for what Windows asks while the menu is open. Commands took 9 to 15 ms while it loaded and while it was open.
- **The hidden window is not tied to the app's.** Otherwise an extension that hangs while loading would hang the app's input with it. Dialogs of what is chosen do belong to the app's window, as those of a copy or delete do.
- **A click or a key while it loads calls it off**, and so does going to another program: the next key, Delete say, could otherwise fall on the menu of another file. The page numbers its requests, because a request and its being called off may reach the core in either order. A key pressed in the few milliseconds before the menu opens can still come too late.
- **The thread stays until what was chosen is done with it** (`SHCreateThreadRef`): the window of Properties is this app's. What was cut or copied there is handed to Windows before it ends.

Known limits: a crash in another program's extension takes the app down; "Open" on a folder there opens Explorer; there is no Rename there, and none of it for the folder itself; a file deleted there stays in a list of search hits until the next search; the app's title bar looks inactive while the menu is open.

Checked in the running app with a real mouse and keys: the menu on a file, two files and a folder, from the mouse and the menu key; Escape, then the arrow keys; the list under "Open with"; Properties left open and closed; Create shortcut for two files; a cut pasted afterwards; Delete, with the list following; a click and a key while it loads; a file gone meanwhile. After twelve menus the app had ten more threads, and three half a minute later. Not checked: choosing any entry of another program, an extension that hangs or crashes, search hits, a screen scaled to other than 100%.

### The look: Windows 11 (2026-12-18)

Put in before slice 7, at the user's wish: the window until now was the system's colours and its plain buttons. Four directions were shown side by side as one throwaway page (quiet minimal, industrial brutalist, Windows 11, Finder-like); the user chose Windows 11.

Decided:
- **Dark only**, as assumed from the start. Every colour is a variable on `:root` in `src/App.css`, so a light look is a second set of values.
- **The signs on buttons are Segoe Fluent Icons**, the font Windows 11 has: no dependency, and what Windows itself draws (`glyph`). Three it has none for are drawn as lines (`sketch`): columns, two panes, the preview pane.
- **A button with only a sign keeps its name in the page**, not seen (`said`), so it is read out, and the tests that find `Back` and `Up` by their text were not touched.
- **Nothing moves.** Selecting, hovering and switching tabs or views happen hundreds of times a day.
- The accent is the one chosen in Windows where the webview knows `AccentColor`, else `#60cdff`.
- A pane under 640 px shows the views by their signs alone, so the toolbar stays in one or two lines.

Slice 1 is the look alone, with no behaviour changed: the tab in front is one piece with the toolbar, fields have Windows' line under them, a selected row is a rounded bar with a short bar in the accent, the same in the grid, the columns and the search box.

Still to come, in this order: a status bar, a sidebar of places and drives, the address as a row of folders. Not planned yet: real Mica and tabs in the title bar, which need a try in the running app first.

Checked: `pnpm test` (442 passed, no test edited) and `pnpm build`. The look was checked in a browser, on the real page over a pretended core (details, grid, columns, two panes with the preview pane, rename, the search box): the signs are drawn. Not checked in the running app, where the window was hidden when it was to be photographed: icons from the core, Quick Look, the drop marks, and whether `AccentColor` is known there.

### The look, slice 2: a status bar (2026-12-18)

Under each tab's list, a line (`.status`): how many entries the folder holds, or how many results a search found ("500+ results" at the limit), then how many are selected and, when they are files only, their size together. A folder's size is not known, so with one among them none is said. It is fed from what `Tab` already holds; nothing is asked of the core.

Not as first written down: a folder that fails to list leaves the one before it in the tab, so the line stays with that one and is not emptied. It is not a `role="status"`: the line that says a search is running has that, and this one changes with every arrow key.

Checked: `pnpm test` (445 passed; three new, each seen failing first) and `pnpm build`. Not seen in the running app.

### The look, slice 3: a sidebar of places (2026-12-18)

One sidebar for the window, left of the panes (`nav.places`): the home folder, then the desktop, documents and downloads where Windows keeps them now (`SHGetKnownFolderPath`: OneDrive moves them), then the fixed drives. The core names them once at the start (`places`, in `src-tauri/src/places.rs`); the drives are found as the indexer's `fixed_drives` finds them, written again because the two crates share no code.

- A click opens the place in the tab in front of the pane that has the keyboard, and the list takes the keyboard. The click reaches the tab through a context (`Asked`) with a turn number; a tab opened later does not act on a click from before it.
- The place that is open in that pane is marked (`aria-current`).
- A folder that is not there is left out. One moved onto another place is listed once: a drive's root with the drives, the home folder as Home.
- If the core does not answer, there is no sidebar and the rest works. Under 720 px the sidebar is hidden: a narrow window is for the files.

Not built, and named so: pinned folders, a way to hide the sidebar that the session keeps, how full a drive is, removable and network drives.

Known limits: a folder moved to a share that does not answer holds the whole list back for as long as Windows waits (a `shortcut:` comment in `places.rs`); a click on the place already open lists it again and puts it on the way back once more; the list is not asked for again when a drive is added.

Checked: `pnpm test` (452 passed; seven new), `cargo test` in `src-tauri` (200 passed; four new), `pnpm build`, `pnpm tauri build --debug --no-bundle`, and an independent review with nothing blocking; its two findings worth their cost (a place listed twice, the tests for two panes and for a tab behind) are in. Four of the UI tests were written with the code and only seen passing. Not seen in the running app.

### The look, slice 4: the address as a row of folders (2026-12-18)

The address is a button for each folder on the way (`wayTo`: a drive or a share is the first, an archive is one of them) until it has the keyboard; then it is the path as text. The text field stays in the page under the buttons (`.crumbs` lies over it and is hidden while the field has the keyboard), so everything that typed into `Address` works as before.

- A click on a folder opens it and the list takes the keyboard.
- A click beside the folders, F4 or Alt+D gives the path as text, all of it selected, and it is the open folder's path whatever was typed there before and left. Alt+F4 and F4 with any other modifier are not taken.
- Escape in the field drops what was typed, puts the folders back and leaves a search as it is.
- **Changed:** a typed path that opens now gives the list the keyboard, as in Windows' own; one that fails keeps it in the field with the text, to be put right.
- **The folders are named by `aria-label` and drawn by the stylesheet** (`content: attr(data-name)`): the name is then not text in the page a second time beside the entry in the list, which is how hundreds of tests find an entry. A screen reader hears "Users, button".

Known limits: a click on the folder already open lists it again and puts it on the way back once more; going up through a button selects the first entry, not the folder come from; Tab from Up reaches the text field, and the buttons only with Shift+Tab from Search; no test for a click in the pane without the keyboard.

Checked: `pnpm test` (461 passed; nine new, the five of the plan each seen failing first), `pnpm build`, an independent review with nothing blocking (Alt+F4, the stale text and the tests for a share and for Enter came from it). Seen in a browser, on the real page over a pretended core: the sidebar with the open place marked, the folders in the address, the field on a click beside them, the status bar with two files selected. Not seen: the running app, and the rule that hides the sidebar under 720 px.

### The look: light as well (2026-12-18)

Asked for after the four slices. "Dark only" no longer holds: the window is light when Windows is set to light for apps (`prefers-color-scheme`), dark otherwise. There is no switch in the app; the title bar already followed Windows.

- The light values are a second set of the variables on `:root` in `src/App.css`. The six colours that were still written outright are variables now (`--faint`, `--field-edge`, `--well`, `--edge`, `--scroll`).
- **A text preview stays a dark sheet under either look**: shiki colours code with `dark-plus`, made for a dark ground. A light theme for code would be a second theme loaded and a second colouring; not asked for.
- The accent is still Windows' own where the webview knows `AccentColor`; the fallback is `#005fb8` in light.

Checked: `pnpm build`; seen in a browser over a pretended core with the colour scheme set to light and to dark (list, sidebar, address, search field, status bar, the preview pane with code). The tests do not read the stylesheet and were not run again. Not seen: the running app, the grid, the columns, Quick Look, the search box and the error line in light.

## Deferred

| Deferred | What would resolve it |
|---|---|
| Streaming a folder listing in chunks | A real folder taking visibly long to appear; 100k files loads in ~0.3–0.7 s without it. |
| File names that are not valid UTF-16 (unpaired surrogates) | They list with a replacement character and cannot be opened. Fix by passing paths as UTF-16 units when one is actually met. |
| Leaving hidden entries out of search results | A hit is shown whatever it is, dimmed if it is hidden itself; one inside a hidden folder (`AppData`) is not even dimmed. Leaving them out means knowing whether any folder above a hit is hidden, which the index does not hold: a change to the indexer's records. |
| Grouping | Cut from milestone 4. Sorting by column is milestone 7, slices 1 and 2. |
| Telling the user a drive is not followed (no change journal) | Needs a field in the pipe reply and a line in the UI. Worth it once someone is surprised by a stale drive; on this machine that is D:. |
| Exact hard links during loading, double renames, reclaiming removed names | See slice 6's known limits; each has its fix named in a `ponytail:` comment in `indexer/src/index.rs`. |
| Persisted search index | Startup enumeration measured as too slow in the milestone 2 spike. |
| UAC elevating with a different admin account | The pipe then belongs to that account and the app cannot connect; search falls back to the folder walk. Pass the app user's identity to the indexer if the machine is ever set up that way. |
| Indexer installed where only admins can write (`Program Files`) | Needed before the app is trusted with daily use outside this repo: today a replaced `indexer.exe` would be elevated by the next accepted prompt. Milestone 7, slice 7. |
| Restarting a dead indexer | Needs a button, since it means a new prompt. One app instance is done (milestone 3, slice 8). |
| Permanent delete, in-app undo | Cut from milestone 3. Drag and drop and the context menu, cut with them, are milestone 7, slices 3 to 6. |
| Indexer as a Windows service (no UAC prompt per launch) | The per-launch prompt becoming annoying in daily use. |
| A library for reading zip | The shell takes 0.75 s for each folder of a zip of 10,000 files. Worth it once such zips are opened often; see milestone 6, slice 1. |
| Changing archives, search inside them | Cut from milestone 6. |
| Starting with Windows | Cut from milestone 6: the indexer would ask for administrator rights at every sign-in. Comes with the indexer as a service. |
| Custom copy engine | See "Expensive to reverse" 3. |
| Signing, auto-update | The app being given to someone else. An installer for this machine is milestone 7, slice 7. |
