import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { TableVirtuoso, type TableComponents, type TableVirtuosoHandle } from "react-virtuoso";
import "./App.css";

type Entry = { name: string; path: string; isDir: boolean; size: number; modifiedMs: number };
type Listing = { path: string; parent: string | null; entries: Entry[] };
type Found = { hits: Entry[]; truncated: boolean; folderOnly?: boolean };
type RowContext = {
  selected: number;
  select: (index: number) => void;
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
      className={props["data-index"] === context.selected ? "selected" : undefined}
      onClick={() => context.select(props["data-index"])}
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
  const [selected, setSelected] = useState(0);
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
  // A list that got shorter under the selection (a delete) keeps a row selected.
  useEffect(() => {
    setSelected((s) => Math.max(0, Math.min(s, entries.length - 1)));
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

  /// Sends `entry` to the Recycle Bin; the shell asks and reports as it would in Explorer.
  async function remove(entry: Entry) {
    // One at a time: a second Delete would ask for a file already on its way out.
    if (working.current) return;
    working.current = true;
    // The shell may keep a dialog open for as long as it likes; the user can
    // go elsewhere meanwhile.
    const before = latest.current;
    try {
      // False: cancelled in a shell dialog, though part may already be gone.
      const done = await invoke<boolean>("delete", { paths: [entry.path] });
      // ponytail: results are trimmed rather than searched again, so what was
      // inside a deleted folder stays listed until the next search.
      if (done)
        setResults((r) => r && { ...r, hits: r.hits.filter((hit) => hit.path !== entry.path) });
      setError(null);
    } catch (e) {
      setError(String(e));
    }
    // Not released before the fresh list is in: until then the deleted row is still shown.
    await refresh(before);
    working.current = false;
  }

  /// Lists the open folder again after a file operation started when `latest`
  /// was `before`, and selects the row for `path` if one is given. Never throws.
  async function refresh(before: number, path?: string) {
    // Another folder was asked for since: it is listed already, or about to be.
    if (before !== latest.current || !listing) return;
    try {
      const next = await invoke<Listing>("list_dir", { path: listing.path });
      if (before !== latest.current) return;
      // Only over the folder it is a fresh copy of. `latest` is left alone,
      // so a folder still loading from before the operation arrives as asked.
      setListing((l) => (l?.path === next.path ? next : l));
      // In results the row keeps its place; in a folder sorting may move it.
      const index = showing.current ? -1 : next.entries.findIndex((e) => e.path === path);
      if (index >= 0) {
        setSelected(index);
        table.current?.scrollIntoView({ index });
      }
    } catch (e) {
      if (before === latest.current) setError(String(e));
    }
  }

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

  function up() {
    if (listing?.parent) go(listing.parent);
  }

  function goBack() {
    const previous = back[back.length - 1];
    if (previous === undefined) return;
    setBack(back.slice(0, -1));
    go(previous, false);
  }

  function select(index: number) {
    const clamped = Math.max(0, Math.min(entries.length - 1, index));
    setSelected(clamped);
    table.current?.scrollIntoView({ index: clamped });
  }

  function onKeyDown(e: React.KeyboardEvent) {
    if (e.key === "ArrowDown") select(selected + 1);
    else if (e.key === "ArrowUp") select(selected - 1);
    else if (e.key === "Enter" && entries[selected]) open(entries[selected]);
    else if (e.key === "Delete" && entries[selected]) remove(entries[selected]);
    else if (e.key === "F2" && entries[selected])
      setRenaming({ path: entries[selected].path, text: entries[selected].name });
    else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "n") newFolder();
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
        context={{ selected, select, open, searching: results !== null }}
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
