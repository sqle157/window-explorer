import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TableVirtuoso, type TableComponents, type TableVirtuosoHandle } from "react-virtuoso";
import "./App.css";

type Entry = { name: string; path: string; isDir: boolean; size: number; modifiedMs: number };
type Listing = { path: string; parent: string | null; entries: Entry[] };
type Found = { hits: Entry[]; truncated: boolean; folderOnly?: boolean };
type How = { ctrl?: boolean; shift?: boolean };
type RowContext = {
  rows: ReadonlySet<number>;
  select: (index: number, how?: How) => void;
  open: (entry: Entry) => void;
  searching: boolean;
};

const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "short", timeStyle: "short" });
// ponytail: decimal units (1 kB = 1000 B), where Explorer shows binary ones.
const sizeFormat = new Intl.NumberFormat(undefined, {
  notation: "compact",
  style: "unit",
  unit: "byte",
  unitDisplay: "narrow",
});

// Defined once: a new identity per render would make Virtuoso remount every row.
const components: TableComponents<Entry, RowContext> = {
  TableRow: ({ item, context, ...props }) => (
    <tr
      {...props}
      className={context.rows.has(props["data-index"]) ? "selected" : undefined}
      onClick={(e) => context.select(props["data-index"], { ctrl: e.ctrlKey, shift: e.shiftKey })}
      onDoubleClick={() => context.open(item)}
    />
  ),
  EmptyPlaceholder: ({ context }) => (
    <tbody>
      <tr>
        <td colSpan={3} className="empty">
          {context?.searching ? "No results" : "This folder is empty"}
        </td>
      </tr>
    </tbody>
  ),
};

