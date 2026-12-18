import { createContext, memo, useContext, useEffect, useMemo, useRef, useState } from "react";
import { createPortal, flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { PhysicalPosition } from "@tauri-apps/api/dpi";
import { listen } from "@tauri-apps/api/event";
import { Menu } from "@tauri-apps/api/menu";
import {
  TableVirtuoso,
  Virtuoso,
  VirtuosoGrid,
  type Components,
  type GridComponents,
  type TableComponents,
  type TableVirtuosoHandle,
  type VirtuosoHandle,
} from "react-virtuoso";
import type { Ask, Coloured, Piece } from "./colour";
import "./App.css";

export type Entry = { name: string; path: string; isDir: boolean; size: number; modifiedMs: number; hidden?: boolean; online?: boolean; packed?: boolean };
/// Whether entries Windows marks hidden are listed, and the switch:
/// one choice for the window.
const Hidden = createContext({ shown: false, toggle: () => {} });
/// The folders on the way to `path`, each with its own path: the buttons of
/// the address. A share (`\\\\server\\share`) is one of them, like a drive.
function wayTo(path: string): { name: string; path: string }[] {
  const share = path.startsWith("\\\\");
  const parts = path.split("\\").filter(Boolean);
  const first = share ? 1 : 0;
  return parts.slice(first).map((part, at) => {
    const upTo = (share ? "\\\\" : "") + parts.slice(0, first + at + 1).join("\\");
    return at > 0 ? { name: part, path: upTo } : { name: share ? upTo : part, path: share ? upTo : `${upTo}\\` };
  });
}

/// A place in the sidebar, as the core's `places` names it.
type Place = { name: string; path: string; kind: "home" | "folder" | "drive" };
/// The place last clicked there, for the tab in front of pane `pane` to open;
/// `turn` tells one click from the next on the same place.
const Asked = createContext<{ pane: number; path: string; turn: number } | null>(null);
/// `packed`, of a listing or an entry: in an archive, which is read only.
type Listing = { path: string; parent: string | null; packed?: boolean; entries: Entry[] };
// Opened like folders. The core's `ENDINGS` says the same.
const ARCHIVES = /\.(zip|7z|rar|tar|tgz|tar\.gz)$/i;
/// Whether the entry is gone into rather than opened. An archive in an archive
/// is not: Windows does not look into it.
export const enters = (entry: Entry) => entry.isDir || (!entry.packed && ARCHIVES.test(entry.name));
/// A listing in a tab's order; `named`: its entries as the core sorted them.
type Held = Listing & { named: Entry[] };
type Found = { hits: Entry[]; truncated: boolean; folderOnly?: boolean };
type How = { ctrl?: boolean; shift?: boolean };
/// How a tab shows its entries.
type View = "details" | "grid" | "columns";
/// What a tab's entries are sorted by; `down`: from Z, the newest or the largest.
type Order = { by: "name" | "modified" | "size"; down: boolean };
const BY_NAME: Order = { by: "name", down: false };
// The details view's headers, in the order of their keys, Ctrl+Shift+1 to 3.
const HEADS = [
  { by: "name", text: "Name" },
  { by: "modified", text: "Modified" },
  { by: "size", text: "Size" },
] as const;

/// `named`, which the core has sorted by name, in another order. Folders stay
/// first, and have no size to go by; what is alike stays in order of name.
function inOrder(named: Entry[], { by, down }: Order): Entry[] {
  if (by === "name" && !down) return named;
  const sort = (some: Entry[], by: Order["by"]) =>
    by === "name"
      ? down ? [...some].reverse() : some
      : [...some].sort((a, b) => (by === "size" ? a.size - b.size : a.modifiedMs - b.modifiedMs) * (down ? -1 : 1));
  const folders = named.filter((entry) => entry.isDir);
  return [...(by === "size" ? folders : sort(folders, by)), ...sort(named.filter((entry) => !entry.isDir), by)];
}
// A column's width in the columns view, in pixels.
const COLUMN = 220;
// Files are being dragged out, of whichever tab: there is one mouse.
const dragging = { current: false };
// The menu opened last, in whichever tab, and whether it still is open. Tauri
// holds a lock meanwhile that its other menu calls wait for on the window's own
// thread, for good: so there is never more than one of them at a time.
const lastMenu: { is: Menu | null; busy: boolean } = { is: null, busy: false };
// The number of the last request for Windows' own menu, in whichever tab: higher
// than those from before the page was loaded again.
const lastMore = { turn: Date.now() };
// How far the mouse may move in a click, in pixels: further is a drag.
const SLACK = 4;
// How long a folder is selected before its contents are listed beside it, in
// ms: holding Down then lists only the folder stopped on.
const NEXT_PAUSE = 150;
/// The same path, as Windows has it: whatever the case of its letters.
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
// A grid cell, in pixels. One size for all: the arrow keys count cells from
// it, and so does bringing a cell into view.
// Room for the picture and two lines of the name.
const CELL = { width: 120, height: 148 };
// The side of a cell's picture, as the large icons of Windows.
const PICTURE = 96;
// Types shown in the grid by what is in them. ponytail: by name, not by asking
// Windows which types it can do; a type missing here shows its icon.
const THUMBS = new Set("jpg jpeg png gif bmp webp tif tiff heic avif ico mp4 mkv mov avi wmv webm m4v pdf".split(" "));
// How long a cell is drawn before it asks for its thumbnail, in ms: a cell
// scrolled past is gone by then and has asked for nothing.
const THUMB_PAUSE = 120;
// Thumbnails that could not be had, by address: not asked for again.
// ponytail: until the app closes, as `noIcon`.
const noThumb = new Set<string>();
// What shows each type in a preview. All but text are the types the core's
// `content` scheme serves. Whether a file holds text is the core's to say.
const SHOWN = new Map(
  Object.entries({
    picture: "jpg jpeg png gif bmp webp avif ico",
    video: "mp4 m4v mov mkv webm",
    sound: "mp3 wav flac ogg opus m4a aac",
    pdf: "pdf",
    text:
      "txt text log md markdown rst tex csv tsv diff patch srt vtt " +
      "json jsonc json5 jsonl ndjson xml xsd xsl xslt yaml yml toml ini cfg conf config properties env lock reg inf " +
      "html htm xhtml svg css scss sass less js mjs cjs jsx ts mts cts tsx vue svelte astro map graphql gql " +
      "c h cc cpp cxx hh hpp hxx cs csproj sln vb fs fsx java kt kts gradle groovy scala clj go rs swift m mm dart zig " +
      "py pyi rb php pl pm lua r jl ex exs erl hs ml asm s sql proto tf hcl cmake mk dockerfile " +
      "sh bash zsh fish bat cmd ps1 psm1 psd1 vbs ahk " +
      "gitignore gitattributes gitmodules gitconfig dockerignore editorconfig npmrc nvmrc prettierrc eslintrc babelrc bashrc profile",
  }).flatMap(([how, types]) => types.split(" ").map((type) => [type, how] as const)),
).set("", "text"); // `LICENSE`, `Makefile`
// Types whose files each carry their own icon; the rest share their type's.
const OWN_ICON = new Set(["exe", "lnk", "ico", "cur", "ani", "scr", "url", "msi", "appref-ms"]);
// For each type, the file whose icon stands for it: the first one seen.
const standIns = new Map<string, string>();
// Files whose icon could not be had: not asked for again, nor to stand for a
// type. ponytail: until the app closes, like a picture the core keeps.
const noIcon = new Set<string>();
// Shown when the shell has no icon to give: a blank sheet.
const PLAIN_ICON =
  "data:image/svg+xml," +
  encodeURIComponent(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M3.5 1.5h6l3 3v10h-9z" fill="#fff" stroke="#8a8a8a"/></svg>',
  );

/// A name's type: what follows its last dot, in small letters.
function typeOf(name: string) {
  const dot = name.lastIndexOf(".");
  // `.gitignore` is all extension, as Windows has it.
  return dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
}

/** The path whose icon the entry shows: its own, or its type's stand-in. */
function iconPath(entry: Entry) {
  const type = typeOf(entry.name);
  if (entry.isDir || OWN_ICON.has(type)) return entry.path;
  const standIn = standIns.get(type);
  if (standIn && !noIcon.has(standIn)) return standIn;
  if (!noIcon.has(entry.path)) standIns.set(type, entry.path);
  return entry.path;
}

/** The address of the entry's icon in the core's `icon` scheme, drawn `side` pixels wide; the plain one if it could not be had. */
function iconOf(entry: Entry, side: number) {
  const size = window.devicePixelRatio > 1 ? side * 2 : side;
  // By type: Windows would open the archive for each of them.
  if (entry.packed)
    return `http://icon.localhost/?${entry.isDir ? "folder=1" : `type=${encodeURIComponent(typeOf(entry.name))}`}&size=${size}`;
  const path = iconPath(entry);
  if (noIcon.has(path)) return PLAIN_ICON;
  return `http://icon.localhost/?path=${encodeURIComponent(path)}&size=${size}`;
}

/// The address of the entry's thumbnail, or null where it has none to ask
/// for. It names when the file last changed, so a changed file is asked anew.
function thumbOf(entry: Entry) {
  if (entry.isDir || entry.packed || !THUMBS.has(typeOf(entry.name))) return null;
  const size = window.devicePixelRatio > 1 ? PICTURE * 2 : PICTURE;
  const address = `http://icon.localhost/?path=${encodeURIComponent(entry.path)}&size=${size}&thumb=1&v=${entry.modifiedMs}`;
  return noThumb.has(address) ? null : address;
}

/// An icon did not load: the blank sheet from now on.
function iconFailed(e: React.SyntheticEvent<HTMLImageElement>) {
  if (e.currentTarget.src === PLAIN_ICON) return;
  const asked = new URL(e.currentTarget.src).searchParams.get("path");
  if (asked !== null) noIcon.add(asked);
  e.currentTarget.src = PLAIN_ICON;
}

/// True once `wanted` has held for THUMB_PAUSE.
function usePause(wanted: boolean) {
  const [waited, setWaited] = useState(false);
  useEffect(() => {
    if (!wanted) return;
    const pause = setTimeout(() => setWaited(true), THUMB_PAUSE);
    return () => clearTimeout(pause);
  }, [wanted]);
  return waited;
}

/// A grid cell's picture: the entry's icon, then its thumbnail where it has
/// one. Give it the entry's path as `key`, so another entry starts afresh.
function Picture({ entry }: { entry: Entry }) {
  const thumb = thumbOf(entry);
  const waited = usePause(thumb !== null);
  const [, redraw] = useState(0);
  return (
    <img
      className="icon"
      alt=""
      width={PICTURE}
      height={PICTURE}
      draggable={false}
      src={thumb && waited ? thumb : iconOf(entry, PICTURE)}
      onError={(e) => {
        // As it was written, not as the page spells it out.
        const asked = e.currentTarget.getAttribute("src") ?? "";
        if (!asked.includes("&thumb=1")) return iconFailed(e);
        noThumb.add(asked);
        redraw((n) => n + 1);
      }}
    />
  );
}

/// A sign on a button, from the icon font Windows 11 has. Not read out: the
/// button says what it is.
const glyph = (code: string) => (
  <span className="glyph" aria-hidden="true">
    {code}
  </span>
);
const GLYPH = {
  back: "\uE72B",
  up: "\uE74A",
  add: "\uE710",
  close: "\uE8BB",
  search: "\uE721",
  details: "\uEA37",
  grid: "\uF0E2",
  hidden: "\uE890",
  home: "\uE80F",
  folder: "\uE8B7",
  drive: "\uEDA2",
};

/// What a button with only a sign on it is called: in the page, not seen.
const said = (name: string) => <span className="said">{name}</span>;

/// One the font has none for, drawn on a 16 pixel square.
const sketch = (path: string) => (
  <svg className="glyph" aria-hidden="true" viewBox="0 0 16 16">
    <path d={path} />
  </svg>
);
const SKETCH = {
  columns: "M2.5 2.5h11v11h-11zM6.2 2.5v11M9.8 2.5v11",
  split: "M1.5 2.5h13v11h-13zM8 2.5v11",
  preview: "M1.5 2.5h13v11h-13zM10 2.5v11",
};

/// The entry's icon, `side` pixels wide.
export const icon = (entry: Entry, side: number) => (
  <img
    className="icon"
    alt=""
    width={side}
    height={side}
    draggable={false}
    src={iconOf(entry, side)}
    onError={iconFailed}
  />
);

// Lines in one block of a text: the browser then skips the blocks off screen.
// In one piece, half a megabyte takes seconds to draw each step of a scroll.
const BLOCK = 100;
function blocksOf(text: string) {
  const lines = text.split("\n");
  // What follows the last line's end is no line.
  const count = lines.length - (text.endsWith("\n") || !text ? 1 : 0);
  const blocks = [];
  for (let at = 0; at < count; at += BLOCK)
    blocks.push(lines.slice(at, at + BLOCK).join("\n") + (at + BLOCK < lines.length ? "\n" : ""));
  return blocks;
}

// Letters of a text that are coloured, from its start. Closing the preview
// holds the window for longer the more there is in colour.
const IN_COLOUR = 256 * 1024;
/// Colours code; started with the first text and kept, the languages it has
/// loaded with it.
let painter: Worker | undefined;
let lastAsk = 0;
/// Asks for a text's colours, which come some blocks at a time, if at all.
/// Call what it returns to stop.
function paint(name: string, blocks: string[], onDone: (done: Coloured) => void) {
  const worker = (painter ??= new Worker(new URL("./colour.worker.ts", import.meta.url), { type: "module" }));
  const id = ++lastAsk;
  const hear = ({ data }: MessageEvent<Coloured>) => data.id === id && onDone(data);
  worker.addEventListener("message", hear);
  worker.postMessage({ id, name, blocks } satisfies Ask);
  return () => {
    worker.removeEventListener("message", hear);
    worker.postMessage({ id: ++lastAsk, name: "", blocks: [] } satisfies Ask);
  };
}

/// Lines of a text, in colour where `pieces` are given.
const Lines = memo(({ text, pieces }: { text: string; pieces?: Piece[] }) => (
  <div>
    {pieces ? pieces.map(([some, color], at) => (color ? <span key={at} style={{ color }}>{some}</span> : some)) : text}
  </div>
));

/// The first part of a text file. It takes the keyboard, for Page Down and
/// the like to scroll it; `beside` the files it waits to be given it.
function Text({ entry, beside, onNone, onError }: { entry: Entry; beside: boolean; onNone: () => void; onError: () => void }) {
  const [got, setGot] = useState<{ text: string; cut: boolean } | null>(null);
  const blocks = useMemo(() => blocksOf(got?.text ?? ""), [got?.text]);
  // What each block was when it was coloured, and its pieces. Those of a text
  // since changed serve where it is still the same.
  const [coloured, setColoured] = useState<{ text: string; pieces: Piece[] }[]>([]);
  useEffect(() => {
    let letters = 0;
    const first = blocks.filter((block) => (letters += block.length) <= IN_COLOUR);
    if (!first.length) return;
    return paint(entry.name, first, ({ from, blocks: done }) =>
      setColoured((before) => {
        const now = [...before];
        done.forEach((pieces, at) => (now[from + at] = { text: blocks[from + at], pieces }));
        return now;
      }),
    );
  }, [blocks]);
  const shown = useRef<HTMLPreElement>(null);
  // Again when the file is written to. What is shown stays until then.
  useEffect(() => {
    let late = false;
    invoke<{ text: string; cut: boolean } | null>("read_text", { path: entry.path }).then(
      (text) => late || (text ? setGot(text) : onNone()),
      () => late || onError(),
    );
    return () => void (late = true);
  }, [entry.modifiedMs]);
  useEffect(() => {
    const around = shown.current?.closest<HTMLElement>("dialog, .beside");
    if (!beside) shown.current?.focus();
    // Gone with the keyboard, as when the file was emptied: handed back.
    return () => {
      if (document.activeElement === document.body) around?.focus();
    };
  }, [!got?.text]);
  if (!got) return null;
  if (!got.text) return <p>This file is empty.</p>;
  return (
    <>
      <pre ref={shown} tabIndex={beside ? 0 : -1}>
        {blocks.map((text, at) => (
          <Lines key={at} text={text} pieces={coloured[at]?.text === text ? coloured[at].pieces : undefined} />
        ))}
      </pre>
      {got.cut && <p>Only the first part is shown. Open the file to see the rest.</p>}
    </>
  );
}

/// What is in the entry: a picture, video, sound, PDF or text; anything else its icon and what the
/// list says of it. Give it `lookKey` as `key`, so another entry, or the same
/// one changed on disk, starts afresh. `beside` the files it plays nothing by
/// itself and leaves the keyboard alone, and whoever shows it there waits.
function Preview({ entry, beside = false }: { entry: Entry; beside?: boolean }) {
  const [failed, setFailed] = useState(false);
  // It has a text's name and something else in it.
  const [notText, setNotText] = useState(false);
  // A text is not started afresh when it changes: it may be well by now.
  useEffect(() => {
    setFailed(false);
    setNotText(false);
  }, [entry.modifiedMs]);
  const how = entry.isDir ? undefined : SHOWN.get(typeOf(entry.name));
  // A file passed on the way, an arrow key held, is not asked for: large
  // pictures would hold up the window.
  const waited = usePause(how !== undefined && !beside) || beside;
  // A file in an archive is shown from a copy, once the core has made one.
  const [copy, setCopy] = useState<string | null>(null);
  const [refused, setRefused] = useState<string | null>(null);
  useEffect(() => {
    if (!entry.packed || !how || !waited) return;
    let late = false;
    setCopy(null);
    setRefused(null);
    invoke<string>("unpack", { path: entry.path }).then(
      (path) => late || setCopy(path),
      (why) => late || setRefused(String(why)),
    );
    return () => void (late = true);
    // Again when the archive was replaced.
  }, [waited, entry.modifiedMs]);
  if (entry.packed && how && !copy && !refused)
    return (
      <>
        <p className="name">{entry.name}</p>
        <p className="slow">Reading the archive…</p>
      </>
    );
  if (how && !failed && !notText && !entry.online && !refused) {
    const file = copy ? { ...entry, path: copy } : entry;
    const src = `http://content.localhost/?path=${encodeURIComponent(file.path)}&v=${entry.modifiedMs}`;
    const onError = () => setFailed(true);
    return (
      <>
        {how === "sound" && icon(entry, PICTURE)}
        {waited && how === "picture" && <img className="whole" alt="" draggable={false} src={src} onError={onError} />}
        {waited && how === "video" && <video className="whole" controls controlsList="nodownload" autoPlay={!beside} src={src} onError={onError} />}
        {waited && how === "sound" && <audio controls controlsList="nodownload" autoPlay={!beside} src={src} onError={onError} />}
        {/* One that cannot be had shows the core's message in the frame. */}
        {waited && how === "pdf" && <iframe title={entry.name} src={src} />}
        {waited && how === "text" && <Text entry={file} beside={beside} onNone={() => setNotText(true)} onError={onError} />}
        <p className="name">{entry.name}</p>
      </>
    );
  }
  const about = [
    entry.modifiedMs ? dateFormat.format(entry.modifiedMs) : "",
    entry.isDir ? "" : sizeFormat.format(entry.size),
  ].filter(Boolean);
  return (
    <div className="about">
      {icon(entry, PICTURE)}
      <p className="name">{entry.name}</p>
      {about.length > 0 && <p>{about.join(" · ")}</p>}
      {refused ? (
        <p>{refused}</p>
      ) : entry.online && !entry.isDir ? (
        <p>This file is kept online only. Open it to download it.</p>
      ) : (
        failed && <p>This file cannot be shown.</p>
      )}
    </div>
  );
}
// Not so a text: a log being written would blink, and jump to its start.
const lookKey = (entry: Entry) =>
  SHOWN.get(typeOf(entry.name)) === "text" ? entry.path : `${entry.path}|${entry.modifiedMs}`;

/// The entry's preview over the window. What is behind it takes no click or
/// key meanwhile; the arrow keys go to the list through `onArrow`.
function QuickLook({ entry, onArrow, onClose, onGone }: {
  entry: Entry;
  onArrow: (e: React.KeyboardEvent) => void;
  onClose: () => void;
  /// It is off the screen, however it was closed.
  onGone: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    dialog.current?.showModal();
    // A PDF's viewer takes the keyboard when it opens or is clicked, and no
    // key would reach the page again: taken back. Its wheel still scrolls.
    const onBlur = () =>
      setTimeout(() => document.activeElement instanceof HTMLIFrameElement && dialog.current?.focus());
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("blur", onBlur);
      onGone();
    };
  }, []);
  // A player clicked has the keyboard, and takes it along when it goes.
  useEffect(() => dialog.current?.focus(), [lookKey(entry)]);
  return (
    <dialog
      ref={dialog}
      className="look"
      aria-label={entry.name}
      onClose={onClose}
      // Beside what is shown, and not the end of selecting text in it.
      onClick={(e) => e.target === e.currentTarget && !getSelection()?.toString() && onClose()}
      onKeyDown={(e) => {
        if (e.key.startsWith("Arrow")) return onArrow(e);
        // There is nothing in it to go to: the keyboard would be lost.
        if (e.key === "Tab") return e.preventDefault();
        if (e.key !== " " && e.key !== "Escape") return;
        e.preventDefault();
        // Escape would also clear the search behind.
        e.stopPropagation();
        // Not the press that opened it, still held down.
        if (e.repeat) return;
        // Out of a player's full screen first.
        if (e.key === "Escape" && document.fullscreenElement) void document.exitFullscreen();
        else onClose();
      }}
    >
      <Preview key={lookKey(entry)} entry={entry} />
    </dialog>
  );
}
/// Whether a preview is over the window: the window's own keys then wait.
const covered = () => document.querySelector("dialog[open]") !== null;

