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
  const removing = useRef(false);
  const table = useRef<TableVirtuosoHandle>(null);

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
        setSelected(0);
        setError(null);
        setBusy(false);
      } catch (e) {
        if (request !== latestSearch.current) return;
        setError(String(e));
        setResults(null);
        setSelected(0);
        setBusy(false);
      }
    }, 150);
    return () => clearTimeout(timer);
  }, [query, folder]);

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
    if (removing.current) return;
    removing.current = true;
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
    try {
      // Another folder was asked for since: it is listed already, or about to be.
      if (before !== latest.current || !listing) return;
      const next = await invoke<Listing>("list_dir", { path: listing.path });
      // Only over the folder it is a fresh copy of. `latest` is left alone,
      // so a folder still loading from before the delete arrives as asked.
      if (before === latest.current) setListing((l) => (l?.path === next.path ? next : l));
    } catch (e) {
      if (before === latest.current) setError(String(e));
    } finally {
      // Not before the fresh list is in: until then the deleted row is still shown.
      removing.current = false;
    }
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
              {entry.name}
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
