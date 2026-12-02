import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { TableVirtuoso, type TableComponents, type TableVirtuosoHandle } from "react-virtuoso";
import "./App.css";

type Entry = { name: string; path: string; isDir: boolean; size: number; modifiedMs: number };
type Listing = { path: string; parent: string | null; entries: Entry[] };
type RowContext = { selected: number; select: (index: number) => void; open: (entry: Entry) => void };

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
  EmptyPlaceholder: () => (
    <tbody>
      <tr>
        <td colSpan={3} className="empty">
          This folder is empty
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
  const latest = useRef(0);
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
    } catch (e) {
      if (request === latest.current) setError(String(e));
    }
  }

  useEffect(() => {
    go(null); // once, on start
  }, []);

  const entries = listing?.entries ?? [];

  function open(entry: Entry) {
    if (entry.isDir) go(entry.path);
    else invoke("open_path", { path: entry.path }).catch((e) => setError(String(e)));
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
    else if (e.key === "Backspace") up();
    else return;
    e.preventDefault();
  }

  return (
    <main>
      <form
        className="bar"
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
      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <TableVirtuoso
        ref={table}
        className="files"
        aria-label="Files"
        tabIndex={0}
        onKeyDown={onKeyDown}
        data={entries}
        context={{ selected, select, open }}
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
            <td className={entry.isDir ? "name dir" : "name"}>{entry.name}</td>
            <td>{entry.modifiedMs ? dateFormat.format(entry.modifiedMs) : ""}</td>
            <td className="size">{entry.isDir ? "" : sizeFormat.format(entry.size)}</td>
          </>
        )}
      />
    </main>
  );
}

export default App;