/// Where the mouse is during a drag from another program, as the core tells
/// it: in the screen's pixels, which a page that is zoomed does not count in.
/// A drop has a number, by which the core knows its files and their folder.
type At = { x: number; y: number; number: number };
/// What files would be dropped into there: an element whose `data-drop` names
/// the folder, or is empty where there is none to name (search hits).
const under = ({ x, y }: At) =>
  covered()
    ? null
    : (document.elementFromPoint(x / devicePixelRatio, y / devicePixelRatio)?.closest<HTMLElement>("[data-drop]") ?? null);

/// Marks what is under a drag and tells the core which folder that is, which
/// answers the program dragged from. The marks are put on the elements
/// directly: they last as long as the mouse is there, and no list is drawn
/// again for them.
function followDrags() {
  let marked: HTMLElement | null = null;
  // The folder the core was told last; undefined once it has forgotten it.
  let aimed: string | null | undefined;
  let telling: Promise<unknown> = Promise.resolve();
  const why = (text?: string) => {
    document.querySelectorAll("[data-why]").forEach((one) => one.removeAttribute("data-why"));
    if (text) marked?.closest("section")?.setAttribute("data-why", text);
  };
  const mark = (element: HTMLElement | null) => {
    if (element === marked) return;
    marked?.removeAttribute("data-dropping");
    element?.setAttribute("data-dropping", "");
    marked = element;
  };
  const over = (at: At) => {
    const element = under(at);
    mark(element);
    const named = element?.dataset.drop;
    const dest = named || null;
    if (named === "") why("Search results are not a folder: clear the search to drop files here.");
    else if (dest === null || dest !== aimed) why();
    if (dest === aimed) return;
    aimed = dest;
    // One after the other: the last one told is the one that counts.
    telling = telling.then(() => invoke("drag_target", { dest })).catch((e) => dest === aimed && why(String(e)));
  };
  const end = () => {
    mark(null);
    why();
    aimed = undefined;
  };
  const listening = [
    listen<At>("drag-over", (event) => over(event.payload)),
    listen("drag-leave", end),
    listen("drag-drop", end),
  ];
  return () => listening.forEach((one) => void one.then((stop) => stop()));
}

