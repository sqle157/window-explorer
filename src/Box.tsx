import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { above, enters, icon, type Entry } from "./App";

/// Wait for a pause in typing, a short one: the index answers at once.
const PAUSE = 50;

/// What the core found for a text; no hits where there is no index to ask.
type Found = { query: string; hits: Entry[] | null };

/// The search box over any program: a text field, and under it the files on
/// all drives with that in their name. The core opens and closes its window.
export default function Box() {
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<Found | null>(null);
  const [at, setAt] = useState(0);
  const [error, setError] = useState<string | null>(null);
  // Enter was pressed before the hits were there: what to do with the first.
  const waiting = useRef<{ inApp: boolean } | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const hits = found?.hits ?? [];

  /// Opens an entry: a folder or an archive in the app, a file with its
  /// program. `inApp`: shown in its folder in the app instead.
  async function open(entry: Entry, inApp: boolean) {
    try {
      if (inApp) await invoke("show_in_app", { folder: above(entry.path) ?? entry.path, at: entry.path });
      else if (enters(entry)) await invoke("show_in_app", { folder: entry.path, at: null });
      else {
        await invoke("open_path", { path: entry.path });
        await invoke("hide_box");
      }
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    waiting.current = null;
    setError(null);
    if (!query.trim()) return setFound(null);
    let late = false;
    const timer = setTimeout(async () => {
      const hits = await invoke<Entry[]>("find", { query }).catch(() => null);
      if (late) return;
      setFound({ query, hits });
      setAt(0);
      if (waiting.current && hits?.[0]) open(hits[0], waiting.current.inApp);
      waiting.current = null;
    }, PAUSE);
    return () => {
      late = true;
      clearTimeout(timer);
    };
  }, [query]);

  // Closed: it opens empty the next time, with the keyboard in the field.
  useEffect(() => {
    const onVisibility = () => {
      if (document.hidden) setQuery("");
      else input.current?.focus();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => document.removeEventListener("visibilitychange", onVisibility);
  }, []);

  useEffect(() => {
    // In braces: WebView2 returns a promise, which React would call to clean up.
    document.getElementById(`hit-${at}`)?.scrollIntoView({ block: "nearest" });
  }, [at, found]);

  function onKeyDown(e: React.KeyboardEvent) {
    // Choosing among what an input method offers.
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Escape") invoke("hide_box");
    else if (e.key === "ArrowDown") setAt(Math.min(at + 1, Math.max(0, hits.length - 1)));
    else if (e.key === "ArrowUp") setAt(Math.max(at - 1, 0));
    else if (e.key === "Enter" && !e.repeat) {
      // The hits on screen may still be for the text before.
      if (found?.query !== query) waiting.current = { inApp: e.ctrlKey };
      else if (hits[at]) open(hits[at], e.ctrlKey);
    } else return;
    e.preventDefault();
  }

  const note =
    error === null &&
    (found?.hits === null
      ? "The index is not there: it is still loading, or was not allowed to start."
      : found?.hits.length === 0 && "Nothing found.");
  return (
    <div className="finder">
      <input
        ref={input}
        role="combobox"
        aria-label="Search all drives"
        aria-expanded={hits.length > 0}
        aria-controls="hits"
        aria-activedescendant={hits[at] && `hit-${at}`}
        placeholder="Search all drives"
        autoFocus
        spellCheck={false}
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        onKeyDown={onKeyDown}
      />
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {note && (
        <p role="status" className="notice">
          {note}
        </p>
      )}
      <ul id="hits" role="listbox" aria-label="Files found">
        {hits.map((hit, row) => (
          <li
            key={hit.path}
            id={`hit-${row}`}
            role="option"
            aria-selected={row === at}
            className={`hit${row === at ? " selected" : ""}${hit.hidden ? " faint" : ""}`}
            title={hit.path}
            // The keyboard stays in the field.
            onMouseDown={(e) => e.preventDefault()}
            onClick={(e) => open(hit, e.ctrlKey)}
          >
            {icon(hit, 16)}
            <span className="name">{hit.name}</span>
            <span className="where">{above(hit.path)}</span>
          </li>
        ))}
      </ul>
      <footer>Enter opens · Ctrl+Enter shows it in its folder · Esc closes</footer>
    </div>
  );
}