function App() {
  const [listing, setListing] = useState<Listing | null>(null);
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  // The row the keyboard is on.
  const [selected, setCursor] = useState(0);
  // Set once more than that one row is selected (Ctrl, Shift): the selected
  // rows, and the row a Shift selection starts from.
  const [picked, setPicked] = useState<{ anchor: number; rows: ReadonlySet<number> } | null>(null);
  const rows = picked?.rows ?? new Set([selected]);
  /// Selects one row alone. Used wherever other rows replace the ones shown:
  /// row numbers from before would name other entries.
  function setSelected(row: number | ((row: number) => number)) {
    setCursor(row);
    setPicked(null);
  }
  const [back, setBack] = useState<string[]>([]);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<Found | null>(null);
  const [busy, setBusy] = useState(false);
  const latest = useRef(0);
  const latestSearch = useRef(0);
  // A walk may still be running in the core for the last search sent.
  const walking = useRef(false);
  // The entry whose name is being edited in place, and the text so far.
  const [renaming, setRenaming] = useState<{ path: string; text: string } | null>(null);
  // A delete, rename or new folder is running: one at a time.
  const working = useRef(false);
  // The state as last drawn, for code that resumes after waiting.
  const view = useRef({ listing, selected, picked });
  view.current = { listing, selected, picked };
  // Readings of the open folder asked for, and the latest one shown.
  const asked = useRef(0);
  const shownReading = useRef(0);
  const table = useRef<TableVirtuosoHandle>(null);
  const scroller = useRef<HTMLElement | null>(null);

  async function go(path: string | null, remember = true) {
    const request = ++latest.current;
    try {
      const next = await invoke<Listing>("list_dir", { path });
      // A slower, older request must not overwrite a newer folder.
      if (request !== latest.current) return;
      if (remember && listing) setBack((b) => [...b, listing.path]);
      setListing(next);
      // At once, not at the next draw: a fresh listing of the folder being
      // left may arrive in between, and must find it is no longer the open one.
      view.current = { listing: next, selected: 0, picked: null };
      setAddress(next.path);
      setSelected(0);
      setError(null);
      setQuery("");
      setResults(null);
      setRenaming(null);
    } catch (e) {
      if (request === latest.current) setError(String(e));
    }
  }

  function clearSearch() {
    setQuery("");
    setResults(null);
  }

  useEffect(() => {
    go(null); // once, on start
  }, []);

  const folder = listing?.path;
  useEffect(() => {
    const request = ++latestSearch.current;
    if (!folder) return;
    if (!query.trim()) {
      setResults(null);
      setBusy(false);
      setSelected(0);
      setError(null);
      // An empty search answers at once and makes the core drop the walk
      // still running for the one before it.
      if (walking.current) invoke("search", { path: folder, query: "" }).catch(() => {});
      walking.current = false;
      return;
    }
    setBusy(true);
    // Wait for a pause in typing: each search walks the whole folder tree.
    const timer = setTimeout(async () => {
      walking.current = true;
      try {
        const found = await invoke<Found>("search", { path: folder, query });
        if (request !== latestSearch.current) return;
        setResults(found);
        // The rows are replaced: a name being edited in one of them is dropped.
        setRenaming(null);
        setSelected(0);
        setError(null);
        setBusy(false);
      } catch (e) {
        if (request !== latestSearch.current) return;
        setError(String(e));
        setResults(null);
        setRenaming(null);
        setSelected(0);
        setBusy(false);
      }
    }, 150);
    return () => clearTimeout(timer);
  }, [query, folder]);

  // What is showing now, for code that resumes after a file operation.
  const showing = useRef(results);
  showing.current = results;
  const entries = results?.hits ?? listing?.entries ?? [];
  // A list that got shorter under the keyboard's row (a delete) keeps a row.
  useEffect(() => {
    setCursor((s) => Math.max(0, Math.min(s, entries.length - 1)));
  }, [entries.length]);
  const notes = [
    // Without the indexer the core walks the current folder instead of asking it.
    results?.folderOnly && "Showing matches under this folder only",
    // 500 is the limit the core's `search` command asks for.
    results?.truncated && "Showing the first 500 results",
  ].filter(Boolean);

  function open(entry: Entry) {
    if (entry.isDir) go(entry.path);
    else invoke("open_path", { path: entry.path }).catch((e) => setError(String(e)));
  }

  /// Sends the selected entries to the Recycle Bin in one shell operation; the
  /// shell asks and reports as it would in Explorer.
  async function remove() {
    const first = Math.min(...rows);
    const paths = entries.filter((_, row) => rows.has(row)).map((entry) => entry.path);
    if (paths.length === 0) return;
    const shown = showing.current;
    // One at a time: a second Delete would ask for a file already on its way out.
    if (working.current) return;
    working.current = true;
    // The shell may keep a dialog open for as long as it likes; the user can
    // go elsewhere meanwhile.
    const before = latest.current;
    try {
      // False: cancelled in a shell dialog, though part may already be gone.
      const done = await invoke<boolean>("delete", { paths });
      if (done) {
        // ponytail: results are trimmed rather than searched again, so what was
        // inside a deleted folder stays listed until the next search.
        setResults((r) => r && { ...r, hits: r.hits.filter((hit) => !paths.includes(hit.path)) });
        // The keyboard lands where the first of them was, if the same list is up.
        if (before === latest.current && showing.current === shown) setSelected(first);
      }
      setError(null);
    } catch (e) {
      setError(String(e));
    }
    // Not released before the fresh list is in: until then the deleted row is still shown.
    await refresh(before);
    working.current = false;
  }

  /// Lists the open folder again, for something that began when `latest` was
  /// `before`, and selects the row for `path` if one is given. Otherwise the
  /// selection follows its entries to their new rows. Never throws; true if
  /// the folder listed.
  async function refresh(before: number, path?: string): Promise<boolean> {
    const open = view.current.listing;
    // Another folder was asked for since: it is listed already, or about to be.
    if (before !== latest.current || !open) return false;
    const reading = ++asked.current;
    try {
      const next = await invoke<Listing>("list_dir", { path: open.path });
      const now = view.current;
      // Only over the folder it is a fresh copy of. `latest` is left alone, so
      // a folder still loading from before arrives as asked.
      if (before !== latest.current || now.listing?.path !== next.path) return true;
      // Never over a later reading of it: the row asked for is then looked
      // for in that one.
      const late = reading < shownReading.current;
      const entries = late ? now.listing.entries : next.entries;
      if (!late) {
        shownReading.current = reading;
        setListing(next);
        // At once, as in `go`: another reading may arrive before the next draw.
        view.current = { ...now, listing: next };
      }
      // Results keep their rows; the folder under them is only kept current.
      if (showing.current) return true;
      // One pass, not one per selected row: Ctrl+A in a large folder selects them all.
      const at = new Map(entries.map((entry, row) => [entry.path, row]));
      const wanted = path === undefined ? undefined : at.get(path);
      if (wanted !== undefined) {
        setSelected(wanted);
        view.current = { ...view.current, selected: wanted, picked: null };
        table.current?.scrollIntoView({ index: wanted });
        return true;
      }
      if (late) return true;
      const old = now.listing.entries;
      const rowOf = (row: number) => at.get(old[row]?.path ?? "") ?? -1;
      // An entry that is gone leaves the keyboard on the row it had.
      const cursor = rowOf(now.selected);
      const kept = cursor >= 0 ? cursor : Math.max(0, Math.min(now.selected, entries.length - 1));
      setCursor(kept);
      let chosen = now.picked;
      if (now.picked) {
        const rows = new Set([...now.picked.rows].map(rowOf).filter((row) => row >= 0));
        const anchor = rowOf(now.picked.anchor);
        // All of them gone: back to the keyboard's row alone.
        chosen = rows.size === 0 && now.picked.rows.size > 0 ? null : { anchor: anchor >= 0 ? anchor : kept, rows };
        setPicked(chosen);
      }
      view.current = { listing: next, selected: kept, picked: chosen };
      return true;
    } catch (e) {
      if (before !== latest.current) return false;
      // The open folder no longer lists: removed or renamed. Its parent takes
      // its place, without a way Back to what is not there.
      if (open.parent) go(open.parent, false);
      else setError(String(e));
      return false;
    }
  }

  // The core watches the folder on screen. One it cannot watch (some network
  // shares) is still listed again by F5.
  useEffect(() => {
    if (folder) invoke("watch", { path: folder }).catch(() => {});
  }, [folder]);

  /// Lists the open folder again. `ended`: the core's watch ended because the
  /// folder went away.
  const reload = useRef((_ended?: boolean) => {});
  reload.current = (ended = false) => {
    const open = view.current.listing;
    // Nothing listed yet: the first folder failed, and is tried again.
    if (!open) return void go(null);
    refresh(latest.current).then((listed) => {
      // Still there after all (removed and made again, as a build does to its
      // output folder): it is watched again.
      if (ended && listed && view.current.listing?.path === open.path)
        invoke("watch", { path: open.path }).catch(() => {});
    });
  };
  useEffect(() => {
    const listening = (["folder-changed", "folder-gone"] as const).map((name) =>
      listen<string>(name, (event) => {
        if (event.payload === view.current.listing?.path) reload.current(name === "folder-gone");
      }),
    );
    // On the window: wherever the keyboard is, and so that the webview does
    // not load the whole page again.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "F5") return;
      e.preventDefault();
      reload.current();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      listening.forEach((one) => one.then((stop) => stop()));
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  function stopRenaming() {
    setRenaming(null);
    // The text field is about to go; the list takes the keyboard back.
    scroller.current?.focus();
  }

  /// Gives `entry` the name typed into `field`.
  async function rename(entry: Entry, field: HTMLInputElement) {
    const name = renaming?.text ?? entry.name;
    if (name === entry.name) return stopRenaming();
    if (working.current) return;
    working.current = true;
    const before = latest.current;
    try {
      // Null: cancelled in a shell dialog.
      const renamed = await invoke<string | null>("rename", { path: entry.path, name });
      // shortcut: a renamed hit is patched in place, so what is inside a
      // renamed folder keeps its old path until the next search.
      if (renamed)
        setResults(
          (r) =>
            r && {
              ...r,
              hits: r.hits.map((hit) => (hit.path === entry.path ? { ...hit, name, path: renamed } : hit)),
            },
        );
      setError(null);
      // The shell may have taken its time: the user may be typing elsewhere,
      // or renaming something else, and keeps both.
      setRenaming((r) => (r?.path === entry.path ? null : r));
      // A shell dialog takes the window's focus, which closes the field and
      // leaves the keyboard with nothing: then, too, the list takes it.
      const where = document.activeElement;
      if (where === field || where === document.body || !where) scroller.current?.focus();
      await refresh(before, renamed ?? undefined);
    } catch (e) {
      // The field stays open on what was typed, to be corrected.
      setError(String(e));
    }
    working.current = false;
  }

  /// Makes a folder in the open folder and starts renaming it.
  async function newFolder() {
    if (results || !listing || working.current) return;
    working.current = true;
    const before = latest.current;
    try {
      const made = await invoke<string | null>("new_folder", { parent: listing.path });
      setError(null);
      await refresh(before, made ?? undefined);
      // Only if the list still has the keyboard: the field would take it.
      if (made && before === latest.current && document.activeElement === scroller.current)
        setRenaming({ path: made, text: made.slice(made.lastIndexOf("\\") + 1) });
    } catch (e) {
      setError(String(e));
    }
    working.current = false;
  }

  /// Puts the selected entries on the Windows clipboard: copied, or cut.
  function copy(cut: boolean) {
    const paths = entries.filter((_, row) => rows.has(row)).map((entry) => entry.path);
    if (paths.length === 0) return;
    invoke("copy", { paths, cut }).then(
      () => setError(null),
      (e) => setError(String(e)),
    );
  }

  /// Pastes the files on the Windows clipboard into the open folder; the
  /// shell shows progress and asks about names that are taken.
  async function paste() {
    // In results there is no one folder on screen to paste into.
    if (results || !listing || working.current) return;
    working.current = true;
    const before = latest.current;
    try {
      // False: nothing to paste, or cancelled in a shell dialog, though part
      // may already be there.
      await invoke<boolean>("paste", { dest: listing.path });
      setError(null);
    } catch (e) {
      setError(String(e));
    }
    await refresh(before);
    working.current = false;
  }

  function up() {
    if (listing?.parent) go(listing.parent);
  }

  function goBack() {
    const previous = back[back.length - 1];
    if (previous === undefined) return;
    setBack(back.slice(0, -1));
    go(previous, false);
  }

  /// Moves the keyboard to row `index`: alone, or with Shift everything from
  /// the anchor to it, or with Ctrl in or out of the selection.
  function select(index: number, how: How = {}) {
    const row = Math.max(0, Math.min(entries.length - 1, index));
    const anchor = picked?.anchor ?? selected;
    if (how.shift) {
      const [from, to] = [Math.min(anchor, row), Math.max(anchor, row)];
      setCursor(row);
      setPicked({ anchor, rows: new Set(Array.from({ length: to - from + 1 }, (_, i) => from + i)) });
    } else if (how.ctrl) {
      const next = new Set(rows);
      if (!next.delete(row)) next.add(row);
      // The keyboard stays on a selected row while there is one, and Shift
      // starts from where the keyboard is.
      const cursor = next.has(row) || next.size === 0 ? row : Math.min(...next);
      setCursor(cursor);
      setPicked({ anchor: cursor, rows: next });
    } else setSelected(row);
    table.current?.scrollIntoView({ index: row });
  }

  function onKeyDown(e: React.KeyboardEvent) {
    // Enter and F2 act on one entry, whatever else is selected with it.
    const entry = rows.has(selected) ? entries[selected] : undefined;
    if (e.key === "ArrowDown") select(selected + 1, { shift: e.shiftKey });
    else if (e.key === "ArrowUp") select(selected - 1, { shift: e.shiftKey });
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "a")
      setPicked({ anchor: picked?.anchor ?? selected, rows: new Set(entries.keys()) });
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "c") copy(false);
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "x") copy(true);
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "v") paste();
    else if (e.key === "Enter" && entry) open(entry);
    else if (e.key === "Delete") remove();
    else if (e.key === "F2" && entry) {
      setSelected(selected);
      setRenaming({ path: entry.path, text: entry.name });
    } else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "n") newFolder();
    else if (e.key === "Backspace") up();
    else return;
    e.preventDefault();
  }

  return (
    <main onKeyDown={(e) => e.key === "Escape" && clearSearch()}>
      <div className="bar">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            go(address);
          }}
        >
          <button type="button" onClick={goBack} disabled={back.length === 0}>
            Back
          </button>
          <button type="button" onClick={up} disabled={!listing?.parent}>
            Up
          </button>
          <input
            aria-label="Address"
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            spellCheck={false}
          />
        </form>
        {/* Outside the form: a form with two text fields stops submitting on Enter. */}
        <input
          type="search"
          aria-label="Search"
          placeholder="Search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          spellCheck={false}
        />
      </div>
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {(busy || notes.length > 0) && (
        <p role="status" className="notice">
          {busy ? "Searching…" : notes.join(". ")}
        </p>
      )}
      <TableVirtuoso
        ref={table}
        scrollerRef={(element) => (scroller.current = element as HTMLElement | null)}
        className="files"
        aria-label="Files"
        tabIndex={0}
        onKeyDown={onKeyDown}
        data={entries}
        context={{ rows, select, open, searching: results !== null }}
        components={components}
        fixedHeaderContent={() => (
          <tr>
            <th>Name</th>
            <th>Modified</th>
            <th className="size">Size</th>
          </tr>
        )}
        itemContent={(_, entry) => (
          <>
            <td className={entry.isDir ? "name dir" : "name"}>
              {renaming?.path === entry.path ? (
                <input
                  aria-label="New name"
                  className="rename"
                  autoFocus
                  spellCheck={false}
                  value={renaming.text}
                  onChange={(e) => setRenaming({ path: entry.path, text: e.target.value })}
                  onFocus={(e) => {
                    // As Explorer does: a file's extension is left out of the selection.
                    const dot = entry.isDir ? -1 : entry.name.lastIndexOf(".");
                    e.target.setSelectionRange(0, dot > 0 ? dot : entry.name.length);
                  }}
                  onBlur={() => setRenaming(null)}
                  // Nothing typed, clicked or double-clicked here is meant for the list.
                  onClick={(e) => e.stopPropagation()}
                  onDoubleClick={(e) => e.stopPropagation()}
                  onKeyDown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") rename(entry, e.currentTarget);
                    else if (e.key === "Escape") stopRenaming();
                  }}
                />
              ) : (
                entry.name
              )}
              {results && <span className="where">{entry.path}</span>}
            </td>
            <td>{entry.modifiedMs ? dateFormat.format(entry.modifiedMs) : ""}</td>
            <td className="size">{entry.isDir ? "" : sizeFormat.format(entry.size)}</td>
          </>
        )}
      />
    </main>
  );
}

export default App;