/// The entry's preview beside the files. It follows the selection once that
/// has settled; the last entry stays until then. The keyboard comes here only
/// by a click or Tab, and goes back to the list through `onBack`.
function Beside({ entry, onBack }: { entry: Entry; onBack: () => void }) {
  const [settled, setSettled] = useState(entry);
  const key = lookKey(entry);
  useEffect(() => {
    const pause = setTimeout(() => setSettled(entry), THUMB_PAUSE);
    return () => clearTimeout(pause);
  }, [key]);
  // The one settled on, as the list has it now.
  const shown = lookKey(settled) === key ? entry : settled;
  // Gone with the keyboard: handed back.
  useEffect(
    () => () => {
      if (document.activeElement === document.body) onBack();
    },
    [lookKey(shown)],
  );
  // A PDF's viewer takes the keyboard when it is clicked, and no key would
  // reach the page again: given back to what had it.
  useEffect(() => {
    let had = document.activeElement;
    const onFocus = (e: FocusEvent) => {
      if (!(e.target instanceof HTMLIFrameElement)) had = e.target as Element;
    };
    const onBlur = () =>
      setTimeout(() => {
        if (!(document.activeElement instanceof HTMLIFrameElement)) return;
        (had as HTMLElement | null)?.focus();
        if (document.activeElement instanceof HTMLIFrameElement) onBack();
      });
    document.addEventListener("focusin", onFocus);
    window.addEventListener("blur", onBlur);
    return () => {
      document.removeEventListener("focusin", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, []);
  return <Preview key={lookKey(shown)} entry={shown} beside />;
}

/// A column beside the tab's own: a folder above it, with the entry on the
/// way marked, or the selected folder's contents. For looking and clicking;
/// the keyboard is never in it.
function Column({
  folder,
  entries: named,
  order,
  marked,
  onPick,
}: {
  folder: string;
  entries: Entry[];
  order: Order;
  /// The path of the entry on the way to the tab's folder, if it is below.
  marked: string | null;
  onPick: (entry: Entry) => void;
}) {
  const entries = useMemo(() => inOrder(named, order), [named, order]);
  const at = marked === null ? -1 : entries.findIndex((entry) => same(entry.path, marked));
  return (
    <Virtuoso
      className="column"
      data-drop={folder}
      // Out of Tab's way: the list around the columns is the one stop.
      tabIndex={-1}
      aria-label={folder}
      data={entries}
      initialTopMostItemIndex={Math.max(0, at)}
      itemContent={(index, entry) => (
        <div
          className={`row${index === at ? " on-way" : ""}${entry.hidden ? " faint" : ""}`}
          data-drop={entry.isDir ? entry.path : undefined}
          onClick={() => onPick(entry)}
        >
          {icon(entry, 16)}
          <span className={entry.isDir ? "name dir" : "name"}>{entry.name}</span>
        </div>
      )}
    />
  );
}

type RowContext = {
  rows: ReadonlySet<number>;
  select: (index: number, how?: How) => void;
  open: (entry: Entry) => void;
  grab: (entry: Entry, e: React.MouseEvent) => void;
  searching: boolean;
  empty: boolean;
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
      className={`${context.rows.has(props["data-index"]) ? "selected" : ""}${item.hidden ? " faint" : ""}`}
      data-drop={item.isDir && !context.searching ? item.path : undefined}
      onClick={(e) => context.select(props["data-index"], { ctrl: e.ctrlKey, shift: e.shiftKey })}
      onDoubleClick={() => context.open(item)}
      onMouseDown={(e) => context.grab(item, e)}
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

const gridComponents: GridComponents<RowContext> = {
  // The grid has no placeholder of its own for nothing to show.
  Header: ({ context }) =>
    context?.empty ? <div className="empty">{context.searching ? "No results" : "This folder is empty"}</div> : null,
};

const columnComponents: Components<Entry, RowContext> = {
  EmptyPlaceholder: ({ context }) => (
    <div className="empty">{context?.searching ? "No results" : "This folder is empty"}</div>
  ),
};

/// The folder above `path`, going by its text alone; null above a drive.
export function above(path: string): string | null {
  const trimmed = path.replace(/\\+$/, "");
  const up = trimmed.slice(0, Math.max(0, trimmed.lastIndexOf("\\")));
  if (/^[A-Za-z]:$/.test(up)) return `${up}\\`;
  // Nothing left, or only the slashes a network path starts with.
  return up.replace(/\\/g, "") ? up : null;
}

/// One tab: a folder with its own history, selection and search. All of a
/// pane's tabs stay in the page; only the one in front is shown, watched by
/// the core, and told of changes.
function Tab({
  id,
  pane,
  start,
  at,
  active,
  other,
  onSwitch,
  onPath,
  mode,
  onMode,
  order,
  onOrder,
  preview,
}: {
  id: number;
  pane: number;
  start: string | null;
  /// The path of the entry selected in it at first, if not the first one.
  at?: string;
  /// In front in its pane.
  active: boolean;
  /// The folder in front in the other pane, if there is one.
  other: string | null;
  /// Moves the keyboard to the other pane, when there is one.
  onSwitch?: () => void;
  onPath: (path: string) => void;
  /// How it shows its entries; the pane keeps that for each tab.
  mode: View;
  onMode: (mode: View) => void;
  /// What its entries are sorted by, kept there too.
  order: Order;
  onOrder: (order: Order) => void;
  /// Where its selected entry is previewed, if that is this tab's to do.
  preview: HTMLElement | null;
}) {
  const live = useRef(active);
  live.current = active;
  const placed = useContext(Asked);
  const met = useRef(placed?.turn);
  const hidden = useContext(Hidden);
  // As it is now, for a listing asked for after something awaited.
  const showHidden = useRef(hidden.shown);
  showHidden.current = hidden.shown;
  const [listing, setListing] = useState<Held | null>(null);
  // As it is now, for a listing that arrives later.
  const orderNow = useRef(order);
  orderNow.current = order;
  /// What the core listed, in this tab's order. Sorted before it is kept: the
  /// selection goes by row.
  const hold = (listed: Listing): Held => ({
    ...listed,
    named: listed.entries,
    entries: inOrder(listed.entries, orderNow.current),
  });
  const [address, setAddress] = useState("");
  const [error, setError] = useState<string | null>(null);
  // The row the keyboard is on.
  const [selected, setCursor] = useState(0);
  // Set once more than that one row is selected (Ctrl, Shift): the selected
  // rows, and the row a Shift selection starts from.
  const [picked, setPicked] = useState<{ anchor: number; rows: ReadonlySet<number> } | null>(null);
  const rows = picked?.rows ?? new Set([selected]);
  // The first row is selected because the folder was opened, not by hand.
  const untouched = useRef(true);
  /// Selects one row alone. Used wherever other rows replace the ones shown:
  /// row numbers from before would name other entries.
  function setSelected(row: number | ((row: number) => number)) {
    setCursor(row);
    setPicked(null);
    untouched.current = false;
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
  // The entry the keyboard is on is shown in a preview over the window.
  const [looking, setLooking] = useState(false);
  // Windows' own menu is loading.
  const [waiting, setWaiting] = useState(false);
  // A delete, rename or new folder is running: one at a time.
  const working = useRef(false);
  // The state as last drawn, for code that resumes after waiting.
  const view = useRef({ listing, selected, picked });
  view.current = { listing, selected, picked };
  // Readings of the open folder asked for, and the latest one shown.
  const panel = useRef<HTMLElement>(null);
  const asked = useRef(0);
  const shownReading = useRef(0);
  const table = useRef<TableVirtuosoHandle>(null);
  // The tab's own column, in the columns view.
  const column = useRef<VirtuosoHandle>(null);
  const scroller = useRef<HTMLElement | null>(null);

  // The view as it is now, for code that resumes after waiting: the list may
  // have been swapped for the other one meanwhile.
  const shownAs = useRef(mode);
  shownAs.current = mode;

  /// How many cells the grid has in a row; one in details.
  function across() {
    const list = scroller.current;
    if (shownAs.current !== "grid" || !list) return 1;
    // The cells' own width where it is laid out: a width with a fraction of
    // a pixel is rounded up in `clientWidth`, to a cell that does not fit.
    const width = list.querySelector(".cells")?.getBoundingClientRect().width || list.clientWidth;
    return Math.max(1, Math.floor(width / CELL.width));
  }

  /// Scrolls just far enough for row `index` to be in view.
  function reveal(index: number) {
    if (shownAs.current === "details") return table.current?.scrollIntoView({ index });
    if (shownAs.current === "columns") return column.current?.scrollIntoView({ index });
    const list = scroller.current;
    if (!list) return;
    const top = Math.floor(index / across()) * CELL.height;
    if (top < list.scrollTop) list.scrollTop = top;
    else if (top + CELL.height > list.scrollTop + list.clientHeight) list.scrollTop = top + CELL.height - list.clientHeight;
  }

  // The row an opened folder is to show, once its entries are drawn: it may be
  // far down.
  const landing = useRef<number | null>(null);
  useEffect(() => {
    const row = landing.current;
    landing.current = null;
    if (row === null) return;
    let frame = 0;
    // Until the row is drawn: the list of a tab just opened has no size to
    // scroll in for its first frames, and measures with a row that looks like
    // the selected one. Not for ever: a short list never scrolls.
    const land = (tries: number) => {
      reveal(row);
      const list = scroller.current;
      const landed = list && list.scrollHeight > list.clientHeight && list.querySelector(".selected");
      if (tries > 0 && !landed) frame = requestAnimationFrame(() => land(tries - 1));
    };
    land(30);
    return () => cancelAnimationFrame(frame);
  }, [listing]);

  // Another view: its list takes the keyboard the old one had. Not at the
  // start, when nothing has changed yet. (It starts at the selected entry by
  // `initialTopMostItemIndex`: a list just made has no size to scroll in yet.)
  // The columns' list is the one with the keyboard there. Set here, after the
  // list it replaced has let go of `scroller`, which it does late.
  const columnsList = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (mode === "columns") scroller.current = columnsList.current;
  });
  const drawn = useRef(mode);
  useEffect(() => {
    if (mode === drawn.current) return;
    drawn.current = mode;
    if (live.current) scroller.current?.focus();
  }, [mode]);

  /// Opens a folder. True once it is the one shown. `quiet`: a failure is
  /// not shown, because the caller goes on to try another folder. `at`: the
  /// path of the entry to select in it, where the first is not wanted.
  async function go(path: string | null, remember = true, quiet = false, at?: string): Promise<boolean> {
    const request = ++latest.current;
    const shown = showHidden.current;
    try {
      const next = hold(await invoke<Listing>("list_dir", { path, hidden: shown }));
      // A slower, older request must not overwrite a newer folder.
      if (request !== latest.current) return false;
      if (remember && listing) setBack((b) => [...b, listing.path]);
      setListing(next);
      // At once, not at the next draw: a fresh listing of the folder being
      // left may arrive in between, and must find it is no longer the open one.
      const row = at === undefined ? 0 : Math.max(0, next.entries.findIndex((entry) => same(entry.path, at)));
      view.current = { listing: next, selected: row, picked: null };
      setAddress(next.path);
      setSelected(row);
      untouched.current = at === undefined;
      landing.current = at === undefined ? null : row;
      setError(null);
      // Not a search being cleared: the row selected above is kept.
      searched.current = "";
      setQuery("");
      setResults(null);
      setRenaming(null);
      // Hidden entries were switched while it was on its way: listed again.
      if (shown !== showHidden.current) reload.current();
      return true;
    } catch (e) {
      if (request === latest.current && !quiet) setError(String(e));
      return false;
    }
  }

  function clearSearch() {
    setQuery("");
    setResults(null);
  }

  useEffect(() => {
    // Once, on start. A folder from the last session may be gone since: the
    // nearest one above it that opens takes its place, or the home folder.
    (async () => {
      for (let path = start; ; path = above(path)) {
        const mine = latest.current + 1;
        // Stops, too, when another folder was asked for meanwhile.
        if ((await go(path, true, path !== null, at)) || latest.current !== mine || path === null) return;
      }
    })();
  }, []);

  const folder = listing?.path;
  // The search as it was the last time round.
  const searched = useRef("");
  useEffect(() => {
    const request = ++latestSearch.current;
    if (!folder) return;
    const before = searched.current;
    searched.current = query;
    if (!query.trim()) {
      setResults(null);
      setBusy(false);
      // Back from results to the folder's own rows. A folder just opened has
      // its row selected already, and not always the first.
      if (before.trim()) {
        setSelected(0);
        untouched.current = true;
      }
      setError(null);
      // An empty search answers at once and makes the core drop the walk
      // still running for the one before it.
      if (walking.current) invoke("search", { tab: id, path: folder, query: "" }).catch(() => {});
      walking.current = false;
      return;
    }
    setBusy(true);
    // Wait for a pause in typing: each search walks the whole folder tree.
    const timer = setTimeout(async () => {
      walking.current = true;
      try {
        const found = await invoke<Found>("search", { tab: id, path: folder, query });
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
  // The columns view: the folders above the tab's, from the drive down, and
  // the folder selected alone in it, whose contents show next. Results have
  // no folders beside them.
  const columnsOn = mode === "columns" && !results;
  const aboves: string[] = [];
  if (columnsOn && folder) for (let path = above(folder); path; path = above(path)) aboves.unshift(path);
  const lone = columnsOn && rows.size === 1 && rows.has(selected) ? entries[selected] : undefined;
  const next = lone?.isDir ? lone.path : null;
  // What those folders list, by path, while they are on screen; null for one
  // that would not list, which is then left out.
  // ponytail: the core watches the tab's folder only, so these are as they
  // were when listed, until F5 or until they come on screen again.
  const [beside, setBeside] = useState<ReadonlyMap<string, Entry[] | null>>(new Map());
  const besideNow = useRef(beside);
  besideNow.current = beside;
  // Counts the times they were all asked for again, and the count at the last.
  const [stale, setStale] = useState(0);
  const listedAt = useRef(0);
  const asking = useRef(new Set<string>());
  const chain = aboves.join("\n");
  useEffect(() => {
    // Off screen they are forgotten, and listed afresh when they are back.
    if (!columnsOn || !folder) return setBeside((all) => (all.size ? new Map() : all));
    const wanted = new Set(next ? [...aboves, next] : aboves);
    setBeside((all) => ([...all.keys()].every((path) => wanted.has(path)) ? all : new Map([...all].filter(([path]) => wanted.has(path)))));
    const list = (path: string) => {
      if (asking.current.has(path)) return;
      asking.current.add(path);
      const shown = showHidden.current;
      invoke<Listing>("list_dir", { path, hidden: shown })
        .then(
          (listing) => listing.entries,
          () => null,
        )
        .then((listed) => {
          asking.current.delete(path);
          // Hidden entries were switched while it was on its way: asked again.
          if (shown !== showHidden.current) return list(path);
          setBeside((all) => new Map(all).set(path, listed));
        });
    };
    const again = listedAt.current !== stale;
    listedAt.current = stale;
    for (const path of aboves) if (again || !besideNow.current.has(path)) list(path);
    if (!next) return;
    const pause = setTimeout(() => list(next), NEXT_PAUSE);
    return () => clearTimeout(pause);
  }, [columnsOn, chain, next, stale]);
  // The tab's column and the one after it are the last two: kept in view.
  useEffect(() => {
    if (mode === "columns" && scroller.current) scroller.current.scrollLeft = scroller.current.scrollWidth;
  }, [mode, folder, beside, next]);

  const notes = [
    // Without the indexer the core walks the current folder instead of asking it.
    results?.folderOnly && "Showing matches under this folder only",
    // 500 is the limit the core's `search` command asks for.
    results?.truncated && "Showing the first 500 results",
  ].filter(Boolean);

  // The line under the list: how many there are, and how much of it is
  // selected. A folder's size is not known, so with one among them none is said.
  const marked = [...rows].map((row) => entries[row]).filter(Boolean);
  const many = (count: number, one: string, more = "") => `${count}${more} ${one}${count === 1 && !more ? "" : "s"}`;
  const status = [
    results ? many(entries.length, "result", results.truncated ? "+" : "") : listing ? many(entries.length, "item") : "",
    marked.length > 0 &&
      `${marked.length} selected${marked.some((entry) => entry.isDir) ? "" : `, ${sizeFormat.format(marked.reduce((sum, entry) => sum + entry.size, 0))}`}`,
  ].filter(Boolean);

  /// `own`: an archive in its own program, not as a folder.
  function open(entry: Entry, own = false) {
    if (entry.isDir || (enters(entry) && !own)) go(entry.path);
    else invoke("open_path", { path: entry.path }).catch((e) => setError(String(e)));
  }

  /// The paths of the selected entries.
  const picks = () => entries.filter((_, row) => rows.has(row)).map((entry) => entry.path);

  /// Sends the selected entries to the Recycle Bin in one shell operation; the
  /// shell asks and reports as it would in Explorer.
  async function remove() {
    const first = Math.min(...rows);
    const paths = picks();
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

  /// Moves the selection of `was` to the rows its entries have in `next`, the
  /// same folder listed again or in another order. The keyboard's new row.
  function follow(was: typeof view.current, next: Held) {
    // One pass, not one per selected row: Ctrl+A in a large folder selects them all.
    const at = new Map(next.entries.map((entry, row) => [entry.path, row]));
    const rowOf = (row: number) => at.get(was.listing?.entries[row]?.path ?? "") ?? -1;
    // An entry that is gone leaves the keyboard on the row it had.
    const cursor = rowOf(was.selected);
    const kept = cursor >= 0 ? cursor : Math.max(0, Math.min(was.selected, next.entries.length - 1));
    setCursor(kept);
    let chosen = was.picked;
    if (was.picked) {
      const rows = new Set([...was.picked.rows].map(rowOf).filter((row) => row >= 0));
      const anchor = rowOf(was.picked.anchor);
      // All of them gone: back to the keyboard's row alone.
      chosen = rows.size === 0 && was.picked.rows.size > 0 ? null : { anchor: anchor >= 0 ? anchor : kept, rows };
      setPicked(chosen);
    }
    view.current = { listing: next, selected: kept, picked: chosen };
    return kept;
  }

  /// Sorts by `by`, or turns that order round if it is the one already.
  function sortBy(by: Order["by"]) {
    // Hits are only the first of all there are: sorted, they would look like all.
    if (results) return;
    const was = orderNow.current;
    orderNow.current = { by, down: was.by === by ? !was.down : by !== "name" };
    onOrder(orderNow.current);
    const now = view.current;
    if (!now.listing) return;
    const next = hold({ ...now.listing, entries: now.listing.named });
    setListing(next);
    // Followed only if it is someone's choice: a click on Size is to show the
    // largest, not where the first name went.
    landing.current = follow(untouched.current ? { listing: next, selected: 0, picked: null } : now, next);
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
      const next = hold(await invoke<Listing>("list_dir", { path: open.path, hidden: showHidden.current }));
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
      const wanted = path === undefined ? -1 : entries.findIndex((entry) => entry.path === path);
      if (wanted >= 0) {
        setSelected(wanted);
        view.current = { ...view.current, selected: wanted, picked: null };
        reveal(wanted);
        return true;
      }
      if (!late) follow(now, next);
      return true;
    } catch (e) {
      if (before !== latest.current) return false;
      // The open folder no longer lists: removed or renamed. The nearest one
      // above it that opens takes its place, without a way Back to what is not
      // there. A preview was of something in it.
      setLooking(false);
      // Said at once: a share that went away answers for none of them, slowly.
      setError(String(e));
      (async () => {
        for (let path = open.parent; path; path = above(path)) {
          const mine = latest.current + 1;
          // Stops, too, when another folder was asked for meanwhile.
          if ((await go(path, false, true)) || latest.current !== mine) return;
        }
      })();
      return false;
    }
  }

  // The core watches the folder on screen: this one, if this tab is in front.
  // One it cannot watch (some network shares) is still listed again by F5.
  useEffect(() => {
    if (!folder) return;
    if (live.current) invoke("watch", { pane, path: folder }).catch(() => {});
    onPath(folder);
  }, [folder]);

  /// Lists the open folder again. `watch`: the core is not watching it, because
  /// its watch ended when the folder went away, or was on another tab's folder.
  const reload = useRef((_watch?: boolean) => {});
  reload.current = (watch = false) => {
    const open = view.current.listing;
    // Nothing listed yet: the first folder failed, and is tried again.
    if (!open) return void go(start);
    refresh(latest.current).then((listed) => {
      // Still there (after going away: removed and made again, as a build
      // does to its output folder), and still the tab in front.
      if (watch && listed && live.current && view.current.listing?.path === open.path)
        invoke("watch", { pane, path: open.path }).catch(() => {});
    });
  };
  // A place clicked in the sidebar opens in the tab in front of its pane.
  useEffect(() => {
    // Not a click from before this tab was there.
    if (placed && placed.turn !== met.current && placed.pane === pane && live.current) go(placed.path);
  }, [placed?.turn]);
  // A tab that is closed stops the folder walk still running for it: no
  // later search from this tab would.
  useEffect(
    () => () => {
      const path = view.current.listing?.path;
      if (walking.current && path) invoke("search", { tab: id, path, query: "" }).catch(() => {});
    },
    [],
  );
  // Coming to the front: what changed meanwhile is listed, and the pane's
  // watch moves here.
  const wasActive = useRef(active);
  useEffect(() => {
    if (active && !wasActive.current) reload.current(true);
    wasActive.current = active;
  }, [active]);
  // Files dropped on this tab. Let go just beside every tab, they were still
  // taken: the first one sees to them.
  const dropped = useRef(drop);
  dropped.current = drop;
  useEffect(() => {
    const listening = listen<At>("drag-drop", (event) => {
      const on = under(event.payload)?.closest("section") ?? document.querySelector("section:not([hidden])");
      if (on === panel.current) void dropped.current(event.payload.number);
    });
    return () => void listening.then((stop) => stop());
  }, []);
  // Hidden entries switched: listed again with or without them, the columns
  // beside the folder too. A tab behind lists again when it comes to the front.
  const wasShown = useRef(hidden.shown);
  useEffect(() => {
    if (hidden.shown === wasShown.current) return;
    wasShown.current = hidden.shown;
    setStale((count) => count + 1);
    // The entry being renamed may be about to leave the list.
    if (renaming) live.current ? stopRenaming() : setRenaming(null);
    // Not a first folder still on its way: `go` lists that again itself, and
    // a reload here would stop it falling back to the folder above.
    if (live.current && view.current.listing) reload.current();
  }, [hidden.shown]);
  useEffect(() => {
    const listening = (["folder-changed", "folder-gone"] as const).map((name) =>
      listen<string>(name, (event) => {
        if (live.current && event.payload === view.current.listing?.path) reload.current(name === "folder-gone");
      }),
    );
    // On the window: wherever the keyboard is, and so that the webview does
    // not load the whole page again.
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "F5" || !live.current) return;
      e.preventDefault();
      listAgain();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      listening.forEach((one) => one.then((stop) => stop()));
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  function listAgain() {
    // The columns beside the folder too: nothing else lists them again.
    setStale((count) => count + 1);
    reload.current();
  }

  function startRenaming(entry: Entry) {
    setSelected(selected);
    setRenaming({ path: entry.path, text: entry.name });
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

  /// Puts the selected entries on the Windows clipboard: copied, or cut.
  function copy(cut: boolean) {
    const paths = picks();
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

  /// Has the files of drop `number` put into the folder they were dropped on,
  /// here or in one beside it. The core knows both.
  async function drop(number: number) {
    if (working.current) return setError("Something else is still being done here. Drop the files again after it.");
    working.current = true;
    const before = latest.current;
    try {
      // False: nothing to do, or cancelled in a shell dialog, though part may
      // already be there.
      await invoke<boolean>("drop_here", { number });
      setError(null);
    } catch (e) {
      setError(String(e));
    }
    // It may have gone into a column beside the folder.
    setStale((count) => count + 1);
    await refresh(before);
    working.current = false;
  }

  /// Copies the selected entries into the folder in front in the other pane,
  /// or moves them; the shell shows progress and asks, as for a paste. The
  /// clipboard is left alone.
  async function send(moving: boolean) {
    const paths = picks();
    if (other === null || paths.length === 0 || working.current) return;
    working.current = true;
    const before = latest.current;
    try {
      // False: nothing to do, or cancelled in a shell dialog, though part may
      // already be there.
      const done = await invoke<boolean>("send", { paths, dest: other, moving });
      // As for a delete: hits that moved away are trimmed, not searched again.
      if (done && moving)
        setResults((r) => r && { ...r, hits: r.hits.filter((hit) => !paths.includes(hit.path)) });
      setError(null);
    } catch (e) {
      setError(String(e));
    }
    // The other pane hears of it from its own watch.
    await refresh(before);
    working.current = false;
  }

  function up() {
    if (listing?.parent) go(listing.parent, true, false, listing.path);
  }

  // The Back step on its way, while it is still the newest thing asked for: a
  // second click then goes one folder further. One that was given up on (a
  // dead share, then another folder opened) no longer counts.
  const stepping = useRef<{ request: number; index: number } | null>(null);
  async function goBack() {
    const ahead = stepping.current;
    const index = ahead && ahead.request === latest.current ? ahead.index - 1 : back.length - 1;
    if (index < 0) return;
    // The number `go` is about to give its request.
    const mine = (stepping.current = { request: latest.current + 1, index });
    const opened = await go(back[index], false);
    if (stepping.current === mine) stepping.current = null;
    // Dropped, with those after it, only once it has opened: one that fails
    // can be tried again.
    if (opened) setBack((b) => b.slice(0, index));
  }

  /// Moves the keyboard to row `index`: alone, or with Shift everything from
  /// the anchor to it, or with Ctrl in or out of the selection.
  function select(index: number, how: How = {}) {
    const row = Math.max(0, Math.min(entries.length - 1, index));
    const anchor = picked?.anchor ?? selected;
    untouched.current = false;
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
    reveal(row);
  }

  /// The mouse is pressed on `entry`: moved on from there, it drags.
  function grab(entry: Entry, pressed: React.MouseEvent) {
    // In a name being typed it selects text.
    if (pressed.target instanceof HTMLInputElement) return;
    const { clientX, clientY } = pressed;
    const letGo = () => {
      window.removeEventListener("mousemove", moved);
      window.removeEventListener("mouseup", letGo);
    };
    const moved = (e: MouseEvent) => {
      // Let go where the page did not hear of it.
      if (!(e.buttons & 1)) return letGo();
      if (Math.hypot(e.clientX - clientX, e.clientY - clientY) <= SLACK) return;
      letGo();
      void dragOut.current(entry.path);
    };
    window.addEventListener("mousemove", moved);
    window.addEventListener("mouseup", letGo);
  }

  /// Drags the entry out of the window, with all that is selected if it is
  /// too. Windows does the rest, until the files are dropped.
  async function drag(path: string) {
    const row = entries.findIndex((entry) => entry.path === path);
    if (row < 0 || dragging.current) return;
    const taken = rows.has(row) ? picks() : [path];
    if (!rows.has(row)) select(row);
    dragging.current = true;
    try {
      await invoke("drag_out", { paths: taken });
      setError(null);
    } catch (e) {
      setError(String(e));
    }
    dragging.current = false;
    scroller.current?.focus();
  }
  // As last drawn: the list may have changed since the mouse was pressed.
  const dragOut = useRef(drag);
  dragOut.current = drag;

  /// The menu for the entries selected, or for the folder: each entry of it
  /// does what its key does. Asked for on an entry, that one is selected,
  /// unless it is already.
  async function menu(e: React.MouseEvent) {
    const clicked = e.target as Element;
    // The web view's own, to paste into a name being typed.
    if (clicked instanceof HTMLInputElement) return;
    e.preventDefault();
    // The columns beside the tab's own are other folders.
    if (!listing || lastMenu.busy || clicked.closest(".column:not(.own)")) return;
    // The menu key, not the mouse: for what is selected, and at it.
    const key = e.button !== 2;
    const at = key ? null : clicked.closest("[data-index]");
    const row = key ? (rows.has(selected) ? selected : rows.values().next().value) : at ? Number(at.getAttribute("data-index")) : undefined;
    const here = e.currentTarget;
    const shown = key && here.querySelector(`${mode === "columns" ? ".own " : ""}[data-index="${row}"]`)?.getBoundingClientRect();
    const list = here.getBoundingClientRect();
    const corner = shown ? { x: shown.left, y: shown.bottom } : { x: list.left, y: list.top };

    // One alone also when it is selected: the keyboard, which Open and Rename
    // go by, may be on another row since its entry went.
    if (row !== undefined && (rows.size === 1 || !rows.has(row))) select(row);
    const taken = row === undefined ? [] : rows.has(row) ? picks() : [entries[row].path];
    const packed = listing.packed && !results;
    const items =
      taken.length > 0
        ? [
            // As Enter: of several, only one would open.
            taken.length === 1 && { text: "&Open", accelerator: "Enter", does: "open" as const },
            !packed && { text: "Cu&t", accelerator: "Ctrl+X", does: "cut" as const },
            { text: "&Copy", accelerator: "Ctrl+C", does: "copy" as const },
            taken.length === 1 && !packed && { text: "Rena&me", accelerator: "F2", does: "rename" as const },
            !packed && { text: "&Delete", accelerator: "Delete", does: "remove" as const },
            // Windows has one for entries of the same folder only.
            !packed && new Set(taken.map(above)).size === 1 && { text: "More option&s", does: "more" as const },
          ]
        : results
          ? []
          : [
              !packed && { text: "&Paste", accelerator: "Ctrl+V", does: "paste" as const },
              !packed && { text: "&New folder", accelerator: "Ctrl+Shift+N", does: "newFolder" as const },
              { text: "&Refresh", accelerator: "F5", does: "refresh" as const },
            ];
    const on = items.filter((item) => !!item);
    if (on.length === 0) return;
    // Where the keyboard is once the menu is closed.
    scroller.current?.focus();
    const about = taken.length > 0 ? taken : [listing.path];
    const place = (key ? [corner.x, corner.y] : [e.clientX, e.clientY]).map((at) => Math.round(at * devicePixelRatio));
    lastMenu.busy = true;
    try {
      // Only now: a choice is reported after its menu has closed.
      const before = lastMenu.is;
      lastMenu.is = null;
      await before?.close();
      lastMenu.is = await Menu.new({
        items: on.map(({ does, ...item }) => ({ ...item, action: () => chosen.current(does, about, place) })),
      });
      await lastMenu.is.popup(key ? new PhysicalPosition(place[0], place[1]) : undefined);
    } catch (e) {
      setError(String(e));
    }
    lastMenu.busy = false;
  }

  /// Opens Windows' own menu for `paths`. It may take seconds to load: a key
  /// or a click meanwhile calls it off, or the next key could fall on it.
  async function more(paths: string[], [x, y]: number[]) {
    const before = latest.current;
    const turn = ++lastMore.turn;
    const listening = new AbortController();
    const { signal } = listening;
    const callOff = () => {
      setWaiting(false);
      invoke("no_more_options", { turn }).catch(() => {});
    };
    window.addEventListener("pointerdown", callOff, { capture: true, signal });
    window.addEventListener("keydown", callOff, { capture: true, signal });
    // The menu has the keyboard now, or another program.
    window.addEventListener("blur", () => setWaiting(false), { signal });
    setWaiting(true);
    let shown = true;
    let failed: string | null = null;
    try {
      shown = await invoke<boolean>("more_options", { paths, x, y, turn });
    } catch (e) {
      failed = String(e);
    }
    listening.abort();
    if (turn === lastMore.turn) setWaiting(false);
    if (!shown) return;
    setError(failed);
    await refresh(before);
  }

  /// Does what was chosen in the menu for `about`: the paths of entries, or
  /// the folder's. The menu was opened at `place`, in the window's pixels.
  function choose(does: "open" | "cut" | "copy" | "rename" | "remove" | "more" | "paste" | "newFolder" | "refresh", about: string[], place: number[]) {
    const ofFolder = does === "paste" || does === "newFolder" || does === "refresh";
    // It would fall on whatever took their place.
    if ((ofFolder ? [listing?.path] : picks()).join("\n") !== about.join("\n"))
      return setError("What was selected has changed meanwhile: nothing was done.");
    if (does === "open") open(current!);
    else if (does === "cut" || does === "copy") copy(does === "cut");
    else if (does === "rename") startRenaming(current!);
    else if (does === "remove") remove();
    else if (does === "more") more(about, place);
    else if (does === "paste") paste();
    else if (does === "newFolder") newFolder();
    else listAgain();
  }
  // As last drawn: the list may have changed since the menu was opened.
  const chosen = useRef(choose);
  chosen.current = choose;

  /// Moves the keyboard `by` rows of the list: one cell along, or a row of
  /// the grid up or down. Where there is nothing that way it stays; under a
  /// last row that is short, it goes to the last cell.
  function move(by: number, shift: boolean) {
    const last = entries.length - 1;
    const rowOf = (index: number) => Math.floor(index / Math.abs(by));
    let to = selected + by;
    if (to < 0 || to > last) to = to > last && rowOf(selected) < rowOf(last) ? last : selected;
    select(to, { shift });
  }

  // The entry the keyboard is on: the one Enter, F2 and Space act on, whatever
  // else is selected with it.
  const current = rows.has(selected) ? entries[selected] : undefined;
  // Nothing left to show: closed, not waiting for the next file to appear.
  if (looking && !current) setLooking(false);

  function onKeyDown(e: React.KeyboardEvent) {
    const entry = current;
    const letter = e.ctrlKey ? e.key.toLowerCase() : "";
    // What is found from an archive is not in it.
    const packed = listing?.packed && !results;
    if (packed && (e.key === "Delete" || e.key === "F2" || letter === "x" || (letter === "v" && !e.shiftKey) || (letter === "n" && e.shiftKey)))
      setError("An archive is read only: nothing in it can be changed.");
    else if (e.key === "ArrowDown") move(across(), e.shiftKey);
    else if (e.key === "ArrowUp") move(-across(), e.shiftKey);
    else if (e.key === "ArrowRight" && mode === "grid") move(1, e.shiftKey);
    else if (e.key === "ArrowLeft" && mode === "grid") move(-1, e.shiftKey);
    // Between columns: into the selected folder, or out to the one above,
    // where the folder just left is the one selected.
    else if (e.key === "ArrowRight" && columnsOn) {
      if (entry && enters(entry) && rows.size === 1) go(entry.path);
    } else if (e.key === "ArrowLeft" && columnsOn) {
      if (listing?.parent) go(listing.parent, true, false, listing.path);
    }
    // By the key's place, as the keys for the views.
    else if (e.ctrlKey && e.shiftKey && !e.altKey && /^Digit[123]$/.test(e.code)) sortBy(HEADS[Number(e.code.slice(-1)) - 1].by);
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "a") {
      setPicked({ anchor: picked?.anchor ?? selected, rows: new Set(entries.keys()) });
      untouched.current = false;
    }
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "c") copy(false);
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "x") copy(true);
    else if (e.ctrlKey && !e.shiftKey && e.key.toLowerCase() === "v") paste();
    else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "c") send(false);
    else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "x") send(true);
    // With two panes Tab goes to the other one's list; Ctrl+Tab is the tabs'.
    else if (e.key === "Tab" && !e.ctrlKey && !e.altKey && onSwitch) onSwitch();
    else if (e.key === "Enter" && entry) open(entry, e.ctrlKey);
    else if (e.key === " " && entry && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      // Not the press that closed the preview, still held down.
      if (!e.repeat) setLooking(true);
    } else if (e.key === "Delete") remove();
    else if (e.key === "F2" && entry) startRenaming(entry);
    else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "n") newFolder();
    else if (e.key === "Backspace") up();
    else return;
    e.preventDefault();
  }

  const context: RowContext = { rows, select, open, grab, searching: results !== null, empty: entries.length === 0 };
  /// The entry's name, or the field it is being renamed in.
  const label = (entry: Entry) =>
    renaming?.path === entry.path ? (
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
    );

  // The address is a row of folders until it has the keyboard; then the path
  // as text, to type over or copy.
  const field = useRef<HTMLInputElement>(null);
  const [typing, setTyping] = useState(false);
  const toAddress = () => {
    // The open folder's path, not what was typed there and left; before it is selected.
    if (listing) flushSync(() => setAddress(listing.path));
    field.current?.focus();
    field.current?.select();
  };

  /// The keyboard back from the preview, unless the other pane was turned to.
  function toList() {
    const list = scroller.current;
    if (list?.closest(".pane.active")) list.focus();
  }

  return (
    <section
      ref={panel}
      role="tabpanel"
      hidden={!active}
      className={waiting ? "waiting" : undefined}
      data-drop={results ? "" : listing?.path}
      // While files are dragged the keys are meant for that.
      onKeyDownCapture={(e) => dragging.current && e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key === "Escape") clearSearch();
        // As in Windows' own.
        else if ((e.key === "F4" && !e.altKey && !e.ctrlKey && !e.shiftKey) || (e.altKey && !e.ctrlKey && e.key.toLowerCase() === "d")) {
          e.preventDefault();
          toAddress();
        }
      }}
    >
      <div className="bar">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            // Gone there: the folders show again, and the keys are for the list.
            go(address).then((opened) => opened && field.current === document.activeElement && toList());
          }}
        >
          <button type="button" title="Back" onClick={goBack} disabled={back.length === 0}>
            {glyph(GLYPH.back)}
            {said("Back")}
          </button>
          <button type="button" title="Up" onClick={up} disabled={!listing?.parent}>
            {glyph(GLYPH.up)}
            {said("Up")}
          </button>
          <div className="address">
            <input
              ref={field}
              aria-label="Address"
              value={address}
              onChange={(e) => setAddress(e.target.value)}
              onFocus={() => setTyping(true)}
              onBlur={() => setTyping(false)}
              onKeyDown={(e) => {
                if (e.key !== "Escape") return;
                // Not the search's to clear.
                e.stopPropagation();
                // What was typed is dropped.
                if (listing) setAddress(listing.path);
                toList();
              }}
              spellCheck={false}
            />
            <div
              role="group"
              aria-label="Path"
              className="crumbs"
              hidden={typing}
              // Beside the folders: the path as text.
              onMouseDown={(e) => {
                if (e.target !== e.currentTarget) return;
                e.preventDefault();
                toAddress();
              }}
            >
              {wayTo(listing?.path ?? "").map((folder, at, all) => (
                // Named by a label and drawn by the stylesheet: the name is not
                // text in the page a second time, beside the entry in the list.
                <button
                  key={folder.path}
                  type="button"
                  aria-label={folder.name}
                  data-name={folder.name}
                  title={folder.path}
                  aria-current={at === all.length - 1 || undefined}
                  onClick={() => {
                    go(folder.path);
                    toList();
                  }}
                />
              ))}
            </div>
          </div>
        </form>
        {/* Outside the form: a form with two text fields stops submitting on Enter. */}
        <label className="search">
          {glyph(GLYPH.search)}
          <input
            type="search"
            aria-label="Search"
            placeholder="Search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            spellCheck={false}
          />
        </label>
        <div role="group" aria-label="View" className="views">
          <button type="button" aria-pressed={mode === "details"} title="Details (Ctrl+1)" onClick={() => onMode("details")}>
            {glyph(GLYPH.details)}
            Details
          </button>
          <button type="button" aria-pressed={mode === "grid"} title="Grid (Ctrl+2)" onClick={() => onMode("grid")}>
            {glyph(GLYPH.grid)}
            Grid
          </button>
          <button type="button" aria-pressed={mode === "columns"} title="Columns (Ctrl+3)" onClick={() => onMode("columns")}>
            {sketch(SKETCH.columns)}
            Columns
          </button>
        </div>
        <button
          type="button"
          aria-pressed={hidden.shown}
          title="Hidden entries (Ctrl+H)"
          onClick={() => {
            hidden.toggle();
            scroller.current?.focus();
          }}
        >
          {glyph(GLYPH.hidden)}
          {said("Hidden")}
        </button>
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
      {mode === "grid" ? (
        <VirtuosoGrid
          scrollerRef={(element) => (scroller.current = element as HTMLElement | null)}
          className="files grid"
          aria-label="Files"
          tabIndex={0}
          onKeyDown={onKeyDown}
          onContextMenu={menu}
          initialTopMostItemIndex={selected}
          style={{ "--cell-width": `${CELL.width}px`, "--cell-height": `${CELL.height}px` } as React.CSSProperties}
          data={entries}
          context={context}
          components={gridComponents}
          listClassName="cells"
          itemClassName="slot"
          itemContent={(index, entry) => (
            <div
              className={`cell${rows.has(index) ? " selected" : ""}${entry.hidden ? " faint" : ""}`}
              // Where a hit is: the cell has no room for it.
              title={results ? entry.path : undefined}
              data-drop={entry.isDir && !results ? entry.path : undefined}
              onClick={(e) => select(index, { ctrl: e.ctrlKey, shift: e.shiftKey })}
              onDoubleClick={() => open(entry)}
              onMouseDown={(e) => grab(entry, e)}
            >
              <Picture key={entry.path} entry={entry} />
              <span className={entry.isDir ? "name dir" : "name"}>{label(entry)}</span>
            </div>
          )}
        />
      ) : mode === "columns" ? (
        <div
          ref={columnsList}
          className="files columns"
          role="group"
          aria-label="Files"
          tabIndex={0}
          onKeyDown={onKeyDown}
          onContextMenu={menu}
          // A click lands on a column's own scroller: the keyboard belongs to
          // the list, which outlives the columns. A rename field keeps it.
          onFocus={(e) => {
            if (e.target !== e.currentTarget && !(e.target instanceof HTMLInputElement)) e.currentTarget.focus();
          }}
          style={{ "--column-width": `${COLUMN}px` } as React.CSSProperties}
        >
          {aboves.map((path, at) => {
            const listed = beside.get(path);
            const marked = aboves[at + 1] ?? folder ?? null;
            return (
              listed && (
                <Column
                  // Made afresh when the way down or the order changes, to start at the marked entry.
                  key={`${path}|${marked}|${order.by}|${order.down}`}
                  folder={path}
                  entries={listed}
                  order={order}
                  marked={marked}
                  onPick={(entry) => go(path, true, false, entry.path)}
                />
              )
            );
          })}
          {/* Made afresh for each folder, so that it starts at the selected entry. */}
          <Virtuoso
            key={results ? "" : folder}
            ref={column}
            className="column own"
            tabIndex={-1}
            aria-label={results ? "Search results" : folder}
            initialTopMostItemIndex={selected}
            data={entries}
            context={context}
            components={columnComponents}
            itemContent={(index, entry) => (
              <div
                className={`row${rows.has(index) ? " selected" : ""}${entry.hidden ? " faint" : ""}`}
                // Where a hit is: the column has no room for it.
                title={results ? entry.path : undefined}
                data-drop={entry.isDir && !results ? entry.path : undefined}
                onClick={(e) => select(index, { ctrl: e.ctrlKey, shift: e.shiftKey })}
                onDoubleClick={() => open(entry)}
                onMouseDown={(e) => grab(entry, e)}
              >
                {icon(entry, 16)}
                <span className={entry.isDir ? "name dir" : "name"}>{label(entry)}</span>
              </div>
            )}
          />
          {next && beside.get(next) && (
            <Column
              key={next}
              folder={next}
              entries={beside.get(next)!}
              order={order}
              marked={null}
              onPick={(entry) => go(next, true, false, entry.path)}
            />
          )}
        </div>
      ) : (
      <TableVirtuoso
        ref={table}
        scrollerRef={(element) => (scroller.current = element as HTMLElement | null)}
        className="files"
        aria-label="Files"
        tabIndex={0}
        onKeyDown={onKeyDown}
        onContextMenu={menu}
        initialTopMostItemIndex={selected}
        data={entries}
        context={context}
        components={components}
        fixedHeaderContent={() => (
          <tr>
            {HEADS.map(({ by, text }, at) => (
              <th
                key={by}
                className={by === "size" ? "size" : undefined}
                aria-sort={results || order.by !== by ? undefined : order.down ? "descending" : "ascending"}
              >
                <button
                  type="button"
                  disabled={results !== null}
                  title={`Sort by ${by === "modified" ? "date" : by} (Ctrl+Shift+${at + 1})`}
                  onClick={() => {
                    sortBy(by);
                    scroller.current?.focus();
                  }}
                  // Meant for the header: the list around it would open the
                  // selected entry, or turn to the other pane.
                  onKeyDown={(e) => ["Enter", " ", "Tab"].includes(e.key) && e.stopPropagation()}
                >
                  {text}
                </button>
              </th>
            ))}
          </tr>
        )}
        itemContent={(_, entry) => (
          <>
            <td className={entry.isDir ? "name dir" : "name"}>
              {icon(entry, 16)}
              {label(entry)}
              {results && <span className="where">{entry.path}</span>}
            </td>
            <td>{entry.modifiedMs ? dateFormat.format(entry.modifiedMs) : ""}</td>
            <td className="size">{entry.isDir ? "" : sizeFormat.format(entry.size)}</td>
          </>
        )}
      />
      )}
      <footer className="status">
        {status.map((part) => (
          <span key={part as string}>{part}</span>
        ))}
      </footer>
      {looking && current && (
        <QuickLook
          entry={current}
          onArrow={onKeyDown}
          onClose={() => setLooking(false)}
          onGone={() => scroller.current?.focus()}
        />
      )}
      {preview &&
        // Not behind Quick Look: a video would play twice.
        !looking &&
        createPortal(
          <div
            className="beside"
            tabIndex={-1}
            // Nothing in it to type to: what was meant is the list.
            onFocus={(e) => e.target === e.currentTarget && toList()}
            onKeyDown={(e) => {
              if (e.key !== "Escape") return;
              // It would also clear the search.
              e.stopPropagation();
              // Out of a player's full screen first.
              if (document.fullscreenElement) void document.exitFullscreen();
              else toList();
            }}
          >
            {current ? <Beside entry={current} onBack={toList} /> : <p>Nothing is selected.</p>}
          </div>,
          preview,
        )}
    </section>
  );
}

type Open = { id: number; start: string | null; at?: string; path: string | null; view: View; order: Order };
/// A pane as the session keeps it: each tab's folder and, in the same order,
/// its view and what it is sorted by; and the tab in front.
type Kept = { tabs: (string | null)[]; views: View[]; orders: Order[]; front: number };
type Session = { split: boolean; active: number; hidden: boolean; preview: boolean; panes: Kept[] };

/// What a tab is called: its folder's name, or the whole path for a drive.
function title(path: string | null) {
  if (!path) return "New tab";
  const name = path.replace(/\\+$/, "").split("\\").pop() ?? "";
  return name && !name.endsWith(":") ? name : path;
}

/// One pane: a row of tabs and the tab in front. The window shows one, or two
/// side by side; the one with the keyboard is the active one.
function Pane({
  pane,
  active,
  start,
  other,
  ids,
  first,
  onFront,
  onTabs,
  onSwitch,
  onEmpty,
  split,
  onSplit,
  preview,
  previewing,
  onPreview,
}: {
  pane: number;
  active: boolean;
  /// The folder its first tab opens on.
  start: string | null;
  /// Or the tabs it starts with, from the last session.
  first?: Kept;
  /// The folder in front in the other pane, if there is one.
  other: string | null;
  /// The window's tab counter: the core tells searches apart by tab number.
  ids: { current: number };
  onFront: (path: string | null) => void;
  /// Its tabs changed, or the one in front: what the session keeps of it.
  onTabs: (kept: Kept) => void;
  /// Moves the keyboard to the other pane, when there is one.
  onSwitch?: () => void;
  /// Its last tab was closed. Without it the pane keeps a fresh tab instead.
  onEmpty?: () => void;
  split: boolean;
  /// Given to the pane that shows the Split button.
  onSplit?: () => void;
  /// Where the selected entry is previewed, if that is this pane's to do.
  preview: HTMLElement | null;
  previewing: boolean;
  /// Given to the pane that shows the Preview button.
  onPreview?: () => void;
}) {
  const [tabs, setTabs] = useState<Open[]>(() =>
    (first?.tabs ?? [start]).map(
      (start, at): Open => ({ id: ids.current++, start, path: null, view: first?.views[at] ?? "details", order: first?.orders[at] ?? BY_NAME }),
    ),
  );
  const [front, setFront] = useState(() => tabs[first?.front ?? 0].id);
  const panels = useRef<HTMLDivElement>(null);

  /// A new tab at the end, in the view and order of the tab in front: on that one's
  /// folder, or on `folder` with the entry `at` selected.
  function add(folder?: string, at?: string) {
    const id = ids.current++;
    // From the list as it will be, not as last drawn: a tab may just have
    // reported its folder.
    setTabs((all) => {
      const from = all.find((tab) => tab.id === front);
      return [...all, { id, start: folder ?? from?.path ?? null, at, path: null, view: from?.view ?? "details", order: from?.order ?? BY_NAME }];
    });
    setFront(id);
  }

  /// Shows a tab's entries another way.
  const show = (id: number, view: View) =>
    setTabs((all) => all.map((tab) => (tab.id === id ? { ...tab, view } : tab)));

  /// Closes a tab. The tab after the one in front takes its place, or the one
  /// before; the last tab closed closes the pane, or leaves a fresh one on the
  /// home folder.
  function close(id: number) {
    const at = tabs.findIndex((tab) => tab.id === id);
    const rest = tabs.filter((tab) => tab.id !== id);
    if (rest.length === 0) {
      if (onEmpty) return onEmpty();
      const fresh = ids.current++;
      setTabs([{ id: fresh, start: null, path: null, view: "details", order: BY_NAME }]);
      setFront(fresh);
      return;
    }
    setTabs((all) => all.filter((tab) => tab.id !== id));
    if (id === front) setFront((rest[at] ?? rest[at - 1]).id);
  }

  /// The next tab, or the one before, going round at the ends.
  function step(by: number) {
    const at = tabs.findIndex((tab) => tab.id === front);
    setFront(tabs[(at + by + tabs.length) % tabs.length].id);
  }

  const keys = useRef({ add, close, step, show, front, active });
  keys.current = { add, close, step, show, front, active };
  useEffect(() => {
    // On the window, before anything else sees the key: they work from the
    // text fields too. Only the pane with the keyboard answers.
    const onKey = (e: KeyboardEvent) => {
      if (!keys.current.active || !e.ctrlKey || e.altKey || covered()) return;
      const key = e.key.toLowerCase();
      if (key === "t" && !e.shiftKey) keys.current.add();
      else if (key === "w" && !e.shiftKey) keys.current.close(keys.current.front);
      else if (key === "tab") keys.current.step(e.shiftKey ? -1 : 1);
      // By the key's place, not what it prints: on some keyboards the digit
      // row gives digits only with Shift.
      else if (/^(Digit|Numpad)1$/.test(e.code) && !e.shiftKey) keys.current.show(keys.current.front, "details");
      else if (/^(Digit|Numpad)2$/.test(e.code) && !e.shiftKey) keys.current.show(keys.current.front, "grid");
      else if (/^(Digit|Numpad)3$/.test(e.code) && !e.shiftKey) keys.current.show(keys.current.front, "columns");
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey, true);
    // The search box asks for an entry to be shown.
    const asked = listen<[string, string | null]>("show-entry", ({ payload: [folder, at] }) => {
      if (!keys.current.active) return;
      // Quick Look would stay over it.
      document.querySelector<HTMLDialogElement>("dialog[open]")?.close();
      keys.current.add(folder, at ?? undefined);
    });
    return () => {
      asked.then((stop) => stop());
      window.removeEventListener("keydown", onKey, true);
      // The pane is closing: the core stops watching for it.
      invoke("unwatch", { pane }).catch(() => {});
    };
  }, []);

  // The list of the tab in front takes the keyboard whenever that tab changes:
  // the click or key that changed it left the keyboard on a tab's button, on a
  // tab now hidden, or nowhere.
  // Not at the start, when nothing has changed yet.
  const seen = useRef(`${front}/${tabs.length}`);
  useEffect(() => {
    const now = `${front}/${tabs.length}`;
    if (now !== seen.current) panels.current?.querySelector<HTMLElement>("section:not([hidden]) .files")?.focus();
    seen.current = now;
  }, [front, tabs.length]);

  // The folder in front here is where the other pane copies and moves to.
  const path = tabs.find((tab) => tab.id === front)?.path ?? null;
  useEffect(() => onFront(path), [path]);
  // A tab still opening is kept as the folder it is opening.
  const kept = JSON.stringify({
    tabs: tabs.map((tab) => tab.path ?? tab.start),
    views: tabs.map((tab) => tab.view),
    orders: tabs.map((tab) => tab.order),
    front: tabs.findIndex((tab) => tab.id === front),
  });
  useEffect(() => onTabs(JSON.parse(kept)), [kept]);

  return (
    <div
      role="group"
      aria-label={pane === 0 ? "Left pane" : "Right pane"}
      className={active ? "pane active" : "pane"}
      data-pane={pane}
    >
      <div className="tabs" role="tablist">
        {tabs.map((tab) => (
          <span key={tab.id} className={tab.id === front ? "tab front" : "tab"}>
            <button role="tab" aria-selected={tab.id === front} onClick={() => setFront(tab.id)}>
              {title(tab.path)}
            </button>
            <button aria-label={`Close ${title(tab.path)}`} onClick={() => close(tab.id)}>
              {glyph(GLYPH.close)}
            </button>
          </span>
        ))}
        <button aria-label="New tab" title="New tab (Ctrl+T)" onClick={() => add()}>
          {glyph(GLYPH.add)}
        </button>
        {onSplit && (
          <button className="split" aria-pressed={split} title="Two panes (Ctrl+Shift+S)" onClick={onSplit}>
            {sketch(SKETCH.split)}
            {said("Split")}
          </button>
        )}
        {onPreview && (
          <button
            aria-pressed={previewing}
            title="Preview pane (Alt+P)"
            // It is the window's, not this pane's: the other stays active.
            onMouseDown={(e) => {
              e.preventDefault();
              e.stopPropagation();
            }}
            onClick={onPreview}
          >
            {sketch(SKETCH.preview)}
            {said("Preview")}
          </button>
        )}
      </div>
      <div className="panels" ref={panels}>
        {tabs.map((tab) => (
          <Tab
            key={tab.id}
            id={tab.id}
            pane={pane}
            start={tab.start}
            at={tab.at}
            active={tab.id === front}
            other={other}
            onSwitch={onSwitch}
            onPath={(path) => setTabs((all) => all.map((one) => (one.id === tab.id ? { ...one, path } : one)))}
            mode={tab.view}
            onMode={(view) => show(tab.id, view)}
            order={tab.order}
            onOrder={(order) => setTabs((all) => all.map((one) => (one.id === tab.id ? { ...one, order } : one)))}
            preview={tab.id === front ? preview : null}
          />
        ))}
      </div>
    </div>
  );
}

/// What `session_load` answered, put right where it makes no sense; null if
/// nothing of it can be used.
function sane(raw: unknown): Session | null {
  const from = raw as Partial<Session> | null;
  if (!Array.isArray(from?.panes)) return null;
  const panes = from.panes
    .slice(0, 2)
    .map((pane): Kept => {
      // Each tab with its view and order, so a tab left out takes them with
      // it. A session from before them has none, and one not known here (a
      // later build's) is no reason to lose the tab: details, and by name.
      const views: unknown[] = Array.isArray(pane?.views) ? pane.views : [];
      const orders: (Partial<Order> | null)[] = Array.isArray(pane?.orders) ? pane.orders : [];
      const kept = (Array.isArray(pane?.tabs) ? pane.tabs : [])
        .map((tab: unknown, at: number) => {
          const view = views[at];
          const by = HEADS.find((head) => head.by === orders[at]?.by)?.by;
          return {
            tab,
            view: view === "grid" || view === "columns" ? (view as View) : ("details" as const),
            order: by ? { by, down: orders[at]?.down === true } : BY_NAME,
          };
        })
        .filter((one): one is { tab: string | null; view: View; order: Order } => one.tab === null || typeof one.tab === "string");
      const tabs = kept.map((one) => one.tab);
      return {
        tabs,
        views: kept.map((one) => one.view),
        orders: kept.map((one) => one.order),
        front: Number.isInteger(pane?.front) && tabs[pane.front] !== undefined ? pane.front : 0,
      };
    })
    .filter((pane) => pane.tabs.length > 0);
  if (panes.length === 0) return null;
  const split = from.split === true && panes.length === 2;
  // In the order it is saved in: the two are compared as text.
  return { split, active: split && from.active === 1 ? 1 : 0, hidden: from.hidden === true, preview: from.preview === true, panes: split ? panes : [panes[0]] };
}

function App() {
  // The last session: not asked for yet (undefined), or none (null).
  const [last, setLast] = useState<Session | null | undefined>(undefined);
  // What each pane keeps for the session, as it last reported.
  const [kept, setKept] = useState<(Kept | null)[]>([null, null]);
  useEffect(followDrags, []);
  // The session as last saved, or as loaded, and the saves on their way.
  const saved = useRef("");
  const saving = useRef<Promise<unknown>>(Promise.resolve());
  const [split, setSplit] = useState(false);
  const [hidden, setHidden] = useState(false);
  const hiding = useMemo(() => ({ shown: hidden, toggle: () => setHidden((now) => !now) }), [hidden]);
  // The preview pane is open; and its place in the page, once it has one.
  const [previewing, setPreviewing] = useState(false);
  const [preview, setPreview] = useState<HTMLElement | null>(null);
  // The pane the keyboard is in, or was in last.
  const [active, setActive] = useState(0);
  // The folder in front in each pane.
  const [fronts, setFronts] = useState<(string | null)[]>([null, null]);
  // The sidebar: none if the core does not say what is in it.
  const [places, setPlaces] = useState<Place[]>([]);
  useEffect(() => {
    invoke<Place[]>("places")
      .then((found) => setPlaces(Array.isArray(found) ? found : []))
      .catch(() => {});
  }, []);
  const [asked, setAsked] = useState<{ pane: number; path: string; turn: number } | null>(null);
  const ids = useRef(0);
  const panes = useRef<HTMLElement>(null);

  const focus = (pane: number) =>
    panes.current?.querySelector<HTMLElement>(`[data-pane="${pane}"] section:not([hidden]) .files`)?.focus();

  useEffect(() => {
    // On the window, like the tab keys.
    const onKey = (e: KeyboardEvent) => {
      const key = e.key.toLowerCase();
      if (covered()) return;
      if (e.altKey && !e.ctrlKey && !e.shiftKey && key === "p") {
        // Not again while it is held.
        if (!e.repeat) setPreviewing((now) => !now);
      } else if (!e.ctrlKey || e.altKey) return;
      else if (e.shiftKey && key === "s") setSplit((now) => !now);
      else if (!e.shiftKey && key === "h") setHidden((now) => !now);
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, []);

  // Closed, the window goes to the tray: nothing plays on from there.
  useEffect(() => {
    const quiet = () => {
      if (document.hidden) document.querySelectorAll<HTMLMediaElement>("video, audio").forEach((player) => player.pause());
    };
    document.addEventListener("visibilitychange", quiet);
    // One that was still being fetched starts by itself. Its event does not bubble.
    document.addEventListener("play", quiet, true);
    return () => {
      document.removeEventListener("visibilitychange", quiet);
      document.removeEventListener("play", quiet, true);
    };
  }, []);

  // A pane that opens takes the keyboard; when it closes the first one does.
  // Not at the start, when nothing has changed yet.
  const was = useRef(split);
  useEffect(() => {
    if (split !== was.current) focus(split ? 1 : 0);
    if (!split) {
      setActive(0);
      // The second pane's tabs went with it; opened again, it starts afresh.
      setKept((all) => [all[0], null]);
      setLast((session) => session && { ...session, panes: [session.panes[0]] });
    }
    was.current = split;
  }, [split]);

  useEffect(() => {
    invoke("session_load")
      .then(sane, () => null)
      .then((session) => {
        saved.current = JSON.stringify(session);
        // As loaded, not as a pane just opened: the keyboard goes below.
        was.current = session?.split ?? false;
        setSplit(was.current);
        setHidden(session?.hidden ?? false);
        setPreviewing(session?.preview ?? false);
        setActive(session?.active ?? 0);
        setLast(session);
      });
  }, []);
  const ready = last !== undefined;
  // Two panes brought back: the keyboard goes to the one that had it.
  useEffect(() => {
    if (ready && was.current) focus(last?.active ?? 0);
  }, [ready]);

  // Saved on every change, one save after the other. Not while a pane has yet
  // to report: that would save the session without it.
  const shown = (split ? [0, 1] : [0]).map((pane) => kept[pane]);
  const now = ready && shown.every(Boolean) ? JSON.stringify({ split, active, hidden, preview: previewing, panes: shown }) : null;
  useEffect(() => {
    if (now === null || now === saved.current) return;
    saved.current = now;
    saving.current = saving.current.then(() => invoke("session_save", { session: JSON.parse(now) })).catch((e) => console.error("The session was not saved:", e));
  }, [now]);

  const activate = (e: React.SyntheticEvent) => {
    const within = (e.target as HTMLElement).closest<HTMLElement>("[data-pane]");
    // Not in the preview, which belongs to neither.
    if (within) setActive(Number(within.dataset.pane));
  };

  return (
    <main
      ref={panes}
      // The active pane is the one with the keyboard, or clicked in last.
      onFocus={activate}
      onMouseDown={activate}
    >
      {places.length > 0 && (
        <nav className="places" aria-label="Places">
          {places.map((place) => (
            <button
              key={place.path}
              type="button"
              title={place.path}
              aria-current={same(fronts[active] ?? "", place.path) || undefined}
              onClick={() => {
                setAsked((last) => ({ pane: active, path: place.path, turn: (last?.turn ?? 0) + 1 }));
                focus(active);
              }}
            >
              {glyph(GLYPH[place.kind] ?? GLYPH.folder)}
              {place.name}
            </button>
          ))}
        </nav>
      )}
      <Asked.Provider value={asked}>
      <Hidden.Provider value={hiding}>
      {(!ready ? [] : split ? [0, 1] : [0]).map((pane) => (
        <Pane
          key={pane}
          pane={pane}
          active={active === pane}
          // The second pane opens on the folder the first one is in.
          start={pane === 0 ? null : fronts[0]}
          first={last?.panes[pane]}
          onTabs={(mine) => setKept((all) => all.map((one, at) => (at === pane ? mine : one)))}
          other={split ? fronts[1 - pane] : null}
          ids={ids}
          onFront={(path) => setFronts((all) => all.map((one, at) => (at === pane ? path : one)))}
          onSwitch={split ? () => focus(1 - pane) : undefined}
          onEmpty={pane === 1 ? () => setSplit(false) : undefined}
          split={split}
          onSplit={pane === 0 ? () => setSplit((now) => !now) : undefined}
          preview={active === pane ? preview : null}
          previewing={previewing}
          onPreview={
            pane === 0
              ? () => {
                  setPreviewing((now) => !now);
                  focus(active);
                }
              : undefined
          }
        />
      ))}
      </Hidden.Provider>
      </Asked.Provider>
      {/* Filled by the tab in front of the active pane. */}
      {previewing && <aside ref={setPreview} className="preview" aria-label="Preview" />}
    </main>
  );
}

export default App;
