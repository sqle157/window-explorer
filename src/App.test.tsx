import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Ask, Coloured, Piece } from "./colour";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { VirtuosoGridMockContext, VirtuosoMockContext } from "react-virtuoso";
import App from "./App";

const dir = (name: string, path: string) => ({ name, path, isDir: true, size: 0, modifiedMs: 0 });
const file = (name: string, path: string) => ({ name, path, isDir: false, size: 12, modifiedMs: 0 });

const HOME = "C:\\Users\\me";
// The fake disk: what `list_dir` answers for each path.
const disk: Record<string, unknown> = {
  [HOME]: {
    path: HOME,
    parent: "C:\\Users",
    entries: [dir("Docs", `${HOME}\\Docs`), file("notes.txt", `${HOME}\\notes.txt`)],
  },
  [`${HOME}\\Docs`]: { path: `${HOME}\\Docs`, parent: HOME, entries: [] },
  "C:\\Users": { path: "C:\\Users", parent: "C:\\", entries: [dir("me", HOME)] },
  "C:\\": { path: "C:\\", parent: null, entries: [dir("Users", "C:\\Users")] },
  // An archive, there once a test puts `a.zip` among the files of the home folder.
  [`${HOME}\\a.zip`]: {
    path: `${HOME}\\a.zip`,
    parent: HOME,
    packed: true,
    entries: [
      { ...dir("in", `${HOME}\\a.zip\\in`), packed: true },
      { ...file("b.jpg", `${HOME}\\a.zip\\b.jpg`), packed: true },
      { ...file("inner.zip", `${HOME}\\a.zip\\inner.zip`), packed: true },
    ],
  },
  [`${HOME}\\a.zip\\in`]: {
    path: `${HOME}\\a.zip\\in`,
    parent: `${HOME}\\a.zip`,
    packed: true,
    entries: [{ ...file("c.txt", `${HOME}\\a.zip\\in\\c.txt`), packed: true }],
  },
};

// What `search` answers for each query; anything else fails.
const finds: Record<string, unknown> = {
  rep: { hits: [file("report.txt", `${HOME}\\Docs\\report.txt`)], truncated: false },
  re: { hits: [file("readme.md", `${HOME}\\readme.md`)], truncated: false },
  doc: { hits: [dir("Docs", `${HOME}\\Docs`)], truncated: false },
  many: { hits: [file("many.txt", `${HOME}\\many.txt`)], truncated: true },
  zzz: { hits: [], truncated: false },
  walk: { hits: [file("walked.txt", `${HOME}/walked.txt`)], truncated: false, folderOnly: true },
  tri: {
    hits: ["a", "b", "c"].map((n) => file(`tri-${n}.txt`, `${HOME}\\tri-${n}.txt`)),
    truncated: false,
  },
};

let calls: [string, unknown][];
let queries: string[];
// A path listed here answers only once its promise resolves: a slow folder.
let slow: Record<string, Promise<void>>;
// What `delete` answers: done, cancelled (false), or a failure to throw.
let deleting: boolean | { fails: string };
// Paths a `delete` removed; `list_dir` no longer shows them.
let gone: string[];
// Old path → new path for each `rename` done; `list_dir` shows the new one.
let renamed: Record<string, string>;
// Set to make `rename` fail with this text.
let renameFails: string | null;
// Folders `new_folder` made; `list_dir` shows them first in their parent.
let made: string[];
// What `paste` answers: done (a file `pasted.txt` appears in the folder),
// cancelled or nothing to paste (false), or a failure to throw.
let pasting: boolean | { fails: string };
// Folders a `paste` put `pasted.txt` into.
let pastedInto: string[];
// Set to make `copy` fail with this text.
let copyFails: string | null;
// Folders the core was asked to watch, in order.
let watched: string[];
// Files another program made; `list_dir` shows them first in their folder.
let outside: string[];
// When each of those was last changed; 0 unless set here.
let changed: Record<string, number>;
// The tab number each `search` was sent for.
let searchTabs: number[];
// The pane number each `watch` was sent for, and each `unwatch`.
let watchedPanes: number[];
let unwatched: number[];
// Each `send`: the paths, the folder they go to, and whether they move.
let sent: [string[], string, boolean][];
// Set to make `send` fail with this text.
let sendFails: string | null;
// Each menu opened: what is on offer, and where, if not at the mouse. A text
// to make the next ones fail with.
type Offer = { text: string; accelerator?: string; handler: { onmessage: (id: string) => void } };
let menus: { items: Offer[]; at?: unknown }[];
let menuFails: string | null;
// What Windows' own menu fails with, if it does.
let moreFails: string | null;
// Whether it got to be shown, and the number of each request for it.
let moreShown: boolean;
let turns: number[];
// The menus given back, by their number from 1.
let released: number[];
// As in Tauri, where the window then hangs for good: a menu is open, and
// another call about menus comes, or the other way round.
let menuOpen: boolean;
let closing: number;
let hung: string[];
// The paths of each `drag_out`, and a text to make it fail with.
let draggedOut: string[][];
let dragFails: string | null;
// Each folder `drag_target` was told, null for none, and why it refuses one.
let aimed: (string | null)[];
let refuses: Record<string, string>;
// The number of each drop `drop_here` was sent, and the folder it went into,
// the last one aimed at; a file `pasted.txt` then appears in it.
let drops: number[];
let droppedInto: string[];
// Set to make `drop_here` fail with this text.
let dropFails: string | null;
// What `session_load` answers: the session saved last, if any.
let session: unknown;
// Set to make `session_load` fail with this text.
let sessionFails: string | null;
// Each session `session_save` was given, in order.
let savedSessions: unknown[];
// Paths Windows marks hidden: `list_dir` leaves them out unless asked for
// them, and then flags them.
let secret: string[];
// What `read_text` finds in a file, null for no text; a file not here cannot be read.
let texts: Record<string, { text: string; cut: boolean } | null>;
// The stand-in for the worker that colours code: what it was asked, and a way to answer.
let toColour: Ask[];
let painted: (done: Coloured) => void;
// Paths kept online only: `list_dir` flags them.
let online: string[];
// Set to make `unpack` or `open_path` fail with this text.
let unpackFails: string | null;
let openFails: string | null;
// What `places` answers: nothing, unless a test sets it; a string fails it.
let places: unknown;

// The test page has no modal dialogs: opening one gives it the keyboard, and
// closing it gives the keyboard back, as the browser does.
let before: Element | null;
HTMLDialogElement.prototype.showModal = function () {
  before = document.activeElement;
  this.setAttribute("open", "");
  this.tabIndex = -1;
  this.focus();
};
HTMLDialogElement.prototype.close = function () {
  this.removeAttribute("open");
  (before as HTMLElement | null)?.focus();
  this.dispatchEvent(new Event("close"));
};

const baseName = (path: string) => path.slice(path.lastIndexOf("\\") + 1);
const parentOf = (path: string) => path.slice(0, path.lastIndexOf("\\"));

beforeEach(() => {
  calls = [];
  queries = [];
  slow = {};
  deleting = true;
  gone = [];
  renamed = {};
  renameFails = null;
  made = [];
  pasting = true;
  pastedInto = [];
  copyFails = null;
  watched = [];
  outside = [];
  changed = {};
  searchTabs = [];
  watchedPanes = [];
  unwatched = [];
  sent = [];
  sendFails = null;
  menus = [];
  menuFails = null;
  moreFails = null;
  moreShown = true;
  turns = [];
  released = [];
  menuOpen = false;
  closing = 0;
  hung = [];
  draggedOut = [];
  dragFails = null;
  aimed = [];
  refuses = {};
  drops = [];
  droppedInto = [];
  dropFails = null;
  session = null;
  sessionFails = null;
  savedSessions = [];
  secret = [];
  online = [];
  texts = {};
  toColour = [];
  unpackFails = null;
  openFails = null;
  places = undefined;
  mockIPC(
    async (cmd, args) => {
    // Asked once at the start, by every test: not among `calls`.
    if (cmd === "places") {
      if (typeof places === "string") throw places;
      return places;
    }
    if (cmd === "watch") {
      watched.push((args as { path: string }).path);
      watchedPanes.push((args as { pane: number }).pane);
      return;
    }
    if (cmd === "session_load") {
      await slow.session;
      if (sessionFails) throw sessionFails;
      return session;
    }
    if (cmd === "session_save") {
      savedSessions.push((args as { session: unknown }).session);
      return;
    }
    if (cmd === "unwatch") {
      unwatched.push((args as { pane: number }).pane);
      return;
    }
    if (cmd === "send") {
      const { paths, dest, moving } = args as { paths: string[]; dest: string; moving: boolean };
      sent.push([paths, dest, moving]);
      await slow.send;
      if (sendFails) throw sendFails;
      if (moving) gone.push(...paths);
      return true;
    }
    if (cmd === "plugin:menu|new") {
      if (menuOpen) hung.push("new");
      if (menuFails) throw menuFails;
      menus.push({ items: (args as { options: { items: Offer[] } }).options.items } as (typeof menus)[number]);
      return [menus.length, "menu"];
    }
    if (cmd === "plugin:menu|popup") {
      if (closing > 0) hung.push("popup");
      menus[menus.length - 1].at = (args as { at: unknown }).at;
      menuOpen = true;
      await slow.menu;
      menuOpen = false;
      return;
    }
    if (cmd === "plugin:resources|close") {
      if (menuOpen) hung.push("close");
      released.push((args as { rid: number }).rid);
      closing += 1;
      await new Promise((r) => setTimeout(r, 5));
      closing -= 1;
      return;
    }
    if (cmd === "drag_out") {
      draggedOut.push((args as { paths: string[] }).paths);
      await slow.drag;
      if (dragFails) throw dragFails;
      return;
    }
    if (cmd === "drag_target") {
      const dest = (args as { dest: string | null }).dest;
      aimed.push(dest);
      await slow[`aim ${dest}`];
      if (dest !== null && refuses[dest]) throw refuses[dest];
      return;
    }
    if (cmd === "drop_here") {
      const dest = aimed.filter((one) => one !== null).pop()!;
      drops.push((args as { number: number }).number);
      droppedInto.push(dest);
      await slow.drop;
      if (dropFails) throw dropFails;
      pastedInto.push(dest);
      return true;
    }
    if (cmd === "copy") {
      const { paths, cut } = args as { paths: string[]; cut: boolean };
      calls.push([cmd, [paths, cut]]);
      if (copyFails) throw copyFails;
      return;
    }
    if (cmd === "more_options") {
      const { paths, x, y, turn } = args as { paths: string[]; x: number; y: number; turn: number };
      calls.push([cmd, [paths, x, y]]);
      turns.push(turn);
      await slow.more;
      if (moreFails) throw moreFails;
      return moreShown;
    }
    if (cmd === "no_more_options") {
      calls.push([cmd, (args as { turn: number }).turn]);
      return;
    }
    if (cmd === "paste") {
      const dest = (args as { dest: string }).dest;
      calls.push([cmd, dest]);
      await slow.paste;
      if (typeof pasting === "object") throw pasting.fails;
      if (pasting) pastedInto.push(dest);
      return pasting;
    }
    if (cmd === "rename") {
      const { path, name } = args as { path: string; name: string };
      calls.push([cmd, [path, name]]);
      await slow.rename;
      if (renameFails) throw renameFails;
      renamed[path] = `${parentOf(path)}\\${name}`;
      return renamed[path];
    }
    if (cmd === "new_folder") {
      const parent = (args as { parent: string }).parent;
      calls.push([cmd, parent]);
      await slow.new_folder;
      made.push(`${parent}\\New folder`);
      return `${parent}\\New folder`;
    }
    if (cmd === "delete") {
      const paths = (args as { paths: string[] }).paths;
      calls.push([cmd, paths]);
      await slow.delete;
      if (typeof deleting === "object") throw deleting.fails;
      if (deleting) gone.push(...paths);
      return deleting;
    }
    const path = (args as { path: string | null }).path;
    calls.push([cmd, path]);
    if (cmd === "search") {
      const query = (args as { query: string }).query;
      queries.push(query);
      searchTabs.push((args as { tab: number }).tab);
      await slow[query];
      if (!finds[query]) throw "search failed";
      return finds[query];
    }
    if (cmd === "open_path" && openFails) throw openFails;
    if (cmd === "unpack") {
      await slow[`copy of ${path}`];
      if (unpackFails) throw unpackFails;
      return `C:\\copies\\1\\${baseName(path!)}`;
    }
    if (cmd === "read_text") {
      await slow[`text of ${path}`];
      if (!(path! in texts)) throw "Access is denied.";
      return texts[path!];
    }
    if (cmd !== "list_dir") return;
    await slow[path ?? HOME];
    const listing = disk[path ?? HOME] as { entries: { path: string }[] } | undefined;
    if (!listing || gone.includes(path ?? HOME)) throw "The system cannot find the path specified.";
    const shown = listing.entries
      .filter((e) => !gone.includes(e.path))
      .map((e) => (renamed[e.path] ? { ...e, path: renamed[e.path], name: baseName(renamed[e.path]) } : e));
    const fresh = made.filter((m) => parentOf(m) === (path ?? HOME)).map((m) => dir(baseName(m), m));
    const here = path ?? HOME;
    const arrived = pastedInto.includes(here) ? [file("pasted.txt", `${here}\\pasted.txt`)] : [];
    const others = outside.filter((o) => parentOf(o) === here).map((o) => ({ ...file(baseName(o), o), modifiedMs: changed[o] ?? 0 }));
    const all = [...others, ...fresh, ...shown, ...arrived].map((e) => ({ ...e, hidden: secret.includes(e.path), online: online.includes(e.path) }));
    return { ...listing, entries: (args as { hidden?: boolean }).hidden ? all : all.filter((e) => !e.hidden) };
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  // Leaving stops listening for events, a moment later: the mocks stay until then.
  await new Promise((r) => setTimeout(r));
  clearMocks();
});

function start() {
  render(<App />, {
    wrapper: ({ children }) => (
      <VirtuosoMockContext.Provider value={{ viewportHeight: 600, itemHeight: 28 }}>
        <VirtuosoGridMockContext.Provider value={{ viewportHeight: 888, viewportWidth: 480, itemHeight: 148, itemWidth: 120 }}>
          {children}
        </VirtuosoGridMockContext.Provider>
      </VirtuosoMockContext.Provider>
    ),
  });
  return userEvent.setup();
}

const address = () => (screen.getByLabelText("Address") as HTMLInputElement).value;

test("shows the home folder on start", async () => {
  start();

  expect(await screen.findByText("Docs")).toBeTruthy();
  expect(screen.getByText("notes.txt")).toBeTruthy();
  expect(address()).toBe(HOME);
  expect(calls).toEqual([["list_dir", null]]);
});

test("opens a folder on double-click", async () => {
  const user = start();

  await user.dblClick(await screen.findByText("Docs"));

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(screen.queryByText("notes.txt")).toBeNull();
});

test("opens a file on double-click", async () => {
  const user = start();

  await user.dblClick(await screen.findByText("notes.txt"));

  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));
  expect(address()).toBe(HOME);
  expect(screen.getByText("Docs")).toBeTruthy();
});

test("goes up to the parent", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.click(screen.getByRole("button", { name: "Up" }));

  await waitFor(() => expect(address()).toBe("C:\\Users"));
  expect(screen.getByText("me")).toBeTruthy();
});

test("disables Up at a drive root", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\{Enter}");

  await screen.findByText("Users");
  expect((screen.getByRole("button", { name: "Up" }) as HTMLButtonElement).disabled).toBe(true);
});

test("goes back to the previous folder", async () => {
  const user = start();
  expect((await screen.findByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(true);
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));

  await user.click(screen.getByRole("button", { name: "Back" }));

  await waitFor(() => expect(address()).toBe(HOME));
  expect(screen.getByText("notes.txt")).toBeTruthy();
});

test("navigates to a typed path", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\Users{Enter}");

  expect(await screen.findByText("me")).toBeTruthy();
});

test("shows an error and stays usable", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\nope{Enter}");

  expect((await screen.findByRole("alert")).textContent).toContain("cannot find the path");
  expect(screen.getByText("notes.txt")).toBeTruthy();

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\Users{Enter}");
  expect(await screen.findByText("me")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("says when a folder is empty", async () => {
  const user = start();

  await user.dblClick(await screen.findByText("Docs"));

  expect(await screen.findByText("This folder is empty")).toBeTruthy();
});

test("a slow folder does not replace the one opened after it", async () => {
  const user = start();
  await screen.findByText("Docs");
  let release = () => {};
  slow["C:\\Users"] = new Promise((r) => (release = r));

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\Users{Enter}");
  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\{Enter}");
  await screen.findByText("Users");
  release();
  await new Promise((r) => setTimeout(r, 20));

  expect(address()).toBe("C:\\");
  expect(screen.queryByText("me")).toBeNull();
});

test("selection stops at the first entry, and Enter opens a folder", async () => {
  const user = start();
  await screen.findByText("Docs");

  screen.getByLabelText("Files").focus();
  await user.keyboard("{ArrowUp}{Enter}");

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
});

test("selection stops at the last entry, and ArrowUp moves back", async () => {
  const user = start();
  await screen.findByText("Docs");

  screen.getByLabelText("Files").focus();
  await user.keyboard("{ArrowDown}{ArrowDown}{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));
  await user.keyboard("{ArrowUp}{Enter}");

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
});

test("searches the current folder as you type", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "rep");

  expect(await screen.findByText("report.txt")).toBeTruthy();
  expect(screen.getByText(`${HOME}\\Docs\\report.txt`)).toBeTruthy();
  expect(screen.queryByText("notes.txt")).toBeNull();
  expect(calls).toContainEqual(["search", HOME]);
  expect(queries).toEqual(["rep"]);
});

test("says when nothing matches", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "zzz");

  expect(await screen.findByText("No results")).toBeTruthy();
});

test("Escape returns to the folder", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "rep");
  await screen.findByText("report.txt");

  await user.keyboard("{Escape}");

  expect(await screen.findByText("notes.txt")).toBeTruthy();
  expect(screen.queryByText("report.txt")).toBeNull();
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("");
});

test("says when results are capped", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "many");

  expect(await screen.findByText("Showing the first 500 results")).toBeTruthy();
});

test("says when results cover this folder only", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "walk");

  await screen.findByText("walked.txt");
  expect(screen.getByRole("status").textContent).toBe("Showing matches under this folder only");

  await user.clear(screen.getByLabelText("Search"));
  await user.type(screen.getByLabelText("Search"), "rep");
  await screen.findByText("report.txt");
  expect(screen.queryByRole("status")).toBeNull();
});

test("says it is searching until the answer arrives", async () => {
  const user = start();
  await screen.findByText("Docs");
  let release = () => {};
  slow["rep"] = new Promise((r) => (release = r));

  await user.type(screen.getByLabelText("Search"), "rep");

  expect((await screen.findByRole("status")).textContent).toBe("Searching…");
  release();
  await screen.findByText("report.txt");
  expect(screen.queryByRole("status")).toBeNull();
});

test("an older search does not replace a newer one", async () => {
  const user = start();
  await screen.findByText("Docs");
  let release = () => {};
  slow["re"] = new Promise((r) => (release = r));

  await user.type(screen.getByLabelText("Search"), "re");
  await waitFor(() => expect(queries).toEqual(["re"]));
  await user.type(screen.getByLabelText("Search"), "p");
  await screen.findByText("report.txt");
  release();
  await new Promise((r) => setTimeout(r, 20));

  expect(screen.getByText("report.txt")).toBeTruthy();
  expect(screen.queryByText("readme.md")).toBeNull();
});

test("opening a folder from results leaves search", async () => {
  const user = start();
  await screen.findByText("notes.txt");
  await user.type(screen.getByLabelText("Search"), "doc");
  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());

  await user.dblClick(screen.getByText("Docs"));

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("");
  expect(await screen.findByText("This folder is empty")).toBeTruthy();
});

test("shows an error when the search fails", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "boom");

  expect((await screen.findByRole("alert")).textContent).toContain("search failed");
  expect(screen.getByText("notes.txt")).toBeTruthy();
});

test("leaving search puts the selection back on the first entry", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await screen.findByText("tri-c.txt");
  screen.getByLabelText("Files").focus();

  await user.keyboard("{ArrowDown}{ArrowDown}{Escape}");
  await screen.findByText("notes.txt");
  await user.keyboard("{Enter}");

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
});

test("a failed search does not leave the previous results up", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "rep");
  await screen.findByText("report.txt");

  await user.type(screen.getByLabelText("Search"), "x");

  expect((await screen.findByRole("alert")).textContent).toContain("search failed");
  expect(screen.queryByText("report.txt")).toBeNull();
  expect(screen.getByText("notes.txt")).toBeTruthy();
});

test("leaving search clears its error", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "boom");
  await screen.findByRole("alert");

  await user.keyboard("{Escape}");

  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

test("moves selection with the keyboard", async () => {
  const user = start();
  await screen.findByText("Docs");

  screen.getByLabelText("Files").focus();
  await user.keyboard("{ArrowDown}{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));

  await user.keyboard("{Backspace}");
  await waitFor(() => expect(address()).toBe("C:\\Users"));
});

test("Delete sends the selected entry to the Recycle Bin and lists the folder again", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Delete}");

  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());
  expect(screen.getByText("Docs")).toBeTruthy();
  expect(calls).toEqual([
    ["list_dir", null],
    ["delete", [`${HOME}\\notes.txt`]],
    ["list_dir", HOME],
  ]);
  expect(address()).toBe(HOME);
  expect((screen.getByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(true);
});

test("opening another folder while a delete is still running keeps that folder", async () => {
  let finish = () => {};
  slow.delete = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{Delete}");
  await waitFor(() => expect(calls).toContainEqual(["delete", [`${HOME}\\notes.txt`]]));

  await user.dblClick(screen.getByText("Docs"));
  await screen.findByText("This folder is empty");
  finish();
  await new Promise((r) => setTimeout(r, 50));

  expect(address()).toBe(`${HOME}\\Docs`);
  expect(screen.getByText("This folder is empty")).toBeTruthy();
  expect(calls.filter(([cmd]) => cmd === "list_dir")).toEqual([
    ["list_dir", null],
    ["list_dir", `${HOME}\\Docs`],
  ]);
});

test("Delete pressed again while a delete is running sends nothing more", async () => {
  let finish = () => {};
  slow.delete = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Delete}{Delete}");
  finish();

  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());
  expect(calls.filter(([cmd]) => cmd === "delete")).toHaveLength(1);
});

test("a folder still loading when a delete finishes is opened all the same", async () => {
  let arrive = () => {};
  slow[`${HOME}\\Docs`] = new Promise((resolve) => (arrive = resolve));
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await user.click(screen.getByText("notes.txt"));

  await user.keyboard("{Delete}");
  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());
  arrive();

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(screen.getByText("This folder is empty")).toBeTruthy();
});

test("Delete pressed again while the folder is being listed again sends nothing more", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  let arrive = () => {};
  slow[HOME] = new Promise((resolve) => (arrive = resolve));

  await user.keyboard("{Delete}");
  await waitFor(() => expect(calls).toContainEqual(["list_dir", HOME]));
  await user.keyboard("{Delete}");
  arrive();

  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());
  expect(calls.filter(([cmd]) => cmd === "delete")).toHaveLength(1);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("after a delete the selection stays on the same row", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-b.txt"));

  await user.keyboard("{Delete}");
  await waitFor(() => expect(screen.queryByText("tri-b.txt")).toBeNull());
  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\tri-c.txt`]));

  // The last row gone: the one before it is selected.
  await user.keyboard("{Delete}");
  await waitFor(() => expect(screen.queryByText("tri-c.txt")).toBeNull());
  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\tri-a.txt`]));
});

test("leaving search while a delete is running still drops the file from the folder", async () => {
  let finish = () => {};
  slow.delete = new Promise((resolve) => (finish = resolve));
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "doc");
  await user.click(await screen.findByText(`${HOME}\\Docs`));
  await user.keyboard("{Delete}");
  await waitFor(() => expect(calls).toContainEqual(["delete", [`${HOME}\\Docs`]]));

  await user.keyboard("{Escape}");
  await screen.findByText("notes.txt");
  finish();

  await waitFor(() => expect(screen.queryByText("Docs")).toBeNull());
  expect(screen.getByText("notes.txt")).toBeTruthy();
});

test("a cancelled delete changes nothing", async () => {
  deleting = false;
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Delete}");

  await waitFor(() => expect(calls).toContainEqual(["delete", [`${HOME}\\notes.txt`]]));
  expect(screen.getByText("notes.txt")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
  // Listed again all the same: a delete cancelled halfway may have removed some of it.
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === "list_dir")).toHaveLength(2));
  expect(screen.getByText("notes.txt")).toBeTruthy();
});

test("a failed delete shows why and keeps the entry", async () => {
  deleting = { fails: "The file is in use." };
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Delete}");

  expect((await screen.findByRole("alert")).textContent).toContain("in use");
  expect(screen.getByText("notes.txt")).toBeTruthy();
});

test("Delete on a search result removes that hit", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-b.txt"));

  await user.keyboard("{Delete}");

  await waitFor(() => expect(screen.queryByText("tri-b.txt")).toBeNull());
  expect(calls).toContainEqual(["delete", [`${HOME}\\tri-b.txt`]]);
  expect(screen.getByText("tri-a.txt")).toBeTruthy();
  expect(screen.getByText("tri-c.txt")).toBeTruthy();
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("tri");
  expect(queries).toEqual(["tri"]);
});

test("Delete in an empty folder does nothing", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await screen.findByText("This folder is empty");
  screen.getByLabelText("Files").focus();

  await user.keyboard("{Delete}");

  expect(calls.some(([cmd]) => cmd === "delete")).toBe(false);
});

const field = () => screen.getByLabelText("New name") as HTMLInputElement;

test("F2 renames the selected entry and keeps it selected", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{F2}");
  await user.clear(field());
  await user.keyboard("todo.txt{Enter}");

  expect(await screen.findByText("todo.txt")).toBeTruthy();
  expect(screen.queryByText("notes.txt")).toBeNull();
  expect(screen.queryByLabelText("New name")).toBeNull();
  expect(calls).toContainEqual(["rename", [`${HOME}\\notes.txt`, "todo.txt"]]);
  // Still the selected row, and the list has the keyboard again.
  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\todo.txt`]));
});

test("F2 selects the name without its extension", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");

  expect(field().value).toBe("notes.txt");
  expect([field().selectionStart, field().selectionEnd]).toEqual([0, 5]);

  // A folder has no extension to keep.
  await user.keyboard("{Escape}");
  await user.click(screen.getByText("Docs"));
  await user.keyboard("{F2}");
  expect([field().selectionStart, field().selectionEnd]).toEqual([0, 4]);
});

test("Escape while renaming changes nothing", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-b.txt"));
  await user.keyboard("{F2}");
  await user.keyboard("x{Escape}");

  expect(screen.queryByLabelText("New name")).toBeNull();
  expect(calls.some(([cmd]) => cmd === "rename")).toBe(false);
  // Escape ended the rename only: the search is still up.
  expect(screen.getByText("tri-b.txt")).toBeTruthy();
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("tri");
});

test("a refused rename shows why and keeps the field open", async () => {
  renameFails = "Docs already exists in this folder";
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  await user.clear(field());

  await user.keyboard("Docs{Enter}");

  expect((await screen.findByRole("alert")).textContent).toContain("already exists");
  expect(field().value).toBe("Docs");
});

test("keys typed while renaming do not act on the list", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");

  await user.keyboard("{End}{Backspace}{Delete}{ArrowUp}");

  expect(field().value).toBe("notes.tx");
  expect(calls).toEqual([["list_dir", null]]);
  expect(address()).toBe(HOME);
});

test("a rename left unchanged asks for nothing", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{F2}{Enter}");

  expect(screen.queryByLabelText("New name")).toBeNull();
  expect(calls).toEqual([["list_dir", null]]);
});

test("Ctrl+Shift+N makes a folder and starts renaming it", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Control>}{Shift>}N{/Shift}{/Control}");

  await waitFor(() => expect(field().value).toBe("New folder"));
  expect(calls).toContainEqual(["new_folder", HOME]);
  expect(field().closest("tr")?.className).toBe("selected");
  expect([field().selectionStart, field().selectionEnd]).toEqual([0, 10]);
});

test("Ctrl+Shift+N does nothing while searching", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-b.txt"));

  await user.keyboard("{Control>}{Shift>}N{/Shift}{/Control}");
  await new Promise((r) => setTimeout(r, 50));

  expect(calls.some(([cmd]) => cmd === "new_folder")).toBe(false);
});

test("F2 on a search result renames that hit", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-b.txt"));

  await user.keyboard("{F2}");
  await user.clear(field());
  await user.keyboard("tri-z.txt{Enter}");

  expect(await screen.findByText("tri-z.txt")).toBeTruthy();
  expect(screen.queryByText("tri-b.txt")).toBeNull();
  expect(screen.getByText(`${HOME}\\tri-z.txt`)).toBeTruthy();
  expect(calls).toContainEqual(["rename", [`${HOME}\\tri-b.txt`, "tri-z.txt"]]);
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("tri");
  expect(queries).toEqual(["tri"]);
});

test("a rename that finishes after its field was left does not take the keyboard", async () => {
  let finish = () => {};
  slow.rename = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  await user.clear(field());
  await user.keyboard("todo.txt{Enter}");

  await user.click(screen.getByLabelText("Search"));
  finish();
  await screen.findByText("todo.txt");

  expect(document.activeElement).toBe(screen.getByLabelText("Search"));
  await user.keyboard("{Backspace}");
  expect(address()).toBe(HOME);
});

test("a rename that finishes under search results leaves their selection alone", async () => {
  let finish = () => {};
  slow.rename = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  await user.clear(field());
  await user.keyboard("todo.txt{Enter}");

  await user.type(screen.getByLabelText("Search"), "tri");
  await screen.findByText("tri-a.txt");
  finish();
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === "list_dir").length).toBe(2));
  await new Promise((r) => setTimeout(r, 20));

  expect(screen.getByText("tri-a.txt").closest("tr")?.className).toBe("selected");
});

test("a new folder that arrives after the list was left is not put into rename", async () => {
  let finish = () => {};
  slow.new_folder = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{Control>}{Shift>}N{/Shift}{/Control}");

  await user.click(screen.getByLabelText("Address"));
  finish();
  await screen.findByText("New folder");

  expect(screen.queryByLabelText("New name")).toBeNull();
  expect(document.activeElement).toBe(screen.getByLabelText("Address"));
});

test("a rename whose field closed with nothing else focused gives the list the keyboard", async () => {
  let finish = () => {};
  slow.rename = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  await user.clear(field());
  await user.keyboard("todo.txt{Enter}");

  // A shell dialog takes the window's focus: the field goes, nothing gets it.
  fireEvent.blur(field());
  finish();
  await screen.findByText("todo.txt");

  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\todo.txt`]));
});

test("search results arriving end a rename begun in the folder", async () => {
  let arrive = () => {};
  slow.tri = new Promise((resolve) => (arrive = resolve));
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  // Past the pause in typing: the search is out, its answer is not in.
  await new Promise((r) => setTimeout(r, 200));
  await user.click(screen.getByText("notes.txt"));
  await user.keyboard("{F2}");
  arrive();
  await screen.findByText("tri-a.txt");

  await user.clear(screen.getByLabelText("Search"));
  await screen.findByText("notes.txt");
  expect(screen.queryByLabelText("New name")).toBeNull();
});

// A row's name: the text in its name cell, past the icon.
const named = (td: Element) => [...td.childNodes].find((node) => node.nodeType === Node.TEXT_NODE)?.textContent;

// The names of the selected rows, top to bottom.
const picked = () =>
  [...document.querySelectorAll("tr.selected td.name")].map((td) => td.querySelector("input")?.value ?? named(td));

async function clickWith(user: ReturnType<typeof start>, key: "Control" | "Shift", name: string) {
  await user.keyboard(`{${key}>}`);
  await user.click(screen.getByText(name));
  await user.keyboard(`{/${key}}`);
}

// Three search hits: tri-a.txt, tri-b.txt, tri-c.txt.
async function three() {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-a.txt"));
  return user;
}

test("Ctrl+click adds an entry to the selection, and again takes it out", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));

  await clickWith(user, "Control", "notes.txt");
  expect(picked()).toEqual(["Docs", "notes.txt"]);

  await clickWith(user, "Control", "notes.txt");
  expect(picked()).toEqual(["Docs"]);
});

test("Shift+click selects the rows in between", async () => {
  const user = await three();

  await clickWith(user, "Shift", "tri-c.txt");
  expect(picked()).toEqual(["tri-a.txt", "tri-b.txt", "tri-c.txt"]);

  await clickWith(user, "Shift", "tri-b.txt");
  expect(picked()).toEqual(["tri-a.txt", "tri-b.txt"]);
});

test("Shift+arrows grow and shrink the selection", async () => {
  const user = await three();

  await user.keyboard("{Shift>}{ArrowDown}{ArrowDown}{/Shift}");
  expect(picked()).toEqual(["tri-a.txt", "tri-b.txt", "tri-c.txt"]);

  await user.keyboard("{Shift>}{ArrowUp}{/Shift}");
  expect(picked()).toEqual(["tri-a.txt", "tri-b.txt"]);
});

test("a plain arrow goes back to one entry", async () => {
  const user = await three();
  await clickWith(user, "Shift", "tri-c.txt");

  await user.keyboard("{ArrowUp}");

  expect(picked()).toEqual(["tri-b.txt"]);
});

test("Ctrl+A selects every entry, but not from the search box", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await screen.findByText("tri-a.txt");
  await user.keyboard("{Control>}a{/Control}");
  expect(picked()).toEqual(["tri-a.txt"]);

  await user.click(screen.getByText("tri-b.txt"));
  await user.keyboard("{Control>}a{/Control}");
  expect(picked()).toEqual(["tri-a.txt", "tri-b.txt", "tri-c.txt"]);
});

test("Delete sends every selected entry in one call", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "notes.txt");

  await user.keyboard("{Delete}");

  expect(await screen.findByText("This folder is empty")).toBeTruthy();
  expect(calls.filter(([cmd]) => cmd === "delete")).toEqual([
    ["delete", [`${HOME}\\Docs`, `${HOME}\\notes.txt`]],
  ]);
});

test("Delete on several search results removes those hits", async () => {
  const user = await three();
  await clickWith(user, "Shift", "tri-b.txt");

  await user.keyboard("{Delete}");

  await waitFor(() => expect(screen.queryByText("tri-a.txt")).toBeNull());
  expect(screen.queryByText("tri-b.txt")).toBeNull();
  expect(calls).toContainEqual(["delete", [`${HOME}\\tri-a.txt`, `${HOME}\\tri-b.txt`]]);
  await waitFor(() => expect(picked()).toEqual(["tri-c.txt"]));
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("tri");
});

test("Enter with several selected opens only the entry the keyboard is on", async () => {
  const user = await three();
  await clickWith(user, "Shift", "tri-c.txt");

  await user.keyboard("{Enter}");

  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\tri-c.txt`]));
  expect(calls.filter(([cmd]) => cmd === "open_path").length).toBe(1);
});

test("F2 with several selected renames the entry the keyboard is on", async () => {
  const user = await three();
  await clickWith(user, "Shift", "tri-b.txt");

  await user.keyboard("{F2}");

  expect(field().value).toBe("tri-b.txt");
  expect(picked()).toEqual(["tri-b.txt"]);
});

test("a cancelled delete of several removes nothing and keeps them selected", async () => {
  deleting = false;
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "notes.txt");

  await user.keyboard("{Delete}");

  await waitFor(() => expect(calls.filter(([cmd]) => cmd === "list_dir").length).toBe(2));
  // The list was read again: the selection is still on the same entries.
  expect(picked()).toEqual(["Docs", "notes.txt"]);
  expect(screen.getByText("Docs")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("opening a folder goes back to one selected entry", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await clickWith(user, "Control", "Docs");

  await user.keyboard("{Enter}");
  await screen.findByText("This folder is empty");
  await user.click(screen.getByText("Back"));

  await screen.findByText("notes.txt");
  expect(picked()).toEqual(["Docs"]);
});

test("Shift+arrow after Ctrl+click took a row out starts from the row the keyboard is on", async () => {
  const user = await three();
  await clickWith(user, "Control", "tri-c.txt");
  await clickWith(user, "Control", "tri-c.txt");
  expect(picked()).toEqual(["tri-a.txt"]);

  await user.keyboard("{Shift>}{ArrowDown}{/Shift}");

  expect(picked()).toEqual(["tri-a.txt", "tri-b.txt"]);
});

test("with nothing selected, Delete, Enter and F2 do nothing", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "Docs");
  expect(picked()).toEqual([]);

  await user.keyboard("{Delete}{Enter}{F2}");
  await new Promise((r) => setTimeout(r, 50));

  expect(calls).toEqual([["list_dir", null]]);
  expect(screen.queryByLabelText("New name")).toBeNull();
});

test("Ctrl+C sends the selected paths to the clipboard as a copy", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "notes.txt");

  await user.keyboard("{Control>}c{/Control}");

  await waitFor(() =>
    expect(calls.filter(([cmd]) => cmd === "copy")).toEqual([
      ["copy", [[`${HOME}\\Docs`, `${HOME}\\notes.txt`], false]],
    ]),
  );
  // Copying changes nothing on screen.
  expect(picked()).toEqual(["Docs", "notes.txt"]);
});

test("Ctrl+X sends them as a cut", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Control>}x{/Control}");

  await waitFor(() => expect(calls).toContainEqual(["copy", [[`${HOME}\\notes.txt`], true]]));
});

test("Ctrl+V pastes into the open folder and lists it again", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Control>}v{/Control}");

  expect(await screen.findByText("pasted.txt")).toBeTruthy();
  expect(calls.filter(([cmd]) => cmd === "paste")).toEqual([["paste", HOME]]);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("Ctrl+V does nothing while search results are showing", async () => {
  const user = await three();

  await user.keyboard("{Control>}v{/Control}");
  await new Promise((r) => setTimeout(r, 50));

  expect(calls.some(([cmd]) => cmd === "paste")).toBe(false);
});

test("Ctrl+C on search results copies those hits", async () => {
  const user = await three();
  await clickWith(user, "Shift", "tri-b.txt");

  await user.keyboard("{Control>}c{/Control}");

  await waitFor(() =>
    expect(calls).toContainEqual(["copy", [[`${HOME}\\tri-a.txt`, `${HOME}\\tri-b.txt`], false]]),
  );
});

test("a paste that fails shows why", async () => {
  pasting = { fails: "Not a folder that can be pasted into" };
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Control>}v{/Control}");

  expect((await screen.findByRole("alert")).textContent).toContain("pasted into");
  // The list still answers.
  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));
});

test("a copy that fails shows why", async () => {
  copyFails = "The clipboard is in use by another program";
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Control>}c{/Control}");

  expect((await screen.findByRole("alert")).textContent).toContain("in use");
});

test("a cancelled paste still lists the folder again", async () => {
  pasting = false;
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await user.keyboard("{Control>}v{/Control}");

  await waitFor(() => expect(calls.filter(([cmd]) => cmd === "list_dir").length).toBe(2));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("Ctrl+V while another operation is running does nothing", async () => {
  let finish = () => {};
  slow.delete = new Promise((resolve) => (finish = resolve));
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{Delete}");

  await user.keyboard("{Control>}v{/Control}");
  finish();
  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());

  expect(calls.some(([cmd]) => cmd === "paste")).toBe(false);
});

test("Ctrl+C with nothing selected sends nothing", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "Docs");

  await user.keyboard("{Control>}c{/Control}{Control>}x{/Control}");
  await new Promise((r) => setTimeout(r, 50));

  expect(calls.some(([cmd]) => cmd === "copy")).toBe(false);
});

test("Ctrl+C, Ctrl+X and Ctrl+V in the search box are left to the text field", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.click(screen.getByLabelText("Search"));

  await user.keyboard("{Control>}c{/Control}{Control>}x{/Control}{Control>}v{/Control}");
  await new Promise((r) => setTimeout(r, 50));

  expect(calls).toEqual([["list_dir", null]]);
});

const listings = () => calls.filter(([cmd]) => cmd === "list_dir").length;

test("the open folder is listed again when the core says it changed", async () => {
  start();
  await screen.findByText("Docs");
  outside.push(`${HOME}\\arrived.txt`);

  await emit("folder-changed", HOME);

  expect(await screen.findByText("arrived.txt")).toBeTruthy();
});

test("a change in another folder is ignored", async () => {
  start();
  await screen.findByText("Docs");

  await emit("folder-changed", "C:\\Users");
  await new Promise((r) => setTimeout(r, 50));

  expect(listings()).toBe(1);
});

test("the core is told which folder is on screen", async () => {
  const user = start();
  await screen.findByText("Docs");
  expect(watched).toEqual([HOME]);

  await user.dblClick(screen.getByText("Docs"));

  await waitFor(() => expect(watched).toEqual([HOME, `${HOME}\\Docs`]));
});

test("the selection follows the entries through an update", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "notes.txt");
  outside.push(`${HOME}\\arrived.txt`);

  await emit("folder-changed", HOME);
  await screen.findByText("arrived.txt");

  expect(picked()).toEqual(["Docs", "notes.txt"]);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));
});

test("a selected entry that was removed drops out of the selection", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  await clickWith(user, "Control", "notes.txt");
  gone.push(`${HOME}\\notes.txt`);

  await emit("folder-changed", HOME);

  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());
  expect(picked()).toEqual(["Docs"]);
});

test("a name being typed survives an update", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  await user.keyboard("draft");
  outside.push(`${HOME}\\arrived.txt`);

  await emit("folder-changed", HOME);
  await screen.findByText("arrived.txt");

  expect(field().value).toBe("draft.txt");
  expect(document.activeElement).toBe(field());
});

test("F5 lists the folder again", async () => {
  start();
  await screen.findByText("Docs");
  outside.push(`${HOME}\\arrived.txt`);

  // False: the key was taken, so the page is not loaded again.
  expect(fireEvent.keyDown(window, { key: "F5" })).toBe(false);

  expect(await screen.findByText("arrived.txt")).toBeTruthy();
  expect(calls.filter(([cmd]) => cmd === "list_dir")).toEqual([
    ["list_dir", null],
    ["list_dir", HOME],
  ]);
});

test("the open folder disappearing opens its parent", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  gone.push(`${HOME}\\Docs`);

  await emit("folder-gone", `${HOME}\\Docs`);

  await waitFor(() => expect(address()).toBe(HOME));
  expect(screen.getByText("notes.txt")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("an update while search results are showing leaves the results alone", async () => {
  const user = await three();
  await user.click(screen.getByText("tri-b.txt"));
  outside.push(`${HOME}\\arrived.txt`);

  await emit("folder-changed", HOME);
  await waitFor(() => expect(listings()).toBe(2));

  expect(picked()).toEqual(["tri-b.txt"]);
  expect(screen.queryByText("arrived.txt")).toBeNull();
  await user.clear(screen.getByLabelText("Search"));
  expect(await screen.findByText("arrived.txt")).toBeTruthy();
});

test("an older reading of the folder does not replace a newer one", async () => {
  start();
  await screen.findByText("Docs");
  let release = () => {};
  slow[HOME] = new Promise((resolve) => (release = resolve));
  await emit("folder-changed", HOME);
  await waitFor(() => expect(listings()).toBe(2));
  delete slow[HOME];
  outside.push(`${HOME}\\arrived.txt`);
  await emit("folder-changed", HOME);
  await screen.findByText("arrived.txt");

  // What the slow, older reading answers: the folder as it was before.
  outside.length = 0;
  release();
  await new Promise((r) => setTimeout(r, 50));

  expect(screen.getByText("arrived.txt")).toBeTruthy();
});

test("a rename whose listing is overtaken by a newer one still selects the renamed entry", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  let release = () => {};
  slow[HOME] = new Promise((resolve) => (release = resolve));
  await user.keyboard("z{Enter}");
  await waitFor(() => expect(listings()).toBe(2));
  delete slow[HOME];
  outside.push(`${HOME}\\arrived.txt`);
  await emit("folder-changed", HOME);
  await screen.findByText("arrived.txt");

  release();

  await waitFor(() => expect(picked()).toEqual(["z.txt"]));
});

test("a watch that ended on a folder that is still there is started again", async () => {
  start();
  await screen.findByText("Docs");
  expect(watched).toEqual([HOME]);

  // Removed and made again by another program before it could be listed.
  await emit("folder-gone", HOME);

  await waitFor(() => expect(watched).toEqual([HOME, HOME]));
  expect(address()).toBe(HOME);
});

test("F5 tries again when no folder could be listed", async () => {
  gone.push(HOME);
  start();
  await screen.findByRole("alert");
  gone.length = 0;

  fireEvent.keyDown(window, { key: "F5" });

  expect(await screen.findByText("Docs")).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a change reported while another folder is opening does not bring the old rows back", async () => {
  const user = start();
  await screen.findByText("Docs");
  let openDocs = () => {};
  slow[`${HOME}\\Docs`] = new Promise((resolve) => (openDocs = resolve));
  await user.dblClick(screen.getByText("Docs"));
  await waitFor(() => expect(listings()).toBe(2));
  let listHome = () => {};
  slow[HOME] = new Promise((resolve) => (listHome = resolve));
  await emit("folder-changed", HOME);
  await waitFor(() => expect(listings()).toBe(3));

  // The new folder arrives, and the old one's fresh listing right behind it.
  openDocs();
  listHome();

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  await new Promise((r) => setTimeout(r, 50));
  expect(screen.queryByText("notes.txt")).toBeNull();
  expect(screen.getByText("This folder is empty")).toBeTruthy();
});

test("a rename's listing arriving right behind a newer one selects the renamed entry, not its old row", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F2}");
  let older = () => {};
  slow[HOME] = new Promise((resolve) => (older = resolve));
  await user.keyboard("z{Enter}");
  await waitFor(() => expect(listings()).toBe(2));
  let newer = () => {};
  slow[HOME] = new Promise((resolve) => (newer = resolve));
  outside.push(`${HOME}\\arrived.txt`);
  await emit("folder-changed", HOME);
  await waitFor(() => expect(listings()).toBe(3));

  // Both answers before anything is drawn again.
  newer();
  older();

  await screen.findByText("arrived.txt");
  await waitFor(() => expect(picked()).toEqual(["z.txt"]));
});

// Tabs. Every tab stays in the page, hidden; these look only at the one in front.
const tabNames = () => screen.getAllByRole("tab").map((tab) => tab.textContent);
const frontTab = () => screen.getAllByRole("tab").findIndex((tab) => tab.getAttribute("aria-selected") === "true");
const front = () => within(screen.getByRole("tabpanel"));
const frontAddress = () => (front().getByLabelText("Address") as HTMLInputElement).value;
const frontPicked = () =>
  [...screen.getByRole("tabpanel").querySelectorAll("tr.selected td.name")].map(named);
const newTab = (user: ReturnType<typeof start>) => user.keyboard("{Control>}t{/Control}");

// Three tabs: the home folder, Docs, and C:\ in front.
async function threeTabs() {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await user.dblClick(await front().findByText("Docs"));
  await waitFor(() => expect(frontAddress()).toBe(`${HOME}\\Docs`));
  await newTab(user);
  await waitFor(() => expect(frontAddress()).toBe(`${HOME}\\Docs`));
  await user.clear(front().getByLabelText("Address"));
  await user.type(front().getByLabelText("Address"), "C:\\{Enter}");
  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs", "C:\\"]));
  return user;
}

test("starts with one tab named for its folder", async () => {
  start();
  await screen.findByText("Docs");

  expect(tabNames()).toEqual(["me"]);
  expect(frontTab()).toBe(0);
});

test("Ctrl+T opens a tab on the same folder and moves to it", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));

  await newTab(user);

  await waitFor(() => expect(tabNames()).toEqual(["Docs", "Docs"]));
  expect(frontTab()).toBe(1);
  expect(frontAddress()).toBe(`${HOME}\\Docs`);
  expect(document.activeElement).toBe(front().getByLabelText("Files"));
});

test("the + button opens a tab", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.click(screen.getByRole("button", { name: "New tab" }));

  await waitFor(() => expect(tabNames()).toEqual(["me", "me"]));
  expect(frontTab()).toBe(1);
});

test("each tab keeps its own folder", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await user.dblClick(await front().findByText("Docs"));
  await waitFor(() => expect(frontAddress()).toBe(`${HOME}\\Docs`));

  await user.click(screen.getAllByRole("tab")[0]);
  expect(frontAddress()).toBe(HOME);
  expect(front().getByText("notes.txt")).toBeTruthy();

  await user.click(screen.getAllByRole("tab")[1]);
  expect(frontAddress()).toBe(`${HOME}\\Docs`);
  expect(front().getByText("This folder is empty")).toBeTruthy();
});

test("a tab's name follows its folder", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(tabNames()).toEqual(["Docs"]));

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\{Enter}");

  await waitFor(() => expect(tabNames()).toEqual(["C:\\"]));
});

test("a tab keeps its selection, search and Back through a switch", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.click(screen.getByRole("button", { name: "Up" }));
  await screen.findByText("me", { selector: "td" });
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-b.txt"));
  await clickWith(user, "Control", "tri-c.txt");

  await newTab(user);
  await waitFor(() => expect(frontTab()).toBe(1));
  await user.click(screen.getAllByRole("tab")[0]);

  expect((front().getByLabelText("Search") as HTMLInputElement).value).toBe("tri");
  expect(front().getByText("tri-a.txt")).toBeTruthy();
  expect(frontPicked()).toEqual(["tri-b.txt", "tri-c.txt"]);
  expect((front().getByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(false);
});

test("Ctrl+Tab goes to the next tab and wraps; Ctrl+Shift+Tab goes back", async () => {
  const user = await threeTabs();
  expect(frontTab()).toBe(2);

  await user.keyboard("{Control>}{Tab}{/Control}");
  expect(frontTab()).toBe(0);
  expect(frontAddress()).toBe(HOME);
  expect(document.activeElement).toBe(front().getByLabelText("Files"));
  await user.keyboard("{Control>}{Tab}{/Control}");
  expect(frontTab()).toBe(1);

  await user.keyboard("{Control>}{Shift>}{Tab}{/Shift}{/Control}");
  expect(frontTab()).toBe(0);
  await user.keyboard("{Control>}{Shift>}{Tab}{/Shift}{/Control}");
  expect(frontTab()).toBe(2);
  expect(frontAddress()).toBe("C:\\");
});

test("Ctrl+W closes the tab and moves to its neighbour", async () => {
  const user = await threeTabs();

  // The last one: the tab before it comes to the front.
  await user.keyboard("{Control>}w{/Control}");
  expect(tabNames()).toEqual(["me", "Docs"]);
  expect(frontTab()).toBe(1);
  expect(frontAddress()).toBe(`${HOME}\\Docs`);
  expect(document.activeElement).toBe(front().getByLabelText("Files"));

  // Not the last one: the tab after it does.
  await user.click(screen.getAllByRole("tab")[0]);
  await user.keyboard("{Control>}w{/Control}");
  expect(tabNames()).toEqual(["Docs"]);
  expect(frontAddress()).toBe(`${HOME}\\Docs`);
});

test("closing the last tab leaves a fresh one on the home folder", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(tabNames()).toEqual(["Docs"]));

  await user.keyboard("{Control>}w{/Control}");

  await waitFor(() => expect(tabNames()).toEqual(["me"]));
  expect(frontAddress()).toBe(HOME);
  expect((front().getByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(true);
});

test("a tab's close button closes that tab without leaving the current one", async () => {
  const user = await threeTabs();

  await user.click(screen.getByRole("button", { name: "Close me" }));

  expect(tabNames()).toEqual(["Docs", "C:\\"]);
  expect(frontTab()).toBe(1);
  expect(frontAddress()).toBe("C:\\");
});

test("tab keys work from the address field", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.click(screen.getByLabelText("Address"));

  await newTab(user);

  await waitFor(() => expect(tabNames()).toEqual(["me", "me"]));
});

test("coming back to a tab lists its folder again and watches it", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await user.dblClick(await front().findByText("Docs"));
  await waitFor(() => expect(watched[watched.length - 1]).toBe(`${HOME}\\Docs`));
  outside.push(`${HOME}\\arrived.txt`);

  await user.click(screen.getAllByRole("tab")[0]);

  expect(await front().findByText("arrived.txt")).toBeTruthy();
  await waitFor(() => expect(watched[watched.length - 1]).toBe(HOME));
});

test("a change reported for a folder shown only in a hidden tab lists nothing", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await user.dblClick(await front().findByText("Docs"));
  await waitFor(() => expect(frontAddress()).toBe(`${HOME}\\Docs`));
  const before = listings();

  await emit("folder-changed", HOME);
  await new Promise((r) => setTimeout(r, 50));

  expect(listings()).toBe(before);
});

test("F5 lists only the tab in front", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await front().findByText("Docs");
  const before = listings();

  fireEvent.keyDown(window, { key: "F5" });
  await new Promise((r) => setTimeout(r, 50));

  expect(listings()).toBe(before + 1);
});

test("a search says which tab it is for", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "rep");
  await screen.findByText("report.txt");
  await newTab(user);
  await front().findByText("Docs");

  await user.type(front().getByLabelText("Search"), "re");
  await front().findByText("readme.md");

  expect(new Set(searchTabs).size).toBe(2);
  expect(searchTabs.every((tab) => Number.isInteger(tab))).toBe(true);
});

test("Back to a folder that no longer opens keeps its entry", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  gone.push(HOME);

  await user.click(screen.getByRole("button", { name: "Back" }));

  await screen.findByRole("alert");
  expect((screen.getByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(false);
  expect(screen.getByText("This folder is empty")).toBeTruthy();

  gone.length = 0;
  await user.click(screen.getByRole("button", { name: "Back" }));
  await waitFor(() => expect(address()).toBe(HOME));
  expect((screen.getByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(true);
});

test("closing a tab while its folder is still loading leaves the others alone", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  let arrive = () => {};
  slow[`${HOME}\\Docs`] = new Promise((resolve) => (arrive = resolve));
  await user.dblClick(await front().findByText("Docs"));

  await user.keyboard("{Control>}w{/Control}");
  arrive();
  await new Promise((r) => setTimeout(r, 50));

  expect(tabNames()).toEqual(["me"]);
  expect(frontAddress()).toBe(HOME);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("Back clicked twice before the first folder arrives goes back two folders", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.click(screen.getByRole("button", { name: "Up" }));
  await waitFor(() => expect(address()).toBe("C:\\Users"));
  await user.click(screen.getByRole("button", { name: "Up" }));
  await waitFor(() => expect(address()).toBe("C:\\"));
  let arrive = () => {};
  slow["C:\\Users"] = new Promise((resolve) => (arrive = resolve));

  await user.click(screen.getByRole("button", { name: "Back" }));
  await user.click(screen.getByRole("button", { name: "Back" }));
  arrive();

  await waitFor(() => expect(address()).toBe(HOME));
  expect((screen.getByRole("button", { name: "Back" }) as HTMLButtonElement).disabled).toBe(true);
});

test("closing a tab stops the search still running for it", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await front().findByText("Docs");
  let answer = () => {};
  slow.zzz = new Promise((resolve) => (answer = resolve));
  await user.type(front().getByLabelText("Search"), "zzz");
  await waitFor(() => expect(queries).toContain("zzz"));
  const tab = searchTabs[queries.indexOf("zzz")];

  await user.keyboard("{Control>}w{/Control}");

  // An empty search for the same tab makes the core drop its walk.
  await waitFor(() => expect(queries[queries.length - 1]).toBe(""));
  expect(searchTabs[searchTabs.length - 1]).toBe(tab);
  answer();
});

test("a folder opening in a hidden tab does not take the watch", async () => {
  const user = start();
  await screen.findByText("Docs");
  let arrive = () => {};
  slow[`${HOME}\\Docs`] = new Promise((resolve) => (arrive = resolve));
  await user.dblClick(screen.getByText("Docs"));
  await newTab(user);
  await waitFor(() => expect(watched).toEqual([HOME, HOME]));

  arrive();

  await waitFor(() => expect(tabNames()).toEqual(["Docs", "me"]));
  expect(watched).toEqual([HOME, HOME]);
});

test("Back after a Back that was given up on returns to the folder just left", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.click(screen.getByRole("button", { name: "Up" }));
  await waitFor(() => expect(address()).toBe("C:\\Users"));
  await user.click(screen.getByRole("button", { name: "Up" }));
  await waitFor(() => expect(address()).toBe("C:\\"));
  // A folder that never answers, as a dead share would not.
  slow["C:\\Users"] = new Promise(() => {});
  await user.click(screen.getByRole("button", { name: "Back" }));
  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), `${HOME}\\Docs{Enter}`);
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));

  await user.click(screen.getByRole("button", { name: "Back" }));

  await waitFor(() => expect(address()).toBe("C:\\"));
});

// Panes. Each has its own tabs; these look inside one pane at a time.
type Side = "Left" | "Right";
const pane = (side: Side) => within(screen.getByRole("group", { name: `${side} pane` }));
const rightPane = () => screen.queryByRole("group", { name: "Right pane" });
const paneTabs = (side: Side) => pane(side).getAllByRole("tab").map((tab) => tab.textContent);
const paneFront = (side: Side) => within(pane(side).getByRole("tabpanel"));
const paneList = (side: Side) => paneFront(side).getByLabelText("Files");
const paneAddress = (side: Side) => (paneFront(side).getByLabelText("Address") as HTMLInputElement).value;
const splitKey = (user: ReturnType<typeof start>) => user.keyboard("{Control>}{Shift>}s{/Shift}{/Control}");
const sendKey = (user: ReturnType<typeof start>, key: "c" | "x") =>
  user.keyboard(`{Control>}{Shift>}${key}{/Shift}{/Control}`);

// Two panes: the home folder on the left, Docs on the right with the keyboard.
async function twoPanes() {
  const user = start();
  await screen.findByText("Docs");
  await splitKey(user);
  await user.dblClick(await paneFront("Right").findByText("Docs"));
  await waitFor(() => expect(paneAddress("Right")).toBe(`${HOME}\\Docs`));
  return user;
}

test("starts with one pane", async () => {
  start();
  await screen.findByText("Docs");

  expect(screen.getAllByRole("tablist")).toHaveLength(1);
  expect(rightPane()).toBeNull();
});

test("Ctrl+Shift+S opens a second pane on the current folder and gives it the keyboard", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));

  await splitKey(user);

  await waitFor(() => expect(paneTabs("Right")).toEqual(["Docs"]));
  expect(paneTabs("Left")).toEqual(["Docs"]);
  expect(document.activeElement).toBe(paneList("Right"));
});

test("Ctrl+Shift+S again closes the second pane and the keyboard returns to the first", async () => {
  const user = await twoPanes();

  await splitKey(user);

  expect(rightPane()).toBeNull();
  expect(tabNames()).toEqual(["me"]);
  expect(document.activeElement).toBe(paneList("Left"));
  await waitFor(() => expect(unwatched).toEqual([1]));
});

test("the Split button opens and closes the second pane", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.click(screen.getByRole("button", { name: "Split" }));
  await waitFor(() => expect(paneTabs("Right")).toEqual(["me"]));

  await user.click(screen.getByRole("button", { name: "Split" }));
  expect(rightPane()).toBeNull();
});

test("each pane has its own tabs", async () => {
  const user = await twoPanes();

  await newTab(user);

  await waitFor(() => expect(paneTabs("Right")).toEqual(["Docs", "Docs"]));
  expect(paneTabs("Left")).toEqual(["me"]);
  const selected = () =>
    pane("Right")
      .getAllByRole("tab")
      .findIndex((tab) => tab.getAttribute("aria-selected") === "true");
  expect(selected()).toBe(1);

  await user.keyboard("{Control>}{Tab}{/Control}");

  expect(selected()).toBe(0);
  expect(paneTabs("Left")).toEqual(["me"]);
  expect(document.activeElement).toBe(paneList("Right"));
});

test("Tab moves the keyboard to the other pane and back", async () => {
  const user = await twoPanes();
  expect(document.activeElement).toBe(paneList("Right"));

  await user.keyboard("{Tab}");
  expect(document.activeElement).toBe(paneList("Left"));

  await user.keyboard("{Tab}");
  expect(document.activeElement).toBe(paneList("Right"));

  await user.keyboard("{Shift>}{Tab}{/Shift}");
  expect(document.activeElement).toBe(paneList("Left"));
});

test("with one pane Tab is left alone", async () => {
  start();
  await screen.findByText("Docs");

  // True: nothing took the key, so the keyboard moves on as usual.
  expect(fireEvent.keyDown(screen.getByLabelText("Files"), { key: "Tab" })).toBe(true);
});

test("clicking in a pane makes it the active one", async () => {
  const user = await twoPanes();

  await user.click(paneList("Left"));
  await newTab(user);

  await waitFor(() => expect(paneTabs("Left")).toEqual(["me", "me"]));
  expect(paneTabs("Right")).toEqual(["Docs"]);
});

test("closing the last tab of the second pane closes the pane", async () => {
  const user = await twoPanes();

  await user.keyboard("{Control>}w{/Control}");

  expect(rightPane()).toBeNull();
  expect(tabNames()).toEqual(["me"]);
  expect(document.activeElement).toBe(paneList("Left"));
});

test("closing the last tab of the first pane leaves a fresh tab there while the second pane stays", async () => {
  const user = await twoPanes();
  await user.click(pane("Left").getByRole("button", { name: "Up" }));
  await waitFor(() => expect(paneTabs("Left")).toEqual(["Users"]));

  await user.keyboard("{Control>}w{/Control}");

  await waitFor(() => expect(paneTabs("Left")).toEqual(["me"]));
  expect(paneTabs("Right")).toEqual(["Docs"]);
});

test("each pane's folder is watched under its own number", async () => {
  await twoPanes();

  await waitFor(() =>
    expect(watched.map((path, at) => [watchedPanes[at], path])).toEqual([
      [0, HOME],
      [1, HOME],
      [1, `${HOME}\\Docs`],
    ]),
  );
});

test("a change in the folder of the pane without the keyboard is listed there", async () => {
  const user = await twoPanes();
  await user.keyboard("{Tab}");
  expect(document.activeElement).toBe(paneList("Left"));

  outside.push(`${HOME}\\Docs\\arrived.txt`);
  await emit("folder-changed", `${HOME}\\Docs`);

  await paneFront("Right").findByText("arrived.txt");
  expect(paneFront("Left").queryByText("arrived.txt")).toBeNull();
});

test("Ctrl+Shift+C copies the selected entries into the other pane's folder", async () => {
  const user = await twoPanes();
  await user.click(paneFront("Left").getByText("notes.txt"));
  const before = listings();

  await sendKey(user, "c");

  await waitFor(() => expect(sent).toEqual([[[`${HOME}\\notes.txt`], `${HOME}\\Docs`, false]]));
  // The source lists again.
  await waitFor(() => expect(listings()).toBeGreaterThan(before));
  expect(calls[calls.length - 1]).toEqual(["list_dir", HOME]);
});

test("Ctrl+Shift+X moves the selected entries into the other pane's folder", async () => {
  const user = await twoPanes();
  await user.click(paneFront("Left").getByText("notes.txt"));

  await sendKey(user, "x");

  await waitFor(() => expect(sent).toEqual([[[`${HOME}\\notes.txt`], `${HOME}\\Docs`, true]]));
  await waitFor(() => expect(paneFront("Left").queryByText("notes.txt")).toBeNull());
});

test("with one pane Ctrl+Shift+C and Ctrl+Shift+X do nothing", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await sendKey(user, "c");
  await sendKey(user, "x");
  await new Promise((r) => setTimeout(r));

  expect(sent).toEqual([]);
});

test("a copy to the other pane that fails shows why", async () => {
  const user = await twoPanes();
  sendFails = "Access is denied.";
  await user.click(paneFront("Left").getByText("notes.txt"));

  await sendKey(user, "c");

  expect((await paneFront("Left").findByRole("alert")).textContent).toBe("Access is denied.");
  expect(paneFront("Right").queryByRole("alert")).toBeNull();
});

test("Ctrl+Shift+C while another operation is running in that tab does nothing", async () => {
  const user = await twoPanes();
  let finish = () => {};
  slow.delete = new Promise((resolve) => (finish = resolve));
  await user.click(paneFront("Left").getByText("notes.txt"));
  await user.keyboard("{Delete}");

  await sendKey(user, "c");
  finish();

  await waitFor(() => expect(paneFront("Left").queryByText("notes.txt")).toBeNull());
  expect(sent).toEqual([]);
});

test("Ctrl+Shift+C sends search hits too", async () => {
  const user = await twoPanes();
  await user.type(paneFront("Left").getByLabelText("Search"), "tri");
  await user.click(await paneFront("Left").findByText("tri-b.txt"));

  await sendKey(user, "c");

  await waitFor(() => expect(sent).toEqual([[[`${HOME}\\tri-b.txt`], `${HOME}\\Docs`, false]]));
});

test("Ctrl+Shift+C in a text field is left to the field", async () => {
  const user = await twoPanes();
  await user.click(paneFront("Left").getByText("notes.txt"));
  await user.click(paneFront("Left").getByLabelText("Address"));

  await sendKey(user, "c");
  await new Promise((r) => setTimeout(r));

  expect(sent).toEqual([]);
});

test("after the second pane is closed Ctrl+Shift+C does nothing", async () => {
  const user = await twoPanes();
  await splitKey(user);
  expect(rightPane()).toBeNull();
  await user.click(screen.getByText("notes.txt"));

  await sendKey(user, "c");
  await new Promise((r) => setTimeout(r));

  expect(sent).toEqual([]);
});

// The session: tabs and panes saved as they change, and brought back at start.
const lastSaved = () => savedSessions[savedSessions.length - 1];
const byName = { by: "name", down: false };
// One pane's session; every tab in details and by name unless told otherwise.
const onePane = (
  tabs: unknown[],
  front = 0,
  views: unknown[] = tabs.map(() => "details"),
  orders: unknown[] = tabs.map(() => byName),
) => ({
  split: false,
  active: 0,
  hidden: false,
  preview: false,
  panes: [{ tabs, views, orders, front }],
});

test("with no session the app starts on the home folder", async () => {
  let answer = () => {};
  slow.session = new Promise((resolve) => (answer = resolve));
  start();
  await new Promise((r) => setTimeout(r));
  // Nothing is shown before the session is known.
  expect(screen.queryAllByRole("tab")).toHaveLength(0);

  answer();

  await screen.findByText("Docs");
  expect(tabNames()).toEqual(["me"]);
});

test("the tabs of the last session come back with the same one in front", async () => {
  session = onePane([HOME, `${HOME}\\Docs`, "C:\\"], 1);
  start();

  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs", "C:\\"]));
  expect(frontTab()).toBe(1);
  expect(frontAddress()).toBe(`${HOME}\\Docs`);
});

test("two panes come back, each with its tabs, and the same pane active", async () => {
  session = {
    split: true,
    active: 1,
    panes: [
      { tabs: [HOME], front: 0 },
      { tabs: [`${HOME}\\Docs`, "C:\\Users"], front: 1 },
    ],
  };
  const user = start();

  await waitFor(() => expect(paneTabs("Right")).toEqual(["Docs", "Users"]));
  expect(paneTabs("Left")).toEqual(["me"]);
  expect(paneAddress("Right")).toBe("C:\\Users");

  await newTab(user);

  await waitFor(() => expect(paneTabs("Right")).toEqual(["Docs", "Users", "Users"]));
  expect(paneTabs("Left")).toEqual(["me"]);
});

test("a folder that is gone opens its nearest folder that still exists", async () => {
  session = onePane([`${HOME}\\Docs\\old\\deeper`]);
  start();

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a path of which nothing exists opens the home folder", async () => {
  session = onePane(["Z:\\nothing\\here"]);
  start();

  await waitFor(() => expect(address()).toBe(HOME));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a session that cannot be loaded starts on the home folder", async () => {
  sessionFails = "Access is denied.";
  start();

  await screen.findByText("Docs");
  expect(tabNames()).toEqual(["me"]);
});

test("a session that makes no sense is put right", async () => {
  session = {
    split: true,
    active: 1,
    panes: [
      { tabs: [HOME, 5, `${HOME}\\Docs`], front: 7 },
      { tabs: [], front: 0 },
    ],
  };
  start();

  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs"]));
  expect(frontTab()).toBe(0);
  expect(rightPane()).toBeNull();
});

test("opening a folder saves the session", async () => {
  const user = start();

  await user.dblClick(await screen.findByText("Docs"));

  await waitFor(() => expect(lastSaved()).toEqual(onePane([`${HOME}\\Docs`])));
});

test("opening, switching and closing tabs save the session", async () => {
  const user = start();
  await screen.findByText("Docs");

  await newTab(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME, HOME], 1)));

  await user.click(screen.getAllByRole("tab")[0]);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME, HOME], 0)));

  await user.keyboard("{Control>}w{/Control}");
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME])));
});

test("splitting and closing the second pane save the session", async () => {
  const user = start();
  await screen.findByText("Docs");

  await splitKey(user);
  await waitFor(() =>
    expect(lastSaved()).toEqual({
      split: true,
      active: 1,
      hidden: false,
      preview: false,
      panes: [
        { tabs: [HOME], views: ["details"], orders: [byName], front: 0 },
        { tabs: [HOME], views: ["details"], orders: [byName], front: 0 },
      ],
    }),
  );

  await splitKey(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME])));
});

test("a tab still opening is saved as the folder it is opening", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  // The new tab's folder never answers, as a dead share would not.
  slow[`${HOME}\\Docs`] = new Promise(() => {});

  await newTab(user);

  await waitFor(() => expect(lastSaved()).toEqual(onePane([`${HOME}\\Docs`, `${HOME}\\Docs`], 1)));
});

test("the session as loaded is not saved again until something changes", async () => {
  session = onePane([HOME, `${HOME}\\Docs`], 1);
  const user = start();
  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs"]));
  await new Promise((r) => setTimeout(r, 50));
  expect(savedSessions).toEqual([]);

  await user.click(screen.getAllByRole("tab")[0]);

  await waitFor(() => expect(savedSessions).toEqual([onePane([HOME, `${HOME}\\Docs`], 0)]));
});

// Whether the tab in front shows a grid.
const asGrid = () => filesList().classList.contains("grid");

test("switching a tab's view saves it with the session", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME, HOME], 1)));

  await gridKey(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME, HOME], 1, ["details", "grid"])));

  await detailsKey(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME, HOME], 1)));
});

test("tabs come back in the view they were in", async () => {
  session = onePane([HOME, `${HOME}\\Docs`], 1, ["details", "grid"]);
  const user = start();

  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs"]));
  await waitFor(() => expect(asGrid()).toBe(true));
  expect(pressed("Grid")).toBe("true");
  // Loaded, not changed: nothing to save.
  await new Promise((r) => setTimeout(r, 50));
  expect(savedSessions).toEqual([]);

  await user.click(screen.getAllByRole("tab")[0]);
  await waitFor(() => expect(frontAddress()).toBe(HOME));
  expect(asGrid()).toBe(false);
  expect(pressed("Details")).toBe("true");
});

test("two panes come back each with its tabs' views", async () => {
  session = {
    split: true,
    active: 0,
    panes: [
      { tabs: [HOME], views: ["grid"], front: 0 },
      { tabs: [`${HOME}\\Docs`], views: ["details"], front: 0 },
    ],
  };
  start();

  await waitFor(() => expect(paneTabs("Right")).toEqual(["Docs"]));
  await waitFor(() => expect(paneList("Left").classList.contains("grid")).toBe(true));
  expect(paneList("Right").classList.contains("grid")).toBe(false);
});

test("a session saved before views opens every tab as details", async () => {
  // As the core answers for such a file: no views.
  session = { split: false, active: 0, panes: [{ tabs: [HOME, `${HOME}\\Docs`], views: null, front: 1 }] };
  const user = start();

  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs"]));
  expect(asGrid()).toBe(false);
  // Its file is left as it is until something changes.
  await new Promise((r) => setTimeout(r, 50));
  expect(savedSessions).toEqual([]);
  await user.click(screen.getAllByRole("tab")[0]);
  await waitFor(() => expect(frontAddress()).toBe(HOME));
  expect(asGrid()).toBe(false);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a view the app does not know opens as details, and the tabs keep their own views", async () => {
  // The second tab is no folder and is dropped; its view goes with it.
  session = onePane([HOME, 5, `${HOME}\\Docs`, "C:\\Users"], 0, ["sideways", "details", "grid", 7]);
  const user = start();

  await waitFor(() => expect(tabNames()).toEqual(["me", "Docs", "Users"]));
  expect(asGrid()).toBe(false);
  await user.click(screen.getAllByRole("tab")[1]);
  await waitFor(() => expect(frontAddress()).toBe(`${HOME}\\Docs`));
  expect(asGrid()).toBe(true);
  await user.click(screen.getAllByRole("tab")[2]);
  await waitFor(() => expect(frontAddress()).toBe("C:\\Users"));
  expect(asGrid()).toBe(false);
});

test("a new tab is saved in the view it took from the tab in front", async () => {
  const user = start();
  await screen.findByText("Docs");
  await gridKey(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME], 0, ["grid"])));

  await newTab(user);

  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME, HOME], 1, ["grid", "grid"])));
});

test("no error shows while a folder that is gone is still being looked for", async () => {
  session = onePane([`${HOME}\\Docs\\old`]);
  let answer = () => {};
  // The folder above it takes its time, as a share would.
  slow[`${HOME}\\Docs`] = new Promise((resolve) => (answer = resolve));
  start();
  await waitFor(() => expect(calls).toContainEqual(["list_dir", `${HOME}\\Docs`]));

  expect(screen.queryByRole("alert")).toBeNull();

  answer();
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
});

test("a folder opened while one that is gone is still being looked for stays", async () => {
  session = onePane(["C:\\gone\\deep"]);
  let answer = () => {};
  slow["C:\\gone\\deep"] = new Promise((resolve) => (answer = resolve));
  const user = start();
  await waitFor(() => expect(calls).toContainEqual(["list_dir", "C:\\gone\\deep"]));
  await user.type(screen.getByLabelText("Address"), "C:\\Users{Enter}");
  await waitFor(() => expect(address()).toBe("C:\\Users"));

  answer();
  await new Promise((r) => setTimeout(r, 50));

  expect(address()).toBe("C:\\Users");
});

test("a second pane opened again after a restored one starts afresh", async () => {
  session = {
    split: true,
    active: 1,
    panes: [
      { tabs: [HOME], front: 0 },
      { tabs: [`${HOME}\\Docs`, "C:\\Users"], front: 1 },
    ],
  };
  const user = start();
  await waitFor(() => expect(paneTabs("Right")).toEqual(["Docs", "Users"]));
  // The keyboard is where it was: in the pane that was active.
  expect(document.activeElement).toBe(paneList("Right"));
  await splitKey(user);
  expect(rightPane()).toBeNull();

  await splitKey(user);

  await waitFor(() => expect(paneTabs("Right")).toEqual(["me"]));
});

// The picture in the row of that name, and what it asks the core for.
const icon = (name: string, within = "td") =>
  screen.getByText(name).closest(within)!.querySelector("img.icon") as HTMLImageElement;
const asks = (name: string, within = "td") => {
  const address = new URL(icon(name, within).src);
  return {
    host: address.host,
    path: address.searchParams.get("path"),
    size: address.searchParams.get("size"),
  };
};

test("each row has its icon, a folder by its own path", async () => {
  start();

  await screen.findByText("Docs");

  expect(asks("Docs")).toEqual({ host: "icon.localhost", path: `${HOME}\\Docs`, size: "16" });
  expect(asks("notes.txt").host).toBe("icon.localhost");
  // Decoration: the name beside it says what the row is.
  expect(icon("notes.txt").alt).toBe("");
});

test("files of the same type share one icon address", async () => {
  outside = [`${HOME}\\one.same`, `${HOME}\\TWO.SAME`, `${HOME}\\other.kind`];
  start();

  await screen.findByText("one.same");

  expect(asks("one.same").path).toBe(`${HOME}\\one.same`);
  expect(icon("TWO.SAME").src).toBe(icon("one.same").src);
  expect(icon("other.kind").src).not.toBe(icon("one.same").src);
});

test("a program and a shortcut are asked by their own path", async () => {
  outside = ["a.exe", "b.EXE", "c.lnk", "d.lnk"].map((name) => `${HOME}\\${name}`);
  start();

  await screen.findByText("a.exe");

  for (const name of ["a.exe", "b.EXE", "c.lnk", "d.lnk"]) expect(asks(name).path).toBe(`${HOME}\\${name}`);
});

test("search hits have icons", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "doc");

  await waitFor(() => expect(queries).toContain("doc"));
  await waitFor(() => expect(screen.queryByText("notes.txt")).toBeNull());
  expect(asks("Docs").path).toBe(`${HOME}\\Docs`);
});

test("an icon that fails to load becomes the plain file icon", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  fireEvent.error(icon("notes.txt"));

  expect(icon("notes.txt").src).toMatch(/^data:image\/svg/);
  // The row is as it was: named, selected, and the keys still move from it.
  expect(screen.queryByRole("alert")).toBeNull();
  expect(picked()).toEqual(["notes.txt"]);
  await user.keyboard("{ArrowUp}");
  expect(picked()).toEqual(["Docs"]);
});

test("after a type's icon failed, the next file of that type stands in for it", async () => {
  outside = [`${HOME}\\first.failing`];
  const user = start();
  await screen.findByText("first.failing");
  expect(asks("first.failing").path).toBe(`${HOME}\\first.failing`);

  fireEvent.error(icon("first.failing"));
  outside = [`${HOME}\\first.failing`, `${HOME}\\second.failing`];
  await user.keyboard("{F5}");

  await screen.findByText("second.failing");
  expect(asks("second.failing").path).toBe(`${HOME}\\second.failing`);
  // Its row drawn afresh: the one that failed is not asked for again.
  await user.dblClick(screen.getByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  await user.click(screen.getByRole("button", { name: "Back" }));
  await screen.findByText("first.failing");
  // It shows its type's icon now: the one that works.
  expect(asks("first.failing").path).toBe(`${HOME}\\second.failing`);
  expect(asks("second.failing").path).toBe(`${HOME}\\second.failing`);
});

test("an icon that failed is not asked for again when its row is drawn afresh", async () => {
  outside = [`${HOME}\\broken.exe`];
  const user = start();
  await screen.findByText("broken.exe");
  fireEvent.error(icon("broken.exe"));

  await user.dblClick(screen.getByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  await user.click(screen.getByRole("button", { name: "Back" }));

  await screen.findByText("broken.exe");
  expect(icon("broken.exe").src).toMatch(/^data:image\/svg/);
});

test("a name that is all extension has its own type's icon", async () => {
  outside = [`${HOME}\\LICENSE`, `${HOME}\\.gitignore`];
  start();

  await screen.findByText(".gitignore");

  expect(asks(".gitignore").path).toBe(`${HOME}\\.gitignore`);
});

test("on a scaled display icons are asked at double size", async () => {
  const ratio = window.devicePixelRatio;
  window.devicePixelRatio = 2;
  try {
    start();

    await screen.findByText("Docs");

    expect(asks("Docs").size).toBe("32");
    expect(icon("Docs").width).toBe(16);
  } finally {
    window.devicePixelRatio = ratio;
  }
});

// The grid view. These look at the tab in front.
const gridKey = (user: ReturnType<typeof start>) => user.keyboard("{Control>}2{/Control}");
const detailsKey = (user: ReturnType<typeof start>) => user.keyboard("{Control>}1{/Control}");
const cells = () => [...screen.getByRole("tabpanel").querySelectorAll(".cell")];
const cellName = (cell: Element) => cell.querySelector("input")?.value ?? cell.querySelector(".name")!.textContent;
const cellNames = () => cells().map(cellName);
const gridPicked = () => cells().filter((cell) => cell.classList.contains("selected")).map(cellName);
const cell = (name: string) => cells().find((one) => cellName(one) === name)!;
const filesList = () => front().getByLabelText("Files");
const pressed = (name: string) => front().getByRole("button", { name }).getAttribute("aria-pressed");
const LETTERS = ["a", "b", "c", "d", "e", "f", "g", "h"];
const TEN = [...LETTERS.map((letter) => `${letter}.g`), "Docs", "notes.txt"];

// The test page lays nothing out: the list is told its size, four cells wide
// and six rows high.
const fourAcross = () => {
  Object.defineProperty(HTMLElement.prototype, "clientWidth", { configurable: true, get: () => 480 });
  Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get: () => 888 });
};
afterEach(() => {
  Reflect.deleteProperty(HTMLElement.prototype, "clientWidth");
  Reflect.deleteProperty(HTMLElement.prototype, "clientHeight");
});

// The home folder as a grid: eight files ahead of Docs and notes.txt, so two
// rows of four and a row of two. The first cell is selected.
async function grid() {
  outside = LETTERS.map((letter) => `${HOME}\\${letter}.g`);
  fourAcross();
  const user = start();
  await screen.findByText("Docs");
  await gridKey(user);
  await waitFor(() => expect(cellNames()).toEqual(TEN));
  return user;
}

test("Ctrl+2 shows the same entries as a grid, the same ones selected, the keyboard in the list", async () => {
  outside = LETTERS.map((letter) => `${HOME}\\${letter}.g`);
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await gridKey(user);

  await waitFor(() => expect(cellNames()).toEqual(TEN));
  expect(gridPicked()).toEqual(["notes.txt"]);
  expect(document.querySelector("table")).toBeNull();
  expect(document.activeElement).toBe(filesList());
});

test("Ctrl+1 goes back to details", async () => {
  const user = await grid();
  await user.click(cell("c.g"));

  await detailsKey(user);

  await waitFor(() => expect(document.querySelector("table")).not.toBeNull());
  expect(cells()).toEqual([]);
  // The table starts at the selected row, and draws it a moment later.
  await waitFor(() => expect(picked()).toEqual(["c.g"]));
  expect(document.activeElement).toBe(filesList());
});

test("the view keys are the digit keys, whatever the keyboard prints on them", async () => {
  start();
  await screen.findByText("Docs");

  // A French keyboard: the key for 2 gives é, and digits only with Shift.
  fireEvent.keyDown(window, { key: "é", code: "Digit2", ctrlKey: true });
  await waitFor(() => expect(cellNames()).toEqual(["Docs", "notes.txt"]));

  fireEvent.keyDown(window, { key: "&", code: "Digit1", ctrlKey: true });
  await waitFor(() => expect(document.querySelector("table")).not.toBeNull());

  fireEvent.keyDown(window, { key: '"', code: "Digit3", ctrlKey: true });
  await waitFor(() => expect(document.querySelector(".files.columns")).not.toBeNull());
});

test("the view buttons switch the view and show which is on", async () => {
  const user = start();
  await screen.findByText("Docs");
  expect([pressed("Details"), pressed("Grid")]).toEqual(["true", "false"]);

  await user.click(front().getByRole("button", { name: "Grid" }));

  await waitFor(() => expect(cellNames()).toEqual(["Docs", "notes.txt"]));
  expect([pressed("Details"), pressed("Grid")]).toEqual(["false", "true"]);
  expect(document.activeElement).toBe(filesList());

  await user.click(front().getByRole("button", { name: "Details" }));

  await waitFor(() => expect(document.querySelector("table")).not.toBeNull());
  expect([pressed("Details"), pressed("Grid")]).toEqual(["true", "false"]);

  await user.click(front().getByRole("button", { name: "Columns" }));

  await waitFor(() => expect(document.querySelector(".files.columns")).not.toBeNull());
  expect([pressed("Details"), pressed("Grid"), pressed("Columns")]).toEqual(["false", "false", "true"]);
  expect(document.activeElement).toBe(filesList());
});

test("in the grid Right and Left move one cell, Right at a row's end goes to the next row", async () => {
  const user = await grid();
  expect(gridPicked()).toEqual(["a.g"]);

  await user.keyboard("{ArrowRight}");
  expect(gridPicked()).toEqual(["b.g"]);
  await user.keyboard("{ArrowRight}{ArrowRight}");
  expect(gridPicked()).toEqual(["d.g"]);
  await user.keyboard("{ArrowRight}");
  expect(gridPicked()).toEqual(["e.g"]);
  await user.keyboard("{ArrowLeft}");
  expect(gridPicked()).toEqual(["d.g"]);
  // Nowhere to go before the first cell, or after the last.
  await user.click(cell("a.g"));
  await user.keyboard("{ArrowLeft}");
  expect(gridPicked()).toEqual(["a.g"]);
  await user.click(cell("notes.txt"));
  await user.keyboard("{ArrowRight}");
  expect(gridPicked()).toEqual(["notes.txt"]);
});

test("in the grid Down and Up move one row, and stay put where there is no row", async () => {
  const user = await grid();

  await user.keyboard("{ArrowDown}");
  expect(gridPicked()).toEqual(["e.g"]);
  await user.keyboard("{ArrowDown}");
  expect(gridPicked()).toEqual(["Docs"]);
  await user.keyboard("{ArrowDown}");
  expect(gridPicked()).toEqual(["Docs"]);
  await user.keyboard("{ArrowUp}{ArrowUp}");
  expect(gridPicked()).toEqual(["a.g"]);
  await user.keyboard("{ArrowUp}");
  expect(gridPicked()).toEqual(["a.g"]);
  // The last row is short: under h there is no cell, so the last one it is.
  await user.click(cell("h.g"));
  await user.keyboard("{ArrowDown}");
  expect(gridPicked()).toEqual(["notes.txt"]);
});

test("in the grid Shift with an arrow extends the selection", async () => {
  const user = await grid();
  await user.click(cell("c.g"));

  await user.keyboard("{Shift>}{ArrowRight}{ArrowRight}{/Shift}");
  expect(gridPicked()).toEqual(["c.g", "d.g", "e.g"]);
  await user.keyboard("{Shift>}{ArrowDown}{/Shift}");
  expect(gridPicked()).toEqual(["c.g", "d.g", "e.g", "f.g", "g.g", "h.g", "Docs"]);
});

test("in the grid a cell is opened by double-click and by Enter", async () => {
  const user = await grid();
  await user.click(cell("notes.txt"));

  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));

  await user.dblClick(cell("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
});

test("in the grid F2 renames in place", async () => {
  const user = await grid();
  await user.click(cell("notes.txt"));

  await user.keyboard("{F2}");
  expect(cell("notes.txt").querySelector("input")).toBe(field());
  await user.clear(field());
  await user.keyboard("todo.txt{Enter}");

  await waitFor(() => expect(cellNames()).toContain("todo.txt"));
  expect(calls).toContainEqual(["rename", [`${HOME}\\notes.txt`, "todo.txt"]]);
  await waitFor(() => expect(gridPicked()).toEqual(["todo.txt"]));
  expect(document.activeElement).toBe(filesList());
});

test("in the grid Delete removes the selected cells", async () => {
  const user = await grid();
  await user.click(cell("Docs"));
  await clickWith(user, "Control", "notes.txt");

  await user.keyboard("{Delete}");

  await waitFor(() => expect(cellNames()).toEqual(TEN.slice(0, 8)));
  expect(calls).toContainEqual(["delete", [`${HOME}\\Docs`, `${HOME}\\notes.txt`]]);
});

test("in the grid Ctrl+C copies the selected cells", async () => {
  const user = await grid();
  await user.click(cell("a.g"));
  await clickWith(user, "Control", "c.g");

  await user.keyboard("{Control>}c{/Control}");

  await waitFor(() => expect(calls).toContainEqual(["copy", [[`${HOME}\\a.g`, `${HOME}\\c.g`], false]]));
});

test("in the grid Ctrl+Shift+C sends the selected cell to the other pane", async () => {
  const user = await twoPanes();
  await user.click(paneList("Left"));
  await gridKey(user);
  await waitFor(() => expect(paneFront("Left").getByLabelText("Files").querySelectorAll(".cell")).toHaveLength(2));
  await user.click(paneFront("Left").getByText("notes.txt"));

  await sendKey(user, "c");

  await waitFor(() => expect(sent).toEqual([[[`${HOME}\\notes.txt`], `${HOME}\\Docs`, false]]));
  // The other pane keeps its own view.
  expect(paneFront("Right").getByLabelText("Files").classList.contains("grid")).toBe(false);
});

test("a tab stays a grid when it opens another folder", async () => {
  const user = await grid();

  await user.dblClick(cell("Docs"));

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(filesList().classList.contains("grid")).toBe(true);
  expect(pressed("Grid")).toBe("true");
});

test("another tab keeps its own view", async () => {
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await waitFor(() => expect(tabNames()).toEqual(["me", "me"]));

  await gridKey(user);
  await waitFor(() => expect(cellNames()).toEqual(["Docs", "notes.txt"]));
  await user.click(screen.getAllByRole("tab")[0]);

  await waitFor(() => expect(frontTab()).toBe(0));
  expect(filesList().classList.contains("grid")).toBe(false);
  expect(front().getByText("notes.txt").closest("td")).not.toBeNull();
  await user.click(screen.getAllByRole("tab")[1]);
  await waitFor(() => expect(filesList().classList.contains("grid")).toBe(true));
});

test("a new tab opened from a grid tab starts as a grid", async () => {
  const user = await grid();

  await newTab(user);

  await waitFor(() => expect(frontTab()).toBe(1));
  await waitFor(() => expect(cellNames()).toEqual(TEN));
  expect(pressed("Grid")).toBe("true");
});

test("search hits show in the grid", async () => {
  const user = await grid();

  await user.type(front().getByLabelText("Search"), "tri");

  await waitFor(() => expect(cellNames()).toEqual(["tri-a.txt", "tri-b.txt", "tri-c.txt"]));
  // Where each hit is: said on hover, the cell has no room for it.
  expect(cell("tri-b.txt").getAttribute("title")).toBe(`${HOME}\\tri-b.txt`);
  expect(asks("tri-a.txt", ".cell").host).toBe("icon.localhost");
});

test("a folder of 100,000 files in the grid has only the cells in view in the page", async () => {
  const BIG = "C:\\big";
  disk[BIG] = {
    path: BIG,
    parent: "C:\\",
    entries: Array.from({ length: 100_000 }, (_, at) => file(`f${at}.big`, `${BIG}\\f${at}.big`)),
  };
  try {
    const user = await grid();

    await user.clear(front().getByLabelText("Address"));
    await user.type(front().getByLabelText("Address"), "C:\\big{Enter}");

    await waitFor(() => expect(cellNames()[0]).toBe("f0.big"));
    expect(cells().length).toBeLessThan(100);
    // Six rows fit: the seventh is scrolled to, by one row and no more.
    await user.click(cell("f0.big"));
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}");
    expect(filesList().scrollTop).toBe(0);
    await user.keyboard("{ArrowDown}");
    expect(filesList().scrollTop).toBe(148);
    await user.keyboard("{ArrowUp}{ArrowUp}{ArrowUp}{ArrowUp}{ArrowUp}{ArrowUp}");
    expect(filesList().scrollTop).toBe(0);
  } finally {
    delete disk[BIG];
  }
});

test("grid icons are asked at 96 pixels, 192 on a scaled display", async () => {
  await grid();
  expect(asks("Docs", ".cell")).toEqual({ host: "icon.localhost", path: `${HOME}\\Docs`, size: "96" });
  expect(icon("Docs", ".cell").width).toBe(96);
  cleanup();

  const ratio = window.devicePixelRatio;
  window.devicePixelRatio = 2;
  try {
    await grid();
    expect(asks("Docs", ".cell").size).toBe("192");
    expect(icon("Docs", ".cell").width).toBe(96);
  } finally {
    window.devicePixelRatio = ratio;
  }
});

// Thumbnails. What a picture asks the core for.
const pictureAsks = (name: string, within = ".cell") => {
  const asked = new URL(icon(name, within).src).searchParams;
  return { path: asked.get("path"), size: asked.get("size"), thumb: asked.get("thumb"), v: asked.get("v") };
};
// Longer than a cell waits before it asks for its thumbnail.
const pause = () => new Promise((done) => setTimeout(done, 300));

// The home folder as a grid, with these files ahead of Docs and notes.txt.
async function gridWith(...names: string[]) {
  outside = names.map((name) => `${HOME}\\${name}`);
  fourAcross();
  const user = start();
  await screen.findByText("Docs");
  await gridKey(user);
  await waitFor(() => expect(cellNames()).toEqual([...names, "Docs", "notes.txt"]));
  return user;
}

test("in the grid a picture shows its type's icon first, then asks for its thumbnail", async () => {
  const path = `${HOME}\\first.jpg`;
  changed[path] = 1700000000000;

  // Each picture its cell shows, in turn: however long the test page takes.
  const shown: (string | null)[][] = [];
  const watcher = new MutationObserver(() => {
    const img = [...document.querySelectorAll(".cell")].find((one) => cellName(one) === "first.jpg")?.querySelector("img");
    if (!img) return;
    const asked = new URL(img.src).searchParams;
    const now = [asked.get("size"), asked.get("thumb"), asked.get("v")];
    if (String(shown[shown.length - 1]) !== String(now)) shown.push(now);
  });
  watcher.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["src"] });

  await gridWith("first.jpg");

  await waitFor(() => expect(pictureAsks("first.jpg")).toEqual({ path, size: "96", thumb: "1", v: "1700000000000" }));
  watcher.disconnect();
  // First the icon its type shares, whichever file of the type stands for it.
  expect(shown).toEqual([
    ["96", null, null],
    ["96", "1", "1700000000000"],
  ]);
  expect(icon("first.jpg", ".cell").width).toBe(96);
  expect(new URL(icon("first.jpg", ".cell").src).host).toBe("icon.localhost");
});

test("a file of a type without thumbnails keeps sharing its type's icon", async () => {
  await gridWith("seen.png", "words.txt");

  await waitFor(() => expect(pictureAsks("seen.png").thumb).toBe("1"));
  await pause();

  expect(pictureAsks("words.txt").thumb).toBeNull();
  expect(icon("notes.txt", ".cell").src).toBe(icon("words.txt", ".cell").src);
});

test("a folder keeps its folder icon in the grid", async () => {
  made = [`${HOME}\\Trip.jpg`];
  outside = [`${HOME}\\beside.jpg`];
  fourAcross();
  const user = start();
  await screen.findByText("Docs");
  await gridKey(user);
  await waitFor(() => expect(cellNames()).toContain("Trip.jpg"));
  await waitFor(() => expect(pictureAsks("beside.jpg").thumb).toBe("1"));
  await pause();

  expect(pictureAsks("Trip.jpg")).toEqual({ path: `${HOME}\\Trip.jpg`, size: "96", thumb: null, v: null });
});

test("a thumbnail that fails goes back to the icon and is not asked for again", async () => {
  const user = await gridWith("torn.jpg");
  await waitFor(() => expect(pictureAsks("torn.jpg").thumb).toBe("1"));

  fireEvent.error(icon("torn.jpg", ".cell"));

  // Its icon, not the blank sheet: the icon did not fail.
  expect(pictureAsks("torn.jpg")).toMatchObject({ size: "96", thumb: null });
  expect(new URL(icon("torn.jpg", ".cell").src).host).toBe("icon.localhost");
  expect(screen.queryByRole("alert")).toBeNull();
  // Its cell drawn afresh.
  await user.dblClick(cell("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  await user.click(screen.getByRole("button", { name: "Back" }));
  await waitFor(() => expect(cellNames()).toContain("torn.jpg"));
  await pause();
  expect(pictureAsks("torn.jpg").thumb).toBeNull();
});

test("a picture changed on disk asks for a new thumbnail when the folder lists again", async () => {
  const path = `${HOME}\\redone.jpg`;
  changed[path] = 1000;
  await gridWith("redone.jpg");
  await waitFor(() => expect(pictureAsks("redone.jpg").v).toBe("1000"));
  const before = icon("redone.jpg", ".cell").src;

  changed[path] = 2000;
  await emit("folder-changed", HOME);

  await waitFor(() => expect(pictureAsks("redone.jpg").v).toBe("2000"));
  expect(icon("redone.jpg", ".cell").src).not.toBe(before);
  expect(pictureAsks("redone.jpg").thumb).toBe("1");
});

test("the details view asks for no thumbnails", async () => {
  outside = [`${HOME}\\listed.jpg`];
  start();
  await screen.findByText("listed.jpg");

  await pause();

  expect(pictureAsks("listed.jpg", "td")).toMatchObject({ size: "16", thumb: null, v: null });
});

test("on a scaled display thumbnails are asked at double size", async () => {
  const ratio = window.devicePixelRatio;
  window.devicePixelRatio = 2;
  try {
    await gridWith("sharp.jpg");

    await waitFor(() => expect(pictureAsks("sharp.jpg").thumb).toBe("1"));
    expect(pictureAsks("sharp.jpg").size).toBe("192");
    expect(icon("sharp.jpg", ".cell").width).toBe(96);
  } finally {
    window.devicePixelRatio = ratio;
  }
});

test("an empty folder says so in the grid", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await screen.findByText("This folder is empty");

  await gridKey(user);

  await waitFor(() => expect(filesList().classList.contains("grid")).toBe(true));
  expect(screen.getByText("This folder is empty")).toBeTruthy();
});

// The columns view. These look at the tab in front.
const columnsKey = (user: ReturnType<typeof start>) => user.keyboard("{Control>}3{/Control}");
const cols = () => [...screen.getByRole("tabpanel").querySelectorAll(".column")];
const rowName = (row: Element) => row.querySelector("input")?.value ?? row.querySelector(".name")!.textContent;
const colRows = (col: Element) => [...col.querySelectorAll(".row")];
// Each column, left to right: the folder it shows and the names in it.
const shownCols = () => cols().map((col) => [col.getAttribute("aria-label"), colRows(col).map(rowName)]);
const colOf = (folder: string) => cols().find((col) => col.getAttribute("aria-label") === folder);
// The column with the keyboard: the tab's folder.
const own = () => screen.getByRole("tabpanel").querySelector(".column.own")!;
const colPicked = () => colRows(own()).filter((row) => row.classList.contains("selected")).map(rowName);
const onWay = (folder: string) => colOf(folder)?.querySelector(".row.on-way .name")?.textContent;
const colRow = (folder: string, name: string) => colRows(colOf(folder)!).find((row) => rowName(row) === name)!;
// Longer than the pause before a selected folder's contents are asked for.
const stopped = () => new Promise((done) => setTimeout(done, 350));

// The home folder in columns. Docs, its first entry, is selected.
async function columns() {
  const user = start();
  await screen.findByText("Docs");
  await columnsKey(user);
  await waitFor(() => expect(colOf(HOME)).toBeDefined());
  return user;
}

test("Ctrl+3 shows the folder as a column, the same entries selected, the keyboard in the list", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  await columnsKey(user);

  await waitFor(() => expect(colOf(HOME)).toBeDefined());
  // The column starts at the selected entry.
  await waitFor(() => expect(colPicked()).toEqual(["notes.txt"]));
  expect(own()).toBe(colOf(HOME));
  expect(document.querySelector("table")).toBeNull();
  expect(document.activeElement).toBe(filesList());
  expect(pressed("Columns")).toBe("true");
  expect(address()).toBe(HOME);

  await detailsKey(user);
  await waitFor(() => expect(document.querySelector("table")).not.toBeNull());
  expect(cols()).toEqual([]);
  await waitFor(() => expect(picked()).toEqual(["notes.txt"]));
});

test("the folders above are columns to the left, the one on the way marked", async () => {
  const user = await columns();
  // A file: nothing shows after the folder's own column.
  await user.keyboard("{ArrowDown}");

  await waitFor(() =>
    expect(shownCols()).toEqual([
      ["C:\\", ["Users"]],
      ["C:\\Users", ["me"]],
      [HOME, ["Docs", "notes.txt"]],
    ]),
  );
  expect(onWay("C:\\")).toBe("Users");
  expect(onWay("C:\\Users")).toBe("me");
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a selected folder shows its contents as the next column", async () => {
  outside = [`${HOME}\\Docs\\inner.txt`];
  const user = await columns();

  await waitFor(() => expect(shownCols()[3]).toEqual([`${HOME}\\Docs`, ["inner.txt"]]));
  // It is for looking: the keyboard and the address stay with the folder.
  expect(own()).toBe(colOf(HOME));
  expect(address()).toBe(HOME);

  // A file has nothing to show.
  await user.keyboard("{ArrowDown}");
  await waitFor(() => expect(colOf(`${HOME}\\Docs`)).toBeUndefined());

  // Nor do several entries.
  await user.keyboard("{Shift>}{ArrowUp}{/Shift}");
  expect(colPicked()).toEqual(["Docs", "notes.txt"]);
  await stopped();
  expect(colOf(`${HOME}\\Docs`)).toBeUndefined();

  // Ctrl+click takes the file out again: the folder is alone, as Right sees it.
  await user.keyboard("{Control>}");
  await user.click(colRow(HOME, "notes.txt"));
  await user.keyboard("{/Control}");
  expect(colPicked()).toEqual(["Docs"]);
  await waitFor(() => expect(colOf(`${HOME}\\Docs`)).toBeDefined());
});

test("Right goes into the selected folder", async () => {
  outside = [`${HOME}\\Docs\\inner.txt`];
  made = [`${HOME}\\Docs\\Deep`];
  const user = await columns();

  await user.keyboard("{ArrowRight}");

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(own()).toBe(colOf(`${HOME}\\Docs`));
  expect(colRows(own()).map(rowName)).toEqual(["inner.txt", "Deep"]);
  expect(colPicked()).toEqual(["inner.txt"]);
  expect(document.activeElement).toBe(filesList());
  // The folder just left is a column to the left now, Docs marked in it.
  await waitFor(() => expect(onWay(HOME)).toBe("Docs"));

  // On a file there is nowhere to go.
  await user.keyboard("{ArrowRight}");
  await stopped();
  expect(address()).toBe(`${HOME}\\Docs`);
  expect(colPicked()).toEqual(["inner.txt"]);
});

test("Left goes to the folder above with the folder just left selected", async () => {
  made = ["C:\\Users\\aaa"];
  const user = await columns();
  await user.keyboard("{ArrowDown}");

  await user.keyboard("{ArrowLeft}");
  await waitFor(() => expect(address()).toBe("C:\\Users"));
  await waitFor(() => expect(colPicked()).toEqual(["me"]));
  expect(own()).toBe(colOf("C:\\Users"));
  expect(document.activeElement).toBe(filesList());

  await user.keyboard("{ArrowLeft}");
  await waitFor(() => expect(address()).toBe("C:\\"));
  await waitFor(() => expect(colPicked()).toEqual(["Users"]));

  // A drive has nothing above it.
  await user.keyboard("{ArrowLeft}");
  await stopped();
  expect(address()).toBe("C:\\");
  expect(screen.queryByRole("alert")).toBeNull();
});

test("Up and Down move in the keyboard's column and Shift extends", async () => {
  const user = await columns();
  expect(colPicked()).toEqual(["Docs"]);

  await user.keyboard("{ArrowDown}");
  expect(colPicked()).toEqual(["notes.txt"]);
  await user.keyboard("{ArrowDown}");
  expect(colPicked()).toEqual(["notes.txt"]);
  await user.keyboard("{Shift>}{ArrowUp}{/Shift}");
  expect(colPicked()).toEqual(["Docs", "notes.txt"]);
  await user.keyboard("{ArrowUp}");
  expect(colPicked()).toEqual(["Docs"]);
  expect(address()).toBe(HOME);
});

test("clicking an entry in another column gives that column the keyboard", async () => {
  made = ["C:\\Users\\aaa"];
  const user = await columns();
  await waitFor(() => expect(colOf("C:\\")).toBeDefined());

  // One to the left.
  await user.click(colRow("C:\\", "Users"));
  await waitFor(() => expect(address()).toBe("C:\\"));
  await waitFor(() => expect(colPicked()).toEqual(["Users"]));
  expect(own()).toBe(colOf("C:\\"));
  expect(document.activeElement).toBe(filesList());

  // The one to the right: the selected folder's contents.
  await waitFor(() => expect(colOf("C:\\Users")).toBeDefined());
  await user.click(colRow("C:\\Users", "me"));
  await waitFor(() => expect(address()).toBe("C:\\Users"));
  await waitFor(() => expect(colPicked()).toEqual(["me"]));
  expect(own()).toBe(colOf("C:\\Users"));
});

test("Delete, rename and Enter act on the keyboard's column", async () => {
  const user = await columns();
  await user.keyboard("{ArrowDown}");

  await user.keyboard("{F2}");
  const field = front().getByLabelText("New name") as HTMLInputElement;
  expect(own().contains(field)).toBe(true);
  await user.clear(field);
  await user.type(field, "todo.txt{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["rename", [`${HOME}\\notes.txt`, "todo.txt"]]));
  await waitFor(() => expect(colPicked()).toEqual(["todo.txt"]));
  expect(document.activeElement).toBe(filesList());

  await user.keyboard("{Delete}");
  await waitFor(() => expect(calls).toContainEqual(["delete", [`${HOME}\\todo.txt`]]));

  await user.keyboard("{ArrowUp}");
  await waitFor(() => expect(colPicked()).toEqual(["Docs"]));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(own()).toBe(colOf(`${HOME}\\Docs`));
});

test("an empty folder says so in its column", async () => {
  const user = await columns();

  await user.keyboard("{ArrowRight}");

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(within(own() as HTMLElement).getByText("This folder is empty")).toBeTruthy();
});

test("search hits show as one column, and the columns come back when it is cleared", async () => {
  const user = await columns();
  await waitFor(() => expect(colOf("C:\\")).toBeDefined());

  await user.type(front().getByLabelText("Search"), "tri");

  await waitFor(() => expect(colRows(own()).map(rowName)).toEqual(["tri-a.txt", "tri-b.txt", "tri-c.txt"]));
  expect(cols()).toHaveLength(1);
  expect(colRows(own())[0].getAttribute("title")).toBe(`${HOME}\\tri-a.txt`);
  // Left and Right have no columns to go between.
  await user.click(colRows(own())[1]);
  await user.keyboard("{ArrowLeft}");
  await stopped();
  expect(address()).toBe(HOME);
  expect(colPicked()).toEqual(["tri-b.txt"]);

  await user.clear(front().getByLabelText("Search"));

  await waitFor(() => expect(cols().length).toBeGreaterThanOrEqual(3));
  expect(colRows(own()).map(rowName)).toEqual(["Docs", "notes.txt"]);
});

test("a tab stays in columns when it opens another folder, and a new tab starts in columns", async () => {
  const user = await columns();

  await user.dblClick(colRow(HOME, "Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  expect(own()).toBe(colOf(`${HOME}\\Docs`));

  await newTab(user);

  await waitFor(() => expect(tabNames()).toEqual(["Docs", "Docs"]));
  await waitFor(() => expect(colOf(`${HOME}\\Docs`)).toBeDefined());
  expect(pressed("Columns")).toBe("true");
});

test("a tab in columns is saved and comes back in columns", async () => {
  await columns();
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME], 0, ["columns"])));
  cleanup();

  session = onePane([HOME], 0, ["columns"]);
  start();

  await waitFor(() => expect(colOf(HOME)).toBeDefined());
  expect(pressed("Columns")).toBe("true");
});

test("a folder above that cannot be listed is left out, with no error", async () => {
  gone = ["C:\\Users"];
  const user = await columns();
  await user.keyboard("{ArrowDown}");

  await waitFor(() => expect(colOf("C:\\")).toBeDefined());
  await stopped();

  expect(shownCols().map(([folder]) => folder)).toEqual(["C:\\", HOME]);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("F5 lists the other columns again", async () => {
  const user = await columns();
  await waitFor(() => expect(colOf("C:\\Users")).toBeDefined());
  outside.push("C:\\Users\\arrived.txt");

  await user.keyboard("{F5}");

  await waitFor(() => expect(colRows(colOf("C:\\Users")!).map(rowName)).toEqual(["arrived.txt", "me"]));
  expect(onWay("C:\\Users")).toBe("me");
});

test("a folder of 100,000 files as a column has only the rows in view in the page", async () => {
  const BIG = "C:\\big";
  disk[BIG] = {
    path: BIG,
    parent: "C:\\",
    entries: Array.from({ length: 100_000 }, (_, at) => file(`f${at}.big`, `${BIG}\\f${at}.big`)),
  };
  try {
    const user = await columns();

    await user.clear(front().getByLabelText("Address"));
    await user.type(front().getByLabelText("Address"), "C:\\big{Enter}");

    await waitFor(() => expect(own()).toBe(colOf(BIG)));
    expect(rowName(colRows(own())[0])).toBe("f0.big");
    expect(colRows(own()).length).toBeLessThan(100);
    // The far end is a key away all the same.
    await user.click(colRows(own())[0]);
    await user.keyboard("{Control>}a{/Control}");
    expect(colPicked().length).toBe(colRows(own()).length);
  } finally {
    delete disk[BIG];
  }
});

test("a folder passed over quickly is not listed", async () => {
  made = [`${HOME}\\One`, `${HOME}\\Two`];
  const user = await columns();
  const listed = (name: string) => calls.filter(([cmd, path]) => cmd === "list_dir" && path === `${HOME}\\${name}`).length;
  // One is selected and stayed on: its contents are asked for.
  await waitFor(() => expect(listed("One")).toBe(1));

  await user.keyboard("{ArrowDown}{ArrowDown}");
  expect(colPicked()).toEqual(["Docs"]);

  await waitFor(() => expect(listed("Docs")).toBe(1));
  await stopped();
  expect(listed("Two")).toBe(0);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a click in another column while a search is still running selects the entry clicked", async () => {
  made = ["C:\\Users\\aaa"];
  const user = await columns();
  await waitFor(() => expect(colOf("C:\\Users")).toBeDefined());
  let release = () => {};
  slow["tri"] = new Promise((r) => (release = r));
  await user.type(front().getByLabelText("Search"), "tri");
  await waitFor(() => expect(queries).toContain("tri"));

  await user.click(colRow("C:\\Users", "me"));

  await waitFor(() => expect(address()).toBe("C:\\Users"));
  await stopped();
  expect(colPicked()).toEqual(["me"]);
  release();
});

test("Tab leaves the columns", async () => {
  const user = await columns();
  await waitFor(() => expect(colOf("C:\\Users")).toBeDefined());
  expect(document.activeElement).toBe(filesList());

  await user.tab();

  expect(filesList().contains(document.activeElement)).toBe(false);
});

test("a change in the folder does not list the folders above again", async () => {
  await columns();
  const listed = () => calls.filter(([cmd, path]) => cmd === "list_dir" && path === "C:\\Users").length;
  await waitFor(() => expect(listed()).toBe(1));
  outside.push(`${HOME}\\arrived.txt`);

  await emit("folder-changed", HOME);

  await waitFor(() => expect(colRows(own()).map(rowName)).toContain("arrived.txt"));
  await stopped();
  expect(listed()).toBe(1);
});

test("the columns are listed again after a search", async () => {
  const user = await columns();
  await waitFor(() => expect(colOf("C:\\Users")).toBeDefined());
  await user.type(front().getByLabelText("Search"), "tri");
  await waitFor(() => expect(cols()).toHaveLength(1));
  outside.push("C:\\Users\\arrived.txt");

  await user.clear(front().getByLabelText("Search"));

  await waitFor(() => expect(colRows(colOf("C:\\Users")!).map(rowName)).toEqual(["arrived.txt", "me"]));
});

// Hidden and system entries. `desktop.ini` is one, first in the home folder.
const SECRET = `${HOME}\\desktop.ini`;
const hiddenKey = (user: ReturnType<typeof start>) => user.keyboard("{Control>}h{/Control}");
// The names shown dimmed in the tab in front, whatever its view.
const faint = () =>
  [...screen.getByRole("tabpanel").querySelectorAll("tr.faint td.name, .cell.faint .name, .row.faint .name")].map(
    (one) => (one.tagName === "TD" ? named(one) : one.textContent),
  );
const listedWith = (path: string) =>
  calls.filter(([cmd, at]) => cmd === "list_dir" && at === path).length;

async function withSecret() {
  outside = [SECRET];
  secret = [SECRET];
  const user = start();
  await screen.findByText("Docs");
  return user;
}

test("hidden entries are left out until Ctrl+H, then shown dimmed", async () => {
  const user = await withSecret();
  expect(screen.queryByText("desktop.ini")).toBeNull();
  expect(pressed("Hidden")).toBe("false");

  await hiddenKey(user);

  await screen.findByText("desktop.ini");
  expect(faint()).toEqual(["desktop.ini"]);
  expect(pressed("Hidden")).toBe("true");

  await hiddenKey(user);

  await waitFor(() => expect(screen.queryByText("desktop.ini")).toBeNull());
  expect(screen.getByText("notes.txt")).toBeTruthy();
  expect(pressed("Hidden")).toBe("false");
});

test("the Hidden button switches too", async () => {
  const user = await withSecret();

  await user.click(front().getByRole("button", { name: "Hidden" }));

  await screen.findByText("desktop.ini");
  expect(document.activeElement).toBe(filesList());
});

test("the selection is kept when hidden entries are switched", async () => {
  const user = await withSecret();
  await user.click(screen.getByText("notes.txt"));

  await hiddenKey(user);

  // It is a row further down now.
  await screen.findByText("desktop.ini");
  await waitFor(() => expect(picked()).toEqual(["notes.txt"]));

  await hiddenKey(user);

  await waitFor(() => expect(screen.queryByText("desktop.ini")).toBeNull());
  await waitFor(() => expect(picked()).toEqual(["notes.txt"]));
});

test("the switch is for both panes", async () => {
  const user = await withSecret();
  await splitKey(user);
  await waitFor(() => expect(paneAddress("Right")).toBe(HOME));

  await hiddenKey(user);

  await paneFront("Left").findByText("desktop.ini");
  await paneFront("Right").findByText("desktop.ini");
  expect(paneFront("Left").getByRole("button", { name: "Hidden" }).getAttribute("aria-pressed")).toBe("true");
});

test("a tab behind shows hidden entries when it comes to the front", async () => {
  const user = await withSecret();
  await newTab(user);
  await waitFor(() => expect(tabNames()).toEqual(["me", "me"]));

  await hiddenKey(user);
  await front().findByText("desktop.ini");
  await user.click(screen.getAllByRole("tab")[0]);

  await front().findByText("desktop.ini");
});

test("hidden entries are dimmed in the grid and in columns", async () => {
  made = ["C:\\Users\\aaa"];
  secret = ["C:\\Users\\aaa"];
  const user = await withSecret();
  secret.push("C:\\Users\\aaa");
  await hiddenKey(user);
  await screen.findByText("desktop.ini");

  await gridKey(user);
  await waitFor(() => expect(cell("desktop.ini")).toBeDefined());
  expect(faint()).toEqual(["desktop.ini"]);

  await columnsKey(user);
  await waitFor(() => expect(colOf("C:\\Users")).toBeDefined());
  await waitFor(() => expect(faint()).toEqual(["aaa", "desktop.ini"]));

  // Switched off, the columns beside the folder are listed again without them.
  await hiddenKey(user);
  await waitFor(() => expect(colRows(colOf("C:\\Users")!).map(rowName)).toEqual(["me"]));
  expect(colRows(own()).map(rowName)).toEqual(["Docs", "notes.txt"]);
});

test("a hidden search hit is dimmed", async () => {
  finds["hid"] = { hits: [{ ...file("desktop.ini", SECRET), hidden: true }, file("hid.txt", `${HOME}\\hid.txt`)], truncated: false };
  try {
    const user = await withSecret();

    await user.type(front().getByLabelText("Search"), "hid");

    await screen.findByText("hid.txt");
    expect(faint()).toEqual(["desktop.ini"]);
  } finally {
    delete finds["hid"];
  }
});

test("the choice of hidden entries is saved and comes back", async () => {
  const user = await withSecret();
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME])));

  await hiddenKey(user);

  await waitFor(() => expect(lastSaved()).toEqual({ ...onePane([HOME]), hidden: true }));
  cleanup();

  session = { ...onePane([HOME]), hidden: true };
  start();

  await screen.findByText("desktop.ini");
  expect(pressed("Hidden")).toBe("true");
  // Asked for with them from the first listing: not listed twice.
  expect(listedWith(HOME)).toBe(2);
});

test("a session from before the choice starts with hidden entries left out", async () => {
  outside = [SECRET];
  secret = [SECRET];
  session = { split: false, active: 0, panes: [{ tabs: [HOME], views: ["details"], front: 0 }] };
  start();

  await screen.findByText("Docs");
  expect(screen.queryByText("desktop.ini")).toBeNull();
  expect(pressed("Hidden")).toBe("false");
  // Nothing to put right: the session is not written again for it.
  await new Promise((done) => setTimeout(done, 100));
  expect(savedSessions).toEqual([]);
});

test("Ctrl+H in the address field switches and types nothing", async () => {
  const user = await withSecret();
  await user.click(screen.getByLabelText("Address"));

  await hiddenKey(user);

  await screen.findByText("desktop.ini");
  expect(address()).toBe(HOME);
});

test("hidden entries switched while a folder is opening are in it when it opens", async () => {
  const inside = `${HOME}\\Docs\\desktop.ini`;
  outside = [inside];
  secret = [inside];
  const user = start();
  let release = () => {};
  slow[`${HOME}\\Docs`] = new Promise((r) => (release = r));
  await user.dblClick(await screen.findByText("Docs"));

  await hiddenKey(user);
  release();

  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  await screen.findByText("desktop.ini");
});

test("hidden entries switched while a column is being listed are in that column", async () => {
  made = ["C:\\Users\\aaa"];
  secret = ["C:\\Users\\aaa"];
  const user = start();
  await screen.findByText("Docs");
  let release = () => {};
  slow["C:\\Users"] = new Promise((r) => (release = r));
  await columnsKey(user);
  await waitFor(() => expect(listedWith("C:\\Users")).toBe(1));

  await hiddenKey(user);
  release();

  await waitFor(() => expect(colRows(colOf("C:\\Users")!).map(rowName)).toEqual(["aaa", "me"]));
});

test("Ctrl+H while the first folder is still opening does not stop the fallback to the folder above", async () => {
  const lost = `${HOME}\\lost`;
  session = onePane([lost]);
  let release = () => {};
  slow[lost] = new Promise((r) => (release = r));
  const user = start();
  await waitFor(() => expect(listedWith(lost)).toBe(1));

  await hiddenKey(user);
  release();

  await screen.findByText("Docs");
  expect(address()).toBe(HOME);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("Ctrl+H while renaming ends the rename and leaves the keyboard in the list", async () => {
  const user = await withSecret();
  await user.click(screen.getByText("notes.txt"));
  await user.keyboard("{F2}");
  expect(screen.getByLabelText("New name")).toBeTruthy();

  await hiddenKey(user);

  await screen.findByText("desktop.ini");
  expect(screen.queryByLabelText("New name")).toBeNull();
  expect(document.activeElement).toBe(filesList());
});

// Quick Look: Space shows what is in the selected file, over the window.

const looking = () => screen.queryByRole("dialog");
/** The file whose content the preview asks the core for; null if it asks for none. */
const lookedAt = () => {
  const asked = [...looking()!.querySelectorAll("[src]")].map((one) => new URL(one.getAttribute("src")!)).filter((url) => url.host === "content.localhost");
  return asked.length ? asked[0].searchParams.get("path") : null;
};

const shows = (path: string) => waitFor(() => expect(lookedAt()).toBe(path));

/** The home folder with `names` in it, the first one selected and the list with the keyboard. */
async function look(...names: string[]) {
  outside = names.map((name) => `${HOME}\\${name}`);
  const user = start();
  await user.click(await screen.findByText(names[0]));
  filesList().focus();
  return user;
}

test("Space shows the selected picture over the window", async () => {
  changed[`${HOME}\\sea & sun.jpg`] = 1700000000000;
  const user = await look("sea & sun.jpg", "b.png");
  expect(looking()).toBeNull();

  await user.keyboard(" ");

  expect(screen.getByRole("dialog", { name: "sea & sun.jpg" })).toBeTruthy();
  await shows(`${HOME}\\sea & sun.jpg`);
  expect(new URL(looking()!.querySelector("img")!.src).searchParams.get("v")).toBe("1700000000000");
  expect(within(looking()!).getByText("sea & sun.jpg")).toBeTruthy();
});

test.each([" ", "{Escape}"])("the key '%s' closes the preview and gives the list the keyboard", async (key) => {
  const user = await look("a.jpg", "b.png");
  await user.keyboard("{ArrowDown} ");
  await shows(`${HOME}\\b.png`);

  await user.keyboard(key);

  expect(looking()).toBeNull();
  expect(document.activeElement).toBe(filesList());
  expect(picked()).toEqual(["b.png"]);
});

test("Escape in the preview keeps the search", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "rep");
  await user.click(await screen.findByText("report.txt"));
  filesList().focus();
  await user.keyboard(" ");
  expect(looking()).toBeTruthy();

  await user.keyboard("{Escape}");

  expect(looking()).toBeNull();
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("rep");
  expect(screen.getByText("report.txt")).toBeTruthy();
});

test("the arrow keys move the selection and the preview follows", async () => {
  const user = await look("a.jpg", "b.png", "c.gif");
  await user.keyboard(" ");

  await user.keyboard("{ArrowDown}");
  await shows(`${HOME}\\b.png`);
  expect(picked()).toEqual(["b.png"]);
  await user.keyboard("{ArrowDown}{ArrowDown}");
  expect(screen.getByRole("dialog", { name: "Docs" })).toBeTruthy();
  await user.keyboard("{ArrowUp}");
  await shows(`${HOME}\\c.gif`);
});

test("files passed on the way are not asked for", async () => {
  const user = await look("a.jpg", "b.png", "c.gif", "d.bmp");
  await user.keyboard(" ");
  await shows(`${HOME}\\a.jpg`);
  const asked = new Set<string>();
  const watcher = new MutationObserver(() => {
    const path = lookedAt();
    if (path) asked.add(baseName(path));
  });
  watcher.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["src"] });

  // As a held key repeats.
  for (let i = 0; i < 3; i++) {
    fireEvent.keyDown(looking()!, { key: "ArrowDown", repeat: i > 0 });
    await new Promise((done) => setTimeout(done, 30));
  }

  await shows(`${HOME}\\d.bmp`);
  watcher.disconnect();
  expect([...asked]).toEqual(["d.bmp"]);
});

test("in the grid the arrow keys move the preview by cell and by row", async () => {
  const user = await gridWith("a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg");
  await user.click(cell("a.jpg"));
  filesList().focus();
  await user.keyboard(" ");

  await user.keyboard("{ArrowRight}");
  await shows(`${HOME}\\b.jpg`);
  await user.keyboard("{ArrowDown}");
  await shows(`${HOME}\\f.jpg`);
  expect(gridPicked()).toEqual(["f.jpg"]);
});

test("while the preview is open no other key acts on files, tabs or views", async () => {
  const user = await look("a.jpg", "b.png");
  await user.keyboard(" ");
  const so = calls.length;

  await user.keyboard("{Delete}{F2}{Enter}{Backspace}");
  await user.keyboard("{Control>}vxcatw2h{/Control}{Control>}{Shift>}nscx{/Shift}{/Control}");

  expect(calls.length).toBe(so);
  expect(screen.queryByLabelText("New name")).toBeNull();
  expect(tabNames()).toHaveLength(1);
  expect(rightPane()).toBeNull();
  expect(asGrid()).toBe(false);
  await shows(`${HOME}\\a.jpg`);
});

test("F5 lists the folder again while the preview is open", async () => {
  const user = await look("a.jpg");
  await user.keyboard(" ");
  const so = listings();

  await user.keyboard("{F5}");

  await waitFor(() => expect(listings()).toBe(so + 1));
  await shows(`${HOME}\\a.jpg`);
});

test("Space types a space in the rename, address and search fields", async () => {
  const user = await look("a.jpg");
  await user.keyboard("{F2}");
  await user.keyboard("x y");
  expect(field().value).toBe("x y.jpg");
  await user.keyboard("{Escape}");
  await user.type(screen.getByLabelText("Address"), " z");
  expect(address()).toBe(`${HOME} z`);
  await user.type(screen.getByLabelText("Search"), "p q");
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("p q");

  expect(looking()).toBeNull();
});

test("Space plays the selected video, with its controls", async () => {
  const user = await look("film.mp4");

  await user.keyboard(" ");

  await shows(`${HOME}\\film.mp4`);
  const video = looking()!.querySelector("video")!;
  expect([video.controls, video.autoplay, video.muted]).toEqual([true, true, false]);
  // It would ask for the file whole, which a large one is not answered.
  expect(video.getAttribute("controlslist")).toBe("nodownload");
  expect(looking()!.textContent).toBe("film.mp4");
});

test("Space plays the selected sound, with its icon and name", async () => {
  const user = await look("song.FLAC");

  await user.keyboard(" ");

  await shows(`${HOME}\\song.FLAC`);
  const audio = looking()!.querySelector("audio")!;
  expect([audio.controls, audio.autoplay]).toEqual([true, true]);
  expect(audio.getAttribute("controlslist")).toBe("nodownload");
  expect(new URL(looking()!.querySelector("img")!.src).host).toBe("icon.localhost");
  expect(within(looking()!).getByText("song.FLAC")).toBeTruthy();
});

test("Space shows the selected PDF in a frame named for it", async () => {
  const user = await look("paper.pdf");

  await user.keyboard(" ");

  await shows(`${HOME}\\paper.pdf`);
  expect(looking()!.querySelector("iframe")!.title).toBe("paper.pdf");
});

test("a player goes when the preview moves on or closes", async () => {
  const user = await look("a.mp4", "b.mp3");
  await user.keyboard(" ");
  await shows(`${HOME}\\a.mp4`);

  await user.keyboard("{ArrowDown}");
  expect(document.querySelector("video")).toBeNull();
  await shows(`${HOME}\\b.mp3`);

  await user.keyboard(" ");
  expect(document.querySelector("audio")).toBeNull();
});

test.each(["film.mkv", "song.mp3"])("%s, if it cannot be decoded, says it cannot be shown", async (name) => {
  const user = await look(name);
  await user.keyboard(" ");
  await shows(`${HOME}\\${name}`);

  fireEvent.error(looking()!.querySelector("video, audio")!);

  expect(lookedAt()).toBeNull();
  expect(looking()!.textContent).toContain("cannot be shown");
  expect(looking()!.querySelector("img")).toBeTruthy();
});

test("the preview takes the keyboard back from a PDF's frame", async () => {
  const user = await look("a.pdf");
  await user.keyboard(" ");
  await shows(`${HOME}\\a.pdf`);

  // As the viewer does when it opens or is clicked.
  looking()!.querySelector("iframe")!.focus();
  fireEvent.blur(window);

  await waitFor(() => expect(document.activeElement).toBe(looking()));
  await user.keyboard("{Escape}");
  expect(looking()).toBeNull();
});

test("Escape in a full-screen video leaves full screen only", async () => {
  const user = await look("a.mp4");
  await user.keyboard(" ");
  await shows(`${HOME}\\a.mp4`);
  let full: Element | null = looking()!.querySelector("video");
  const exitFullscreen = vi.fn(async () => void (full = null));
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => full });
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exitFullscreen });
  try {
    await user.keyboard("{Escape}");
    expect(exitFullscreen).toHaveBeenCalledOnce();
    expect(looking()).toBeTruthy();

    await user.keyboard("{Escape}");
    expect(looking()).toBeNull();
  } finally {
    Reflect.deleteProperty(document, "fullscreenElement");
    Reflect.deleteProperty(document, "exitFullscreen");
  }
});

test("after a click in a player the next file still leaves the keyboard with the preview", async () => {
  const user = await look("a.mp4", "b.jpg", "c.jpg");
  await user.keyboard(" ");
  await shows(`${HOME}\\a.mp4`);
  const video = looking()!.querySelector("video")!;
  // A click gives a real player the keyboard.
  video.tabIndex = -1;
  video.focus();
  expect(document.activeElement).toBe(video);

  await user.keyboard("{ArrowDown}");
  expect(document.activeElement).toBe(looking());
  await user.keyboard("{ArrowDown}");
  await shows(`${HOME}\\c.jpg`);
});

vi.stubGlobal(
  "Worker",
  class extends EventTarget {
    constructor() {
      super();
      painted = (data) => void act(() => this.dispatchEvent(new MessageEvent("message", { data })));
    }
    postMessage(ask: Ask) {
      toColour.push(ask);
    }
  },
);
/** The last text the worker was asked to colour. */
const asked = () => toColour.filter((ask) => ask.blocks.length).pop()!;
/** The coloured parts of the text shown. */
const colours = () =>
  [...looking()!.querySelectorAll<HTMLElement>("pre span")].map((one) => [one.textContent, one.style.color]);
const RED = "rgb(255, 0, 0)";
const red = (text: string): Piece => [text, "#ff0000"];

/** Presses Space on `name`, a file with this text in it. */
async function read(name: string, text: string, cut = false) {
  texts[`${HOME}\\${name}`] = { text, cut };
  const user = await look(name);
  await user.keyboard(" ");
  await waitFor(() => expect(looking()!.querySelector("pre")).toBeTruthy());
  return user;
}

/** The same for code, once its colours are asked for. */
async function readCode(name: string, text: string) {
  await read(name, text);
  await waitFor(() => expect(asked()).toBeTruthy());
}

test.each(["words.txt", "App.TSX", "LICENSE", ".gitignore", "page.html"])("Space shows the text in %s, and its name", async (name) => {
  await read(name, "Tiếng Việt\n\tsecond line\n");

  expect(looking()!.querySelector("pre")!.textContent).toBe("Tiếng Việt\n\tsecond line\n");
  expect(within(looking()!).getByText(name)).toBeTruthy();
  expect(looking()!.textContent).not.toContain("shown");
});

test("text with markup in it shows as written", async () => {
  const text = '<script>document.title = "ran"</script>\n<img src=x onerror=alert(1)>';
  await read("page.html", text);

  expect(looking()!.querySelector("pre")!.textContent).toBe(text);
  expect(looking()!.querySelector("pre script, pre img")).toBeNull();
});

test("a long text shows whole and in order, blank lines too", async () => {
  // A blank line last in a block of 100, and first in the next.
  const text = Array.from({ length: 250 }, (_, i) => (i === 99 || i === 100 ? "" : `line ${i}`)).join("\n");
  await read("long.log", text);

  expect(looking()!.querySelector("pre")!.textContent).toBe(text);
  expect(looking()!.querySelector("pre")!.children).toHaveLength(3);
});

test("a text of exactly 100 lines is one block, with nothing after it", async () => {
  const text = "line\n".repeat(100);
  await read("a.log", text);

  expect(looking()!.querySelector("pre")!.textContent).toBe(text);
  expect(looking()!.querySelector("pre")!.children).toHaveLength(1);
});

test("a text written to while it is shown stays, with what is new, where it was scrolled", async () => {
  const path = `${HOME}\\live.log`;
  const user = await read("live.log", "one\n");
  const shown = looking()!.querySelector("pre")!;
  shown.scrollTop = 40;

  let arrive = () => {};
  slow[`text of ${path}`] = new Promise<void>((done) => (arrive = done));
  texts[path] = { text: "one\ntwo\n", cut: false };
  changed[path] = 1700000000000;
  await user.keyboard("{F5}");
  await waitFor(() => expect(calls.filter(([cmd]) => cmd === "read_text")).toHaveLength(2));
  expect(shown.isConnected).toBe(true);
  arrive();

  await waitFor(() => expect(looking()!.querySelector("pre")!.textContent).toBe("one\ntwo\n"));
  expect(looking()!.querySelector("pre")).toBe(shown);
  expect(shown.scrollTop).toBe(40);
  expect(document.activeElement).toBe(shown);
});

test.each([
  ["empty", { text: "", cut: false }, "This file is empty"],
  ["something else", null, "12B"],
  ["unreadable", undefined, "cannot be shown"],
])("a shown text that becomes %s leaves the keyboard with the preview", async (_, next, says) => {
  const path = `${HOME}\\a.log`;
  texts[path] = { text: "before", cut: false };
  const user = await look("a.log", "b.zip");
  await user.keyboard(" ");
  await waitFor(() => expect(document.activeElement?.tagName).toBe("PRE"));

  if (next === undefined) delete texts[path];
  else texts[path] = next;
  changed[path] = 1700000000000;
  await emit("folder-changed", HOME);
  await waitFor(() => expect(looking()!.textContent).toContain(says));

  await waitFor(() => expect(document.activeElement).toBe(looking()));
  await user.keyboard("{ArrowDown}");
  expect(looking()!.getAttribute("aria-label")).toBe("b.zip");
  await user.keyboard(" ");
  expect(looking()).toBeNull();
  expect(document.activeElement).toBe(filesList());
});

test("a text that could not be read is read again when the file changes", async () => {
  const path = `${HOME}\\busy.log`;
  const user = await look("busy.log");
  await user.keyboard(" ");
  await waitFor(() => expect(looking()!.textContent).toContain("cannot be shown"));

  texts[path] = { text: "free again", cut: false };
  changed[path] = 1700000000000;
  await user.keyboard("{F5}");

  await waitFor(() => expect(looking()!.querySelector("pre")?.textContent).toBe("free again"));
});

test("code shows plain at once, and coloured when its colours come", async () => {
  await readCode("a.ts", "const a = 1;\n");
  const shown = looking()!.querySelector("pre")!;
  expect(shown.textContent).toBe("const a = 1;\n");
  expect(colours()).toEqual([]);
  expect(asked()).toMatchObject({ name: "a.ts", blocks: ["const a = 1;\n"] });

  painted({ id: asked().id, from: 0, blocks: [[red("const"), [" a = 1;\n", null]]] });

  expect(colours()).toEqual([["const", RED]]);
  expect(shown.textContent).toBe("const a = 1;\n");
  expect(document.activeElement).toBe(shown);
});

test("blocks are coloured as they come, the others staying plain", async () => {
  const text = "x\n".repeat(250);
  await readCode("a.ts", text);
  const [one, two, three] = [...looking()!.querySelectorAll("pre > div")];
  const { id, blocks } = asked();
  expect(blocks.map((block) => block.length)).toEqual([200, 200, 100]);

  painted({ id, from: 1, blocks: [[red(blocks[1])]] });

  expect([one, two, three].map((block) => block.querySelectorAll("span").length)).toEqual([0, 1, 0]);
  painted({ id, from: 2, blocks: [[red(blocks[2])]] });
  expect([one, two, three].map((block) => block.querySelectorAll("span").length)).toEqual([0, 1, 1]);
  expect(looking()!.querySelector("pre")!.textContent).toBe(text);
});

test("only the first part of very long code is coloured", async () => {
  // Blocks of 100,000 letters.
  await readCode("a.ts", `${"x".repeat(999)}\n`.repeat(400));

  expect(asked().blocks.map((block) => block.length)).toEqual([100_000, 100_000]);
  expect(looking()!.querySelectorAll("pre > div")).toHaveLength(4);
});

test("colours that come after the preview moved on change nothing", async () => {
  texts[`${HOME}\\a.ts`] = { text: "same", cut: false };
  texts[`${HOME}\\b.ts`] = { text: "same", cut: false };
  const user = await look("a.ts", "b.ts");
  await user.keyboard(" ");
  await waitFor(() => expect(asked()?.name).toBe("a.ts"));
  const late = asked().id;

  await user.keyboard("{ArrowDown}");
  // The worker is told to stop, before anything else is asked of it.
  expect(toColour[toColour.length - 1]).toMatchObject({ blocks: [] });
  await waitFor(() => expect(asked().name).toBe("b.ts"));
  painted({ id: late, from: 0, blocks: [[red("same")]] });

  expect(colours()).toEqual([]);
});

test("code saved while it is shown keeps its colours where it is the same, until new ones come", async () => {
  const path = `${HOME}\\a.ts`;
  const same = "same\n".repeat(100);
  await readCode("a.ts", `${same}old`);
  const shown = looking()!.querySelector("pre")!;
  painted({ id: asked().id, from: 0, blocks: [[red(same)], [red("old")]] });
  shown.scrollTop = 40;

  texts[path] = { text: `${same}new`, cut: false };
  changed[path] = 1700000000000;
  await emit("folder-changed", HOME);
  await waitFor(() => expect(shown.textContent).toBe(`${same}new`));
  await waitFor(() => expect(asked().blocks[1]).toBe("new"));

  expect(colours()).toEqual([[same, RED]]);
  expect([shown.scrollTop, document.activeElement]).toEqual([40, shown]);
  painted({ id: asked().id, from: 0, blocks: [[red(same)], [red("new")]] });
  expect(colours()).toEqual([[same, RED], ["new", RED]]);
});

test("a file touched but not changed is not coloured again", async () => {
  const path = `${HOME}\\a.ts`;
  await readCode("a.ts", "const a = 1;");
  const before = toColour.length;
  const reads = () => calls.filter(([cmd]) => cmd === "read_text").length;
  const read = reads();

  // As from the core: the same text, in an answer of its own.
  texts[path] = { ...texts[path]! };
  changed[path] = 1700000000000;
  await emit("folder-changed", HOME);
  await waitFor(() => expect(reads()).toBe(read + 1));
  await pause();

  expect(toColour).toHaveLength(before);
});

test("a text cut short says so", async () => {
  await read("long.log", "the start", true);
  expect(looking()!.textContent).toContain("Only the first part is shown");
});

test("an empty text file says it is empty", async () => {
  texts[`${HOME}\\a.txt`] = { text: "", cut: false };
  const user = await look("a.txt");
  await user.keyboard(" ");

  await waitFor(() => expect(looking()!.textContent).toContain("This file is empty"));
});

test("a text name on something else shows as a type not previewed", async () => {
  texts[`${HOME}\\film.ts`] = null;
  const user = await look("film.ts");
  await user.keyboard(" ");

  await waitFor(() => expect(looking()!.querySelector(".about")).toBeTruthy());
  expect(looking()!.querySelector("img")).toBeTruthy();
  expect(looking()!.textContent).not.toContain("cannot be shown");
});

test("a text that cannot be read says it cannot be shown", async () => {
  const user = await look("locked.txt");
  await user.keyboard(" ");

  await waitFor(() => expect(looking()!.textContent).toContain("cannot be shown"));
});

test("a text that arrives after the selection moved on is not shown", async () => {
  let arrive = () => {};
  slow[`text of ${HOME}\\a.txt`] = new Promise<void>((done) => (arrive = done));
  texts[`${HOME}\\a.txt`] = { text: "late", cut: false };
  texts[`${HOME}\\b.txt`] = { text: "wanted", cut: false };
  const user = await look("a.txt", "b.txt");
  await user.keyboard(" ");
  await waitFor(() => expect(calls).toContainEqual(["read_text", `${HOME}\\a.txt`]));

  await user.keyboard("{ArrowDown}");
  await waitFor(() => expect(looking()!.querySelector("pre")!.textContent).toBe("wanted"));
  arrive();
  await pause();

  expect(looking()!.querySelector("pre")!.textContent).toBe("wanted");
});

test("no text is asked of a folder, a file online only or a type not listed", async () => {
  online = [`${HOME}\\cloud.txt`];
  const user = await look("all.zip", "cloud.txt");
  await user.keyboard(" ");
  await pause();
  await user.keyboard("{ArrowDown}");
  await pause();
  expect(looking()!.textContent).toContain("online only");
  await user.keyboard(" ");
  await user.click(screen.getByText("Docs"));
  filesList().focus();
  await user.keyboard(" ");
  await pause();

  expect(looking()!.getAttribute("aria-label")).toBe("Docs");
  expect(calls.filter(([cmd]) => cmd === "read_text")).toEqual([]);
});

test("the text has the keyboard, to scroll it; arrows and Space still act on the preview", async () => {
  texts[`${HOME}\\b.txt`] = { text: "next", cut: false };
  texts[`${HOME}\\a.txt`] = { text: "first", cut: false };
  const user = await look("a.txt", "b.txt");
  await user.keyboard(" ");
  await waitFor(() => expect(document.activeElement?.tagName).toBe("PRE"));

  await user.keyboard("{ArrowDown}");
  await waitFor(() => expect(document.activeElement?.textContent).toBe("next"));
  await user.keyboard(" ");
  expect(looking()).toBeNull();
});

test("letting go of the mouse beside the text after selecting in it does not close the preview", async () => {
  await read("a.txt", "some words");
  getSelection()!.selectAllChildren(looking()!.querySelector("pre")!);

  fireEvent.click(looking()!);
  expect(looking()).toBeTruthy();

  getSelection()!.removeAllRanges();
  fireEvent.click(looking()!);
  expect(looking()).toBeNull();
});

test("a file of a type not previewed shows its icon, name, size and date", async () => {
  changed[`${HOME}\\all.zip`] = 1700000000000;
  const user = await look("all.zip");

  await user.keyboard(" ");

  await pause();
  expect(lookedAt()).toBeNull();
  const img = looking()!.querySelector("img")!;
  expect(new URL(img.src).host).toBe("icon.localhost");
  expect(looking()!.textContent).toContain("all.zip");
  // As the list shows them.
  const [, date, size] = [...document.querySelectorAll("tr.selected td")].map((td) => td.textContent!);
  expect(size).not.toBe("");
  expect(looking()!.textContent).toContain(date);
  expect(looking()!.textContent).toContain(size);
});

test("a folder shows its icon and name, and no size", async () => {
  const user = start();
  await user.click(await screen.findByText("Docs"));
  filesList().focus();

  await user.keyboard(" ");

  await pause();
  expect(lookedAt()).toBeNull();
  expect(new URL(looking()!.querySelector("img")!.src).searchParams.get("path")).toBe(`${HOME}\\Docs`);
  expect(looking()!.textContent).toBe("Docs");
});

test("a picture that fails to load says so, and the next one is tried", async () => {
  const user = await look("torn.jpg", "b.png");
  await user.keyboard(" ");

  await shows(`${HOME}\\torn.jpg`);
  fireEvent.error(looking()!.querySelector("img")!);

  expect(lookedAt()).toBeNull();
  expect(looking()!.textContent).toContain("cannot be shown");
  await user.keyboard("{ArrowDown}");
  await shows(`${HOME}\\b.png`);
  expect(looking()!.textContent).not.toContain("cannot be shown");
});

test("a picture changed on disk is shown anew", async () => {
  const path = `${HOME}\\a.jpg`;
  changed[path] = 1000;
  const user = await look("a.jpg");
  await user.keyboard(" ");
  await shows(`${HOME}\\a.jpg`);
  fireEvent.error(looking()!.querySelector("img")!);
  expect(lookedAt()).toBeNull();

  changed[path] = 2000;
  await emit("folder-changed", HOME);

  await waitFor(() => expect(lookedAt()).toBe(path));
});

test("a file kept online only is not asked for, and the preview says why", async () => {
  online = [`${HOME}\\cloud.jpg`];
  const user = await look("cloud.jpg");

  await user.keyboard(" ");

  await pause();
  expect(lookedAt()).toBeNull();
  expect(looking()!.textContent).toContain("online only");
});

test("a folder kept online only is not called a file", async () => {
  online = [`${HOME}\\Docs`];
  const user = start();
  await user.click(await screen.findByText("Docs"));
  filesList().focus();

  await user.keyboard(" ");

  expect(looking()!.textContent).toBe("Docs");
});

test("the preview closes when its folder is removed and the one above opens", async () => {
  const path = `${HOME}\\Docs`;
  outside = [`${path}\\a.jpg`];
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await user.click(await screen.findByText("a.jpg"));
  filesList().focus();
  await user.keyboard(" ");
  await shows(`${path}\\a.jpg`);

  gone = [path];
  await emit("folder-changed", path);

  await waitFor(() => expect(address()).toBe(HOME));
  expect(looking()).toBeNull();
});

test("Tab leaves the keyboard with the preview", async () => {
  const user = await look("a.jpg", "b.png");
  await user.keyboard(" ");

  await user.keyboard("{Tab}{ArrowDown}");

  expect(document.activeElement).toBe(looking());
  await shows(`${HOME}\\b.png`);
});

test("holding Space opens the preview once", async () => {
  await look("a.jpg");

  fireEvent.keyDown(filesList(), { key: " " });
  fireEvent.keyDown(looking()!, { key: " ", repeat: true });
  expect(looking()).toBeTruthy();
  fireEvent.keyDown(looking()!, { key: " " });
  expect(looking()).toBeNull();
  fireEvent.keyDown(filesList(), { key: " ", repeat: true });
  expect(looking()).toBeNull();
});

test("the preview closes when nothing is left to show, and stays closed", async () => {
  const user = await look("a.jpg");
  await user.keyboard(" ");
  expect(looking()).toBeTruthy();

  gone = [`${HOME}\\Docs`, `${HOME}\\notes.txt`];
  outside = [];
  await emit("folder-changed", HOME);

  await waitFor(() => expect(looking()).toBeNull());
  expect(document.activeElement).toBe(filesList());
  outside = [`${HOME}\\b.jpg`];
  await emit("folder-changed", HOME);
  await screen.findByText("b.jpg");
  expect(looking()).toBeNull();
});

test("a click beside the picture closes the preview, one on it does not", async () => {
  const user = await look("a.jpg");
  await user.keyboard(" ");

  await shows(`${HOME}\\a.jpg`);
  await user.click(looking()!.querySelector("img")!);
  expect(looking()).toBeTruthy();
  await user.click(looking()!);
  expect(looking()).toBeNull();
});

// The preview pane: the same preview beside the files, following the selection.

const beside = () => screen.queryByRole("complementary", { name: "Preview" });
/** The file whose content the pane asks the core for; null if it asks for none. */
const besideAsks = () => {
  const asked = [...(beside()?.querySelectorAll("[src]") ?? [])].map((one) => new URL(one.getAttribute("src")!)).filter((url) => url.host === "content.localhost");
  return asked.length ? asked[0].searchParams.get("path") : null;
};
const showsBeside = (path: string) => waitFor(() => expect(besideAsks()).toBe(path));
const previewKey = (user: ReturnType<typeof start>) => user.keyboard("{Alt>}p{/Alt}");
/** The home folder with `names` in it, the first one selected and shown in the pane. */
async function lookBeside(...names: string[]) {
  const user = await look(...names);
  await previewKey(user);
  await waitFor(() => expect(beside()!.textContent).toContain(names[0]));
  return user;
}
/** The same for one text file, once its text shows. */
async function readBeside(name: string, text: string) {
  texts[`${HOME}\\${name}`] = { text, cut: false };
  const user = await lookBeside(name, "b.jpg");
  await waitFor(() => expect(beside()!.querySelector("pre")?.textContent).toBe(text));
  return { user, shown: beside()!.querySelector("pre")! };
}

test("Alt+P shows the selected file beside the files, and again closes it", async () => {
  const user = await look("a.jpg", "b.jpg");
  expect(beside()).toBeNull();

  await previewKey(user);
  await showsBeside(`${HOME}\\a.jpg`);
  expect(beside()!.textContent).toBe("a.jpg");
  expect(document.activeElement).toBe(filesList());

  await previewKey(user);
  expect(beside()).toBeNull();
  expect(document.activeElement).toBe(filesList());
});

test("the Preview button opens and closes the pane, and the list keeps the keyboard", async () => {
  const user = await look("a.jpg");
  const button = screen.getByRole("button", { name: "Preview" });
  expect(button.getAttribute("aria-pressed")).toBe("false");

  await user.click(button);
  await showsBeside(`${HOME}\\a.jpg`);
  expect(button.getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(filesList());

  await user.click(button);
  expect(beside()).toBeNull();
  expect(document.activeElement).toBe(filesList());
});

test("Alt+P in the address field opens the pane once, however long it is held, and types nothing", async () => {
  const user = await look("a.jpg");
  await user.click(screen.getByLabelText("Address"));

  for (const repeat of [false, true]) {
    const typed = fireEvent.keyDown(screen.getByLabelText("Address"), { key: "p", altKey: true, repeat });
    expect(typed).toBe(false);
  }

  await showsBeside(`${HOME}\\a.jpg`);
  expect(document.activeElement).toBe(screen.getByLabelText("Address"));
});

test("the pane follows the selection, and files passed on the way are not asked for", async () => {
  await lookBeside("a.jpg", "b.png", "c.exe", "d.bmp");
  await showsBeside(`${HOME}\\a.jpg`);
  const seen = new Set<string>();
  const watcher = new MutationObserver(() => {
    for (const one of beside()!.querySelectorAll("[src]")) seen.add(one.getAttribute("src")!);
  });
  watcher.observe(beside()!, { subtree: true, childList: true, attributes: true, attributeFilter: ["src"] });

  // As a held key repeats.
  for (let i = 0; i < 3; i++) {
    fireEvent.keyDown(filesList(), { key: "ArrowDown", repeat: i > 0 });
    await new Promise((done) => setTimeout(done, 30));
    expect(besideAsks()).toBe(`${HOME}\\a.jpg`);
  }

  await showsBeside(`${HOME}\\d.bmp`);
  watcher.disconnect();
  expect([...seen].map((src) => baseName(new URL(src).searchParams.get("path")!))).toEqual(["d.bmp"]);
});

test.each(["film.mp4", "song.mp3"])("%s beside the files waits to be played", async (name) => {
  await lookBeside(name);
  await showsBeside(`${HOME}\\${name}`);

  const player = beside()!.querySelector<HTMLMediaElement>("video, audio")!;
  expect([player.controls, player.autoplay]).toEqual([true, false]);
});

/// The window goes to the tray, or comes back from it.
const inTray = (hidden: boolean) => {
  Object.defineProperty(document, "hidden", { configurable: true, value: hidden });
  fireEvent(document, new Event("visibilitychange"));
};
afterEach(() => void Reflect.deleteProperty(document, "hidden"));

test("a video in Quick Look stops when the window is hidden, and stays so", async () => {
  const user = await look("film.mp4");
  await user.keyboard(" ");
  await shows(`${HOME}\\film.mp4`);
  const player = looking()!.querySelector("video")!;
  const [pause, play] = [vi.spyOn(player, "pause").mockReturnValue(), vi.spyOn(player, "play").mockResolvedValue()];

  inTray(true);
  expect(pause).toHaveBeenCalledTimes(1);

  inTray(false);
  expect(looking()!.querySelector("video")).toBe(player);
  expect(pause).toHaveBeenCalledTimes(1);
  expect(play).not.toHaveBeenCalled();
});

test("a sound beside the files stops when the window is hidden", async () => {
  await lookBeside("song.mp3");
  await showsBeside(`${HOME}\\song.mp3`);
  const pause = vi.spyOn(beside()!.querySelector("audio")!, "pause").mockReturnValue();

  inTray(true);

  expect(pause).toHaveBeenCalledTimes(1);
});

test("a video that was still on its way when the window was hidden does not play", async () => {
  const user = await look("film.mp4");
  inTray(true);
  await user.keyboard(" ");
  await shows(`${HOME}\\film.mp4`);
  const player = looking()!.querySelector("video")!;
  const pause = vi.spyOn(player, "pause").mockReturnValue();

  fireEvent.play(player);

  expect(pause).toHaveBeenCalledTimes(1);
});

test("text beside the files leaves the keyboard with the list", async () => {
  await readBeside("a.txt", "one\ntwo\n");

  expect(document.activeElement).toBe(filesList());
});

test.each(["Files", "Search"])("the keyboard a PDF beside the files takes goes back to where it was: %s", async (label) => {
  const user = await lookBeside("a.pdf");
  await showsBeside(`${HOME}\\a.pdf`);
  const had = screen.getByLabelText(label);
  await user.click(had);
  had.focus();

  // As the viewer does when it is clicked.
  beside()!.querySelector("iframe")!.focus();
  fireEvent.blur(window);

  await waitFor(() => expect(document.activeElement).toBe(had));
});

test("a click in the text gives it the keyboard, and Escape gives it back and keeps the search", async () => {
  texts[`${HOME}\\Docs\\report.txt`] = { text: "found", cut: false };
  const user = await look("a.jpg");
  await previewKey(user);
  await user.type(screen.getByLabelText("Search"), "rep");
  await waitFor(() => expect(beside()!.querySelector("pre")?.textContent).toBe("found"));
  const shown = beside()!.querySelector("pre")!;

  await user.click(shown);
  expect(document.activeElement).toBe(shown);
  await user.keyboard("{Escape}");

  expect(document.activeElement).toBe(filesList());
  expect((screen.getByLabelText("Search") as HTMLInputElement).value).toBe("rep");
});

test("the list has the keyboard when the text that had it goes", async () => {
  const { user, shown } = await readBeside("a.txt", "one");
  await user.click(shown);
  expect(document.activeElement).toBe(shown);

  gone = [`${HOME}\\a.txt`];
  outside = [`${HOME}\\b.jpg`];
  await emit("folder-changed", HOME);

  await showsBeside(`${HOME}\\b.jpg`);
  expect(document.activeElement).toBe(filesList());
});

test("the list has the keyboard when the player that had it goes", async () => {
  await lookBeside("a.mp4", "b.jpg");
  await showsBeside(`${HOME}\\a.mp4`);
  const video = beside()!.querySelector("video")!;
  // A click gives a real player the keyboard.
  video.tabIndex = -1;
  video.focus();

  gone = [`${HOME}\\a.mp4`];
  outside = [`${HOME}\\b.jpg`];
  await emit("folder-changed", HOME);

  await showsBeside(`${HOME}\\b.jpg`);
  expect(document.activeElement).toBe(filesList());
});

test("Escape in a full-screen video beside the files leaves full screen only", async () => {
  const user = await lookBeside("a.mp4");
  await showsBeside(`${HOME}\\a.mp4`);
  const video = beside()!.querySelector("video")!;
  video.tabIndex = -1;
  video.focus();
  let full: Element | null = video;
  const exitFullscreen = vi.fn(async () => void (full = null));
  Object.defineProperty(document, "fullscreenElement", { configurable: true, get: () => full });
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exitFullscreen });
  try {
    await user.keyboard("{Escape}");
    expect(exitFullscreen).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(video);

    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(filesList());
  } finally {
    Reflect.deleteProperty(document, "fullscreenElement");
    Reflect.deleteProperty(document, "exitFullscreen");
  }
});

test("the list has the keyboard when the text that had it is emptied, or the pane is closed", async () => {
  const path = `${HOME}\\a.txt`;
  const { user, shown } = await readBeside("a.txt", "one");
  await user.click(shown);

  texts[path] = { text: "", cut: false };
  changed[path] = 1700000000000;
  await emit("folder-changed", HOME);
  await waitFor(() => expect(beside()!.textContent).toContain("is empty"));
  expect(document.activeElement).toBe(filesList());

  texts[path] = { text: "two", cut: false };
  changed[path] = 1700000001000;
  await emit("folder-changed", HOME);
  await waitFor(() => expect(beside()!.querySelector("pre")?.textContent).toBe("two"));
  await user.click(beside()!.querySelector("pre")!);
  await previewKey(user);
  expect(beside()).toBeNull();
  expect(document.activeElement).toBe(filesList());
});

test("of two panes the preview shows the active one's file, and a click in it changes neither", async () => {
  texts[`${HOME}\\a.txt`] = { text: "one", cut: false };
  const user = await look("b.jpg", "a.txt");
  await splitKey(user);
  await pane("Right").findByText("b.jpg");
  // The left one is on b.jpg.
  await user.click(pane("Right").getByText("a.txt"));
  await user.click(screen.getByRole("button", { name: "Preview" }));
  await waitFor(() => expect(beside()!.querySelector("pre")).toBeTruthy());

  await user.click(beside()!.querySelector("pre")!);
  expect(rightPane()!.className).toContain("active");

  // Not on anything that takes the keyboard.
  fireEvent.mouseDown(pane("Left").getByRole("tablist"));
  await showsBeside(`${HOME}\\b.jpg`);
  expect(beside()!.querySelector("pre")).toBeNull();
  expect(rightPane()!.className).not.toContain("active");
});

test("the preview shows what is selected in the tab in front, search hits included", async () => {
  texts[`${HOME}\\Docs\\report.txt`] = { text: "found", cut: false };
  const user = await lookBeside("a.jpg", "b.jpg");
  await user.keyboard("{Control>}t{/Control}");
  await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
  const front = () => within(document.querySelector<HTMLElement>("section:not([hidden])")!);
  await user.click(await front().findByText("b.jpg"));
  await showsBeside(`${HOME}\\b.jpg`);

  await user.keyboard("{Control>}{Tab}{/Control}");
  await showsBeside(`${HOME}\\a.jpg`);

  await user.type(front().getByLabelText("Search"), "rep");
  await waitFor(() => expect(beside()!.textContent).toContain("found"));
});

test("while Quick Look is open the pane shows nothing, and Alt+P does nothing", async () => {
  const user = await lookBeside("a.mp4");
  await showsBeside(`${HOME}\\a.mp4`);

  await user.keyboard(" ");
  await shows(`${HOME}\\a.mp4`);
  expect(looking()!.querySelector("video")!.autoplay).toBe(true);
  expect(besideAsks()).toBeNull();
  await previewKey(user);
  expect(document.querySelector("aside")).toBeTruthy();

  await user.keyboard(" ");
  await showsBeside(`${HOME}\\a.mp4`);
  expect(document.activeElement).toBe(filesList());
});

test("the pane says so when nothing is selected", async () => {
  const user = await lookBeside("a.jpg");

  gone = [`${HOME}\\Docs`, `${HOME}\\notes.txt`];
  outside = [];
  await emit("folder-changed", HOME);

  await waitFor(() => expect(beside()!.textContent).toBe("Nothing is selected."));
  await user.click(screen.getByText("Nothing is selected."));
  expect(document.activeElement).toBe(filesList());
  await previewKey(user);
  expect(beside()).toBeNull();
});

test("a file changed on disk is shown anew beside the files", async () => {
  const path = `${HOME}\\a.jpg`;
  await lookBeside("a.jpg");
  await showsBeside(path);
  const version = () => new URL(beside()!.querySelector("img")!.src).searchParams.get("v");
  expect(version()).toBe("0");

  changed[path] = 1700000000000;
  await emit("folder-changed", HOME);

  await waitFor(() => expect(version()).toBe("1700000000000"));
});

test("the open preview pane is saved, and so is closing it", async () => {
  const user = await look("a.jpg");
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME])));

  await previewKey(user);
  await waitFor(() => expect(lastSaved()).toEqual({ ...onePane([HOME]), preview: true }));
  await previewKey(user);
  await waitFor(() => expect(lastSaved()).toEqual(onePane([HOME])));
});

test("a session with the preview pane open comes back with it", async () => {
  outside = [`${HOME}\\a.jpg`];
  session = { ...onePane([HOME]), preview: true };
  start();

  await showsBeside(`${HOME}\\a.jpg`);
  expect(screen.getByRole("button", { name: "Preview" }).getAttribute("aria-pressed")).toBe("true");
  await pause();
  expect(savedSessions).toEqual([]);
});

test("a session from before the preview pane starts without it", async () => {
  session = { split: false, active: 0, hidden: false, panes: [{ tabs: [HOME], views: ["details"], front: 0 }] };
  start();

  await screen.findByText("Docs");
  expect(beside()).toBeNull();
  // Nothing to put right: the session is not written again for it.
  await pause();
  expect(savedSessions).toEqual([]);
});

// Archives: opened like a folder, and read only.

const ZIP = `${HOME}\\a.zip`;
/** The home folder with `a.zip` in it, opened, and the list with the keyboard. */
async function inZip() {
  const user = await look("a.zip", "x.txt");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(address()).toBe(ZIP));
  return user;
}
const done = (cmd: string) => calls.filter(([one]) => one === cmd);

test("Enter and a double click go into an archive, and into a folder in it", async () => {
  const user = await look("a.zip");
  await user.dblClick(screen.getByText("a.zip"));
  await waitFor(() => expect(address()).toBe(ZIP));

  await user.keyboard("{Enter}");
  await waitFor(() => expect(address()).toBe(`${ZIP}\\in`));
  expect(screen.getByText("c.txt")).toBeTruthy();

  await user.click(screen.getByRole("button", { name: "Back" }));
  await waitFor(() => expect(address()).toBe(ZIP));
  expect(done("open_path")).toEqual([]);
});

test("Ctrl+Enter opens an archive with its own program", async () => {
  const user = await look("a.zip");

  await user.keyboard("{Control>}{Enter}{/Control}");

  await waitFor(() => expect(done("open_path")).toEqual([["open_path", ZIP]]));
  expect(address()).toBe(HOME);
});

test.each(["a.docx", "a.gz", "zip"])("%s is no archive: Enter opens it with its program", async (name) => {
  const user = await look(name);

  await user.keyboard("{Enter}");

  await waitFor(() => expect(done("open_path")).toEqual([["open_path", `${HOME}\\${name}`]]));
  expect(address()).toBe(HOME);
});

test.each(["a.7z", "A.RAR", "a.tar", "a.tgz", "a.tar.gz"])("%s is an archive", async (name) => {
  const user = await look(name);

  await user.keyboard("{Enter}");

  await waitFor(() => expect(done("list_dir")).toContainEqual(["list_dir", `${HOME}\\${name}`]));
  expect(done("open_path")).toEqual([]);
});

test("Up selects the folder or archive just left", async () => {
  const user = await look("0.txt", "a.zip");
  await user.dblClick(screen.getByText("a.zip"));
  await waitFor(() => expect(address()).toBe(ZIP));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(address()).toBe(`${ZIP}\\in`));

  await user.click(screen.getByRole("button", { name: "Up" }));
  await waitFor(() => expect(address()).toBe(ZIP));
  filesList().focus();
  await user.keyboard("{Backspace}");
  await waitFor(() => expect(address()).toBe(HOME));

  expect(picked()).toEqual(["a.zip"]);
});

test("in columns an archive shows beside its folder", async () => {
  const user = await look("a.zip");
  await columnsKey(user);

  await user.keyboard("{ArrowRight}");
  await waitFor(() => expect(address()).toBe(ZIP));
  await waitFor(() => expect(screen.getByLabelText(HOME).querySelector(".on-way")?.textContent).toBe("a.zip"));

  await user.keyboard("{ArrowLeft}");
  await waitFor(() => expect(address()).toBe(HOME));
});

test.each([
  ["Delete", "{Delete}"],
  ["F2", "{F2}"],
  ["Ctrl+X", "{Control>}x{/Control}"],
  ["Ctrl+V", "{Control>}v{/Control}"],
  ["Ctrl+Shift+X", "{Control>}{Shift>}x{/Shift}{/Control}"],
  ["Ctrl+Shift+N", "{Control>}{Shift>}n{/Shift}{/Control}"],
])("%s in an archive changes nothing and says why", async (_, key) => {
  const user = await inZip();
  const before = calls.length;

  await user.keyboard(key);

  expect(screen.getByRole("alert").textContent).toContain("read only");
  expect(screen.queryByLabelText("New name")).toBeNull();
  await pause();
  expect(calls.slice(before)).toEqual([]);
});

test("Ctrl+C in an archive copies what is selected, folders too", async () => {
  const user = await inZip();

  await user.keyboard("{Control>}a{/Control}{Control>}c{/Control}");

  await waitFor(() => expect(done("copy")).toEqual([["copy", [["in", "b.jpg", "inner.zip"].map((name) => `${ZIP}\\${name}`), false]]]));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("Ctrl+Shift+C in an archive copies into the other pane's folder, and says why if it cannot", async () => {
  const user = await inZip();
  await user.keyboard("{Control>}{Shift>}s{/Shift}{/Control}");
  await waitFor(() => expect(paneFront("Right").getByText("b.jpg")).toBeTruthy());
  // The new pane goes up, out of the archive.
  act(() => paneFront("Right").getByRole("button", { name: "Up" }).click());
  await waitFor(() => expect(paneFront("Right").getByText("x.txt")).toBeTruthy());
  await user.click(paneFront("Left").getByText("b.jpg"));

  await sendKey(user, "c");

  await waitFor(() => expect(sent).toEqual([[[`${ZIP}\\b.jpg`], HOME, false]]));
  expect(paneFront("Left").queryByRole("alert")).toBeNull();

  sendFails = "Not everything was copied out of the archive.";
  await sendKey(user, "c");

  expect((await paneFront("Left").findByRole("alert")).textContent).toBe(sendFails);
});

test("the keys act as usual on what a search from an archive finds", async () => {
  const user = await inZip();
  await user.type(screen.getByLabelText("Search"), "rep");
  await user.click(await screen.findByText("report.txt"));
  filesList().focus();

  await user.keyboard("{Delete}");

  await waitFor(() => expect(done("delete").length + gone.length).toBeGreaterThan(0));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("entries in an archive have their type's icon and no thumbnail", async () => {
  const user = await inZip();
  const asks = (name: string) => {
    const img = screen.getByText(name).closest("tr, .cell")!.querySelector("img")!;
    return Object.fromEntries(new URL(img.getAttribute("src")!).searchParams);
  };
  expect(asks("in")).toEqual({ folder: "1", size: "16" });
  expect(asks("b.jpg")).toEqual({ type: "jpg", size: "16" });

  await gridKey(user);
  await new Promise((wait) => setTimeout(wait, 200));
  expect(asks("b.jpg")).toEqual({ type: "jpg", size: "96" });

  await user.click(screen.getByText("b.jpg"));
  filesList().focus();
  await user.keyboard(" ");
  await shows("C:\\copies\\1\\b.jpg");
});

test("a type whose icon cannot be had shows the plain one", async () => {
  await inZip();
  const img = screen.getByText("b.jpg").closest("tr")!.querySelector("img")!;

  fireEvent.error(img);

  expect(img.src).toMatch(/^data:/);
});

test("a tab in an archive is saved and comes back in it", async () => {
  await inZip();
  await waitFor(() => expect(lastSaved()).toEqual(onePane([ZIP])));
  cleanup();

  session = onePane([`${ZIP}\\in`]);
  start();
  await waitFor(() => expect(address()).toBe(`${ZIP}\\in`));
  cleanup();

  // The archive is gone since.
  gone = [ZIP, `${ZIP}\\in`];
  start();
  await waitFor(() => expect(address()).toBe(HOME));
});

test("when the open folder and the one above it are gone, the nearest one left opens", async () => {
  const user = await inZip();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(address()).toBe(`${ZIP}\\in`));

  gone = [ZIP, `${ZIP}\\in`];
  outside = [`${HOME}\\x.txt`];
  await user.keyboard("{F5}");

  await waitFor(() => expect(address()).toBe(HOME));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a folder that no longer lists says so while the one above it is slow to answer", async () => {
  const user = await inZip();
  let answer = () => {};
  slow[HOME] = new Promise((done) => (answer = done));

  gone = [ZIP];
  await user.keyboard("{F5}");

  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("cannot find the path"));
  answer();
  await waitFor(() => expect(address()).toBe(HOME));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a path into an archive can be typed", async () => {
  const user = await look("a.zip");
  await user.clear(screen.getByLabelText("Address"));

  await user.type(screen.getByLabelText("Address"), `${ZIP}\\in{Enter}`);

  expect(await screen.findByText("c.txt")).toBeTruthy();
});

const COPY = "C:\\copies\\1";
/** `inZip`, with these files in the archive instead, the first one selected. */
async function packedFiles(...names: string[]) {
  const kept = disk[ZIP] as { entries: unknown[] };
  disk[ZIP] = { ...kept, entries: names.map((name) => ({ ...file(name, `${ZIP}\\${name}`), packed: true })) };
  try {
    return await inZip();
  } finally {
    disk[ZIP] = kept;
  }
}

test.each(["a.jpg", "a.mp4", "a.mp3", "a.pdf"])("Space shows %s in an archive, from a copy", async (name) => {
  const user = await packedFiles(name);
  await user.keyboard(" ");

  await shows(`${COPY}\\${name}`);
  expect(looking()!.querySelector(".name")!.textContent).toBe(name);
  expect(done("unpack")).toEqual([["unpack", `${ZIP}\\${name}`]]);
});

test("text in an archive shows, in Quick Look and beside the files", async () => {
  texts[`${COPY}\\a.txt`] = { text: "packed words", cut: false };
  const user = await packedFiles("a.txt");
  await user.keyboard(" ");
  await waitFor(() => expect(looking()!.querySelector("pre")?.textContent).toBe("packed words"));
  await user.keyboard(" ");

  await previewKey(user);
  await waitFor(() => expect(beside()!.querySelector("pre")?.textContent).toBe("packed words"));
});

test("a copy that comes after the selection moved on is not shown", async () => {
  let answer = () => {};
  slow[`copy of ${ZIP}\\a.jpg`] = new Promise((ready) => (answer = ready));
  const user = await packedFiles("a.jpg", "b.jpg");
  await user.keyboard(" ");
  await waitFor(() => expect(done("unpack")).toHaveLength(1));
  expect(looking()!.textContent).toContain("Reading the archive");
  expect(lookedAt()).toBeNull();

  await user.keyboard("{ArrowDown}");
  await shows(`${COPY}\\b.jpg`);
  answer();
  await pause();
  expect(lookedAt()).toBe(`${COPY}\\b.jpg`);
});

test("a file that cannot be had from an archive says why", async () => {
  unpackFails = "This file is too large to be shown from an archive.";
  const user = await packedFiles("a.jpg");
  await user.keyboard(" ");

  await waitFor(() => expect(looking()!.textContent).toContain("too large"));
  expect(looking()!.textContent).toContain("a.jpg");
  expect(looking()!.textContent).toContain("12B");
  expect(looking()!.textContent).not.toContain("Reading");
  expect(looking()!.querySelector("img")!.getAttribute("src")).toContain("type=jpg");
});

test("files passed on the way in an archive, and types not previewed, are not copied out", async () => {
  const user = await packedFiles("a.exe", "b.jpg", "c.zip", "d.jpg");
  await user.keyboard(" ");
  await pause();
  expect(looking()!.textContent).toContain("a.exe");

  for (let i = 0; i < 3; i++) {
    fireEvent.keyDown(looking()!, { key: "ArrowDown", repeat: i > 0 });
    await new Promise((wait) => setTimeout(wait, 30));
  }

  await shows(`${COPY}\\d.jpg`);
  expect(done("unpack")).toEqual([["unpack", `${ZIP}\\d.jpg`]]);
});

test.each(["{Enter}", "{Control>}{Enter}{/Control}"])("%s on a file in an archive opens it, an archive too", async (key) => {
  const user = await packedFiles("a.txt", "inner.zip");
  await user.keyboard(key);
  await user.keyboard(`{ArrowDown}${key}`);

  await waitFor(() => expect(done("open_path")).toEqual([["open_path", `${ZIP}\\a.txt`], ["open_path", `${ZIP}\\inner.zip`]]));
  expect(address()).toBe(ZIP);
});

test("a file in an archive that cannot be opened says so", async () => {
  openFails = "It cannot be read.";
  const user = await packedFiles("a.txt");

  await user.keyboard("{Enter}");

  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("cannot be read"));
});

test("text in an archive that was replaced is taken out of it again", async () => {
  const path = `${ZIP}\\a.txt`;
  texts[`${COPY}\\a.txt`] = { text: "old words", cut: false };
  const user = await packedFiles("a.txt");
  await user.keyboard(" ");
  await waitFor(() => expect(looking()!.querySelector("pre")?.textContent).toBe("old words"));

  const kept = disk[ZIP];
  disk[ZIP] = { ...(kept as object), entries: [{ ...file("a.txt", path), packed: true, modifiedMs: 1700000000000 }] };
  texts[`${COPY}\\a.txt`] = { text: "new words", cut: false };
  await user.keyboard("{F5}");
  try {
    await waitFor(() => expect(done("unpack")).toEqual([["unpack", path], ["unpack", path]]));
    await waitFor(() => expect(looking()!.querySelector("pre")?.textContent).toBe("new words"));
  } finally {
    disk[ZIP] = kept;
  }
});

test("an answer for the archive before it was replaced comes too late", async () => {
  const path = `${ZIP}\\a.txt`;
  texts[`${COPY}\\a.txt`] = { text: "new words", cut: false };
  let refuse = (_: string) => {};
  slow[`copy of ${path}`] = new Promise((_, no) => (refuse = no));
  const user = await packedFiles("a.txt");
  await user.keyboard(" ");
  await waitFor(() => expect(done("unpack")).toHaveLength(1));

  const kept = disk[ZIP];
  disk[ZIP] = { ...(kept as object), entries: [{ ...file("a.txt", path), packed: true, modifiedMs: 1700000000000 }] };
  delete slow[`copy of ${path}`];
  await user.keyboard("{F5}");
  try {
    await waitFor(() => expect(looking()!.querySelector("pre")?.textContent).toBe("new words"));
    refuse("It is gone.");
    await pause();
    expect(looking()!.textContent).not.toContain("It is gone");
  } finally {
    disk[ZIP] = kept;
  }
});

test("going up brings the folder left into view in a long list", async () => {
  outside = Array.from({ length: 200 }, (_, n) => `${HOME}\\${n}.txt`);
  session = { split: false, active: 0, hidden: false, preview: false, panes: [{ tabs: [`${HOME}\\Docs`], views: ["grid"], front: 0 }] };
  const user = start();
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));

  await user.click(screen.getByText("Up"));

  await waitFor(() => expect(address()).toBe(HOME));
  await waitFor(() => expect(filesList().scrollTop).toBeGreaterThan(0));
});

/// The search box asks for an entry to be shown.
const askFor = (folder: string, at: string | null) => act(() => emit("show-entry", [folder, at]));

test("an entry asked for shows selected in a tab of its own", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));

  await askFor(HOME, `${HOME}\\notes.txt`);

  const front = () => within(document.querySelector<HTMLElement>("section:not([hidden])")!);
  await waitFor(() => expect(front().getByText("notes.txt").closest("tr")!.className).toBe("selected"));
  expect((front().getByLabelText("Address") as HTMLInputElement).value).toBe(HOME);
  expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Docs", "me"]);
  expect(document.activeElement).toBe(front().getByLabelText("Files"));
});

test("with two panes an entry asked for shows in the active one only", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.keyboard("{Control>}{Shift>}s{/Shift}{/Control}");
  await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));

  await askFor(`${HOME}\\Docs`, null);

  await waitFor(() => expect(within(screen.getByRole("group", { name: "Right pane" })).getAllByRole("tab")).toHaveLength(2));
  expect(within(screen.getByRole("group", { name: "Left pane" })).getAllByRole("tab")).toHaveLength(1);
});

test("Quick Look closes when another entry is asked for", async () => {
  const user = await look("film.mp4");
  await user.keyboard(" ");
  await shows(`${HOME}\\film.mp4`);

  await askFor(`${HOME}\\Docs`, null);

  await waitFor(() => expect(looking()).toBeNull());
  await waitFor(() => expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["me", "Docs"]));
});

// Sorting. As the core lists it: folders first, then by name.
const SORT = "C:\\sort";
const of = (name: string, modifiedMs: number, size?: number) => ({
  name,
  path: `${SORT}\\${name}`,
  isDir: size === undefined,
  size: size ?? 0,
  modifiedMs,
});
disk[SORT] = {
  path: SORT,
  parent: "C:\\",
  entries: [of("old", 5), of("sub", 8), of("a.txt", 3, 5), of("b.txt", 1, 9), of("c.txt", 2, 5)],
};
disk[`${SORT}\\sub`] = {
  path: `${SORT}\\sub`,
  parent: SORT,
  entries: [of("sub\\x.txt", 1, 1), of("sub\\y.txt", 2, 2)].map((e) => ({ ...e, name: baseName(e.path) })),
};
finds.mix = { hits: [of("c.txt", 2, 5), of("b.txt", 1, 9), of("a.txt", 3, 5)], truncated: false };

/// Opens the app on that folder, with the keyboard in its list.
async function sorting() {
  session = { split: false, active: 0, panes: [{ tabs: [SORT], views: ["details"], front: 0 }] };
  const user = start();
  await screen.findByText("b.txt");
  act(() => filesList().focus());
  return user;
}
const inRows = () => [...filesList().querySelectorAll("td.name")].map((td) => td.textContent);
const pickedRows = () => [...filesList().querySelectorAll(".selected .name")].map((name) => name.textContent);
const header = (name: string) => front().getByRole("button", { name }) as HTMLButtonElement;
const sortOf = (name: string) => header(name).closest("th")!.getAttribute("aria-sort");
const sortKey = (digit: number) =>
  fireEvent.keyDown(filesList(), { key: "!", code: `Digit${digit}`, ctrlKey: true, shiftKey: true });

test("a click on Size sorts by size, the largest first, and a second one turns it round", async () => {
  const user = await sorting();
  expect([sortOf("Name"), sortOf("Size")]).toEqual(["ascending", null]);

  await user.click(header("Size"));
  expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]);
  expect([sortOf("Name"), sortOf("Size")]).toEqual([null, "descending"]);

  // Files of one size stay in order of name, both ways.
  await user.click(header("Size"));
  expect(inRows()).toEqual(["old", "sub", "a.txt", "c.txt", "b.txt"]);
  expect(sortOf("Size")).toBe("ascending");
  // Sorted by what is there: the folder is not read again.
  expect(listings()).toBe(1);
});

test("a click on Modified sorts by date, the newest first, folders among themselves", async () => {
  const user = await sorting();

  await user.click(header("Modified"));
  expect(inRows()).toEqual(["sub", "old", "a.txt", "c.txt", "b.txt"]);

  await user.click(header("Modified"));
  expect(inRows()).toEqual(["old", "sub", "b.txt", "c.txt", "a.txt"]);
});

test("a click on Name turns the names round, folders still first, and goes back to them", async () => {
  const user = await sorting();

  await user.click(header("Name"));
  expect(inRows()).toEqual(["sub", "old", "c.txt", "b.txt", "a.txt"]);

  await user.click(header("Size"));
  await user.click(header("Name"));
  expect(inRows()).toEqual(["old", "sub", "a.txt", "b.txt", "c.txt"]);
});

test("another order keeps the entries selected, and the list the keyboard", async () => {
  const user = await sorting();
  await user.click(screen.getByText("c.txt"));
  await user.keyboard("{Control>}");
  await user.click(screen.getByText("a.txt"));
  await user.keyboard("{/Control}");

  // `b.txt` comes to the row `a.txt` had.
  await user.click(header("Size"));

  expect(pickedRows()).toEqual(["a.txt", "c.txt"]);
  expect(document.activeElement).toBe(filesList());
  await user.keyboard("{Control>}c{/Control}");
  await waitFor(() => expect(calls).toContainEqual(["copy", [[`${SORT}\\a.txt`, `${SORT}\\c.txt`], false]]));
  // The keyboard is on the entry it was on.
  await user.keyboard("{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${SORT}\\a.txt`]));
});

test("with nothing selected by hand, another order starts at its first entry", async () => {
  // Else a click on Size would show where the first name went, not the largest.
  const user = await sorting();
  await user.click(header("Modified"));
  expect(pickedRows()).toEqual(["sub"]);

  // Moved to with the keyboard: that is by hand.
  await user.keyboard("{ArrowDown}{ArrowDown}");
  expect(pickedRows()).toEqual(["a.txt"]);
  await user.click(header("Size"));
  expect(pickedRows()).toEqual(["a.txt"]);

  // A folder opened is not.
  await user.dblClick(screen.getByText("sub"));
  await waitFor(() => expect(inRows()).toEqual(["y.txt", "x.txt"]));
  await user.click(header("Size"));
  expect(pickedRows()).toEqual(["x.txt"]);
});

test("a folder listed again comes in the order chosen, the selection kept", async () => {
  const user = await sorting();
  await user.click(header("Modified"));
  await user.click(screen.getByText("c.txt"));

  outside.push(`${SORT}\\new.txt`);
  changed[`${SORT}\\new.txt`] = 9;
  await act(() => emit("folder-changed", SORT));
  await waitFor(() => expect(inRows()).toEqual(["sub", "old", "new.txt", "a.txt", "c.txt", "b.txt"]));
  expect(pickedRows()).toEqual(["c.txt"]);

  outside.push(`${SORT}\\mid.txt`);
  changed[`${SORT}\\mid.txt`] = 2.5;
  fireEvent.keyDown(window, { key: "F5" });
  await waitFor(() => expect(inRows()).toEqual(["sub", "old", "new.txt", "a.txt", "mid.txt", "c.txt", "b.txt"]));
  expect(pickedRows()).toEqual(["c.txt"]);
});

test("a file renamed in a sorted folder is selected in its place there", async () => {
  const user = await sorting();
  await user.click(header("Modified"));
  await user.click(screen.getByText("b.txt"));

  await user.keyboard("{F2}");
  await user.clear(field());
  await user.keyboard("0.txt{Enter}");

  await waitFor(() => expect(inRows()).toEqual(["sub", "old", "a.txt", "c.txt", "0.txt"]));
  expect(pickedRows()).toEqual(["0.txt"]);
});

test("the order holds in the next folder, and Up selects the one just left", async () => {
  const user = await sorting();
  await user.click(header("Name"));

  await user.dblClick(screen.getByText("sub"));
  await waitFor(() => expect(inRows()).toEqual(["y.txt", "x.txt"]));

  await user.keyboard("{Backspace}");
  await waitFor(() => expect(inRows()).toEqual(["sub", "old", "c.txt", "b.txt", "a.txt"]));
  expect(pickedRows()).toEqual(["sub"]);
});

test("the grid and the columns are in the order chosen, those beside too", async () => {
  const user = await sorting();
  await user.click(header("Name"));

  await gridKey(user);
  expect(cellNames()).toEqual(["sub", "old", "c.txt", "b.txt", "a.txt"]);

  await columnsKey(user);
  await waitFor(() => expect(colRows(own()).map(rowName)).toEqual(["sub", "old", "c.txt", "b.txt", "a.txt"]));
  await user.keyboard("{ArrowRight}");
  await waitFor(() => expect(shownCols().slice(1)).toEqual([
    [SORT, ["sub", "old", "c.txt", "b.txt", "a.txt"]],
    [`${SORT}\\sub`, ["y.txt", "x.txt"]],
  ]));
});

test("a new tab takes the order of the one it is opened from, and then has its own", async () => {
  const user = await sorting();
  await user.click(header("Size"));

  await user.click(screen.getByRole("button", { name: "New tab" }));
  await waitFor(() => expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]));
  await user.click(header("Name"));
  expect(inRows()).toEqual(["old", "sub", "a.txt", "b.txt", "c.txt"]);

  await user.click(screen.getAllByRole("tab")[0]);
  expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]);
  expect(sortOf("Size")).toBe("descending");
});

test("search hits are not sorted, and leave the folder's order alone", async () => {
  const user = await sorting();
  await user.click(header("Size"));

  await user.type(front().getByLabelText("Search"), "mix");
  await waitFor(() => expect(filesList().querySelectorAll(".where")).toHaveLength(3));
  const hits = inRows();
  expect(hits[0]).toContain("c.txt");
  expect([header("Name").disabled, header("Modified").disabled, header("Size").disabled]).toEqual([true, true, true]);
  expect(filesList().querySelector("[aria-sort]")).toBeNull();
  sortKey(1);
  expect(inRows()).toEqual(hits);

  await user.keyboard("{Escape}");
  await waitFor(() => expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]));
  // Nothing is selected by hand in the folder one comes back to.
  await user.click(header("Modified"));
  expect(pickedRows()).toEqual(["sub"]);
});

test("Enter and Space on a header sort, and open nothing", async () => {
  const user = await sorting();

  act(() => header("Size").focus());
  await user.keyboard("{Enter}");
  expect(sortOf("Size")).toBe("descending");

  act(() => header("Size").focus());
  await user.keyboard(" ");
  expect(sortOf("Size")).toBe("ascending");
  expect(looking()).toBeNull();
  expect(listings()).toBe(1);
  expect(address()).toBe(SORT);
});

test("Ctrl+Shift+1, 2 and 3 sort by name, date and size, in every view", async () => {
  const user = await sorting();

  sortKey(2);
  expect(sortOf("Modified")).toBe("descending");
  sortKey(3);
  expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]);
  sortKey(1);
  expect(inRows()).toEqual(["old", "sub", "a.txt", "b.txt", "c.txt"]);

  await gridKey(user);
  // Without a height every row is out of view, and is scrolled to.
  fourAcross();
  sortKey(2);
  expect(cellNames()).toEqual(["sub", "old", "a.txt", "c.txt", "b.txt"]);

  sortKey(3);
  await columnsKey(user);
  await waitFor(() => expect(colRows(own()).map(rowName)).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]));
  sortKey(3);
  expect(colRows(own()).map(rowName)).toEqual(["old", "sub", "a.txt", "c.txt", "b.txt"]);
});

test("a tab's order is saved with the session, each tab with its own", async () => {
  const user = await sorting();

  await user.click(header("Size"));
  const bySize = { by: "size", down: true };
  await waitFor(() => expect(lastSaved()).toEqual(onePane([SORT], 0, ["details"], [bySize])));

  await user.click(screen.getByRole("button", { name: "New tab" }));
  await waitFor(() => expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]));
  await user.click(header("Modified"));
  await user.click(header("Modified"));
  const oldestFirst = { by: "modified", down: false };
  await waitFor(() => expect(lastSaved()).toEqual(onePane([SORT, SORT], 1, undefined, [bySize, oldestFirst])));
});

test("the tabs of the last session come back in their orders", async () => {
  session = onePane([SORT, SORT], 0, undefined, [{ by: "size", down: true }, { by: "modified", down: false }]);
  const user = start();

  await waitFor(() => expect(inRows()).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]));
  expect(sortOf("Size")).toBe("descending");

  await user.click(screen.getAllByRole("tab")[1]);
  expect(inRows()).toEqual(["old", "sub", "b.txt", "c.txt", "a.txt"]);
  expect(sortOf("Modified")).toBe("ascending");
  // Only the tab in front has changed.
  await waitFor(() => expect(lastSaved()).toEqual({ ...(session as object), panes: [{ ...onePane([SORT, SORT], 1).panes[0], orders: [{ by: "size", down: true }, { by: "modified", down: false }] }] }));
});

test("two panes come back each with its tabs' orders", async () => {
  const pane = (order: unknown) => ({ tabs: [SORT], views: ["details"], orders: [order], front: 0 });
  session = { split: true, active: 0, panes: [pane({ by: "size", down: true }), pane({ by: "name", down: true })] };
  start();

  const rowsOf = (name: string) =>
    [...screen.getByRole("group", { name }).querySelectorAll("td.name")].map((td) => td.textContent);
  await waitFor(() => expect(rowsOf("Left pane")).toEqual(["old", "sub", "b.txt", "a.txt", "c.txt"]));
  await waitFor(() => expect(rowsOf("Right pane")).toEqual(["sub", "old", "c.txt", "b.txt", "a.txt"]));
});

test("a session saved before orders opens every tab by name", async () => {
  // As the core answers for such a file: no orders.
  session = { split: false, active: 0, hidden: false, preview: false, panes: [{ tabs: [SORT], views: ["details"], orders: null, front: 0 }] };
  start();

  await waitFor(() => expect(inRows()).toEqual(["old", "sub", "a.txt", "b.txt", "c.txt"]));
  expect(sortOf("Name")).toBe("ascending");
  // Its file is left as it is until something changes.
  await new Promise((r) => setTimeout(r, 50));
  expect(savedSessions).toEqual([]);
});

test("an order the app does not know opens by name, and the tabs keep their own orders", async () => {
  // The second tab is no folder and is dropped; its order goes with it.
  session = onePane([SORT, 5, SORT, SORT], 0, undefined, [{ by: "colour", down: true }, byName, { by: "size", down: true }, 7]);
  const user = start();

  const tabs = [
    ["old", "sub", "a.txt", "b.txt", "c.txt"],
    ["old", "sub", "b.txt", "a.txt", "c.txt"],
    ["old", "sub", "a.txt", "b.txt", "c.txt"],
  ];
  await waitFor(() => expect(tabNames()).toHaveLength(3));
  for (const [at, rows] of tabs.entries()) {
    await user.click(screen.getAllByRole("tab")[at]);
    await waitFor(() => expect(inRows()).toEqual(rows));
  }
});

// Dragging files in. The core says where the mouse is; what is there is the
// page's to find, which the test page cannot: it is told.
const dragOver = async (element: Element | null, name = "drag-over", number = 0) => {
  document.elementFromPoint = () => element;
  await emit(name, { x: 10, y: 10, number });
};
const dropOn = async (element: Element | null, number = 1) => {
  await dragOver(element);
  await dragOver(element, "drag-drop", number);
};
const marks = () => [...document.querySelectorAll("[data-dropping]")];
const lastAim = () => aimed[aimed.length - 1];
const whyNot = () => document.querySelector<HTMLElement>("[data-why]")?.dataset.why ?? null;

test("a drag over a folder's row aims at it, and elsewhere at the open folder", async () => {
  start();
  const folder = (await screen.findByText("Docs")).closest("tr")!;

  await dragOver(screen.getByText("Docs"));
  await waitFor(() => expect(aimed).toEqual([`${HOME}\\Docs`]));
  expect(marks()).toEqual([folder]);

  // Still there: the core is not told again.
  await dragOver(folder);
  expect(aimed).toHaveLength(1);

  await dragOver(screen.getByText("notes.txt"));
  await waitFor(() => expect(lastAim()).toBe(HOME));
  expect(marks()).toEqual([screen.getByRole("tabpanel")]);
  await dragOver(filesList());
  expect(aimed).toEqual([`${HOME}\\Docs`, HOME]);
});

test("a drag aims at a folder's cell in the grid", async () => {
  session = onePane([HOME], 0, ["grid"]);
  start();

  await dragOver(await screen.findByText("Docs"));

  await waitFor(() => expect(aimed).toEqual([`${HOME}\\Docs`]));
  expect(marks()).toEqual([screen.getByText("Docs").closest(".cell")]);
});

test("in the columns a drag aims at the folder under it, or the column's own", async () => {
  session = onePane([HOME], 0, ["columns"]);
  start();
  await waitFor(() => expect(cols().length).toBeGreaterThan(2));
  const [drive, users] = cols();

  await dragOver(within(drive as HTMLElement).getByText("Users"));
  await waitFor(() => expect(lastAim()).toBe("C:\\Users"));
  await dragOver(drive);
  await waitFor(() => expect(lastAim()).toBe("C:\\"));
  await dragOver(within(users as HTMLElement).getByText("me"));
  await waitFor(() => expect(lastAim()).toBe(HOME));
  await dragOver(screen.getByText("Docs"));
  await waitFor(() => expect(lastAim()).toBe(`${HOME}\\Docs`));
  await dragOver(screen.getByText("notes.txt"));
  await waitFor(() => expect(lastAim()).toBe(HOME));
});

test("a drag aims at nothing outside the folders, or while a preview covers them", async () => {
  const user = start();
  await dragOver(await screen.findByText("notes.txt"));
  await waitFor(() => expect(lastAim()).toBe(HOME));

  await dragOver(document.body);
  await waitFor(() => expect(lastAim()).toBeNull());
  expect(marks()).toEqual([]);

  await dragOver(screen.getByText("notes.txt"));
  await waitFor(() => expect(lastAim()).toBe(HOME));
  await user.click(screen.getByText("notes.txt"));
  await user.keyboard(" ");
  await dragOver(await screen.findByRole("dialog"));
  await waitFor(() => expect(lastAim()).toBeNull());
});

test("files are dropped into the pane under the mouse, not the active one", async () => {
  session = {
    split: true,
    active: 0,
    panes: [
      { tabs: ["C:\\Users"], views: ["details"], front: 0 },
      { tabs: [`${HOME}\\Docs`], views: ["details"], front: 0 },
    ],
  };
  start();
  await waitFor(() => expect(paneAddress("Right")).toBe(`${HOME}\\Docs`));
  await waitFor(() => expect(paneAddress("Left")).toBe("C:\\Users"));

  await dragOver(paneList("Right"));
  await waitFor(() => expect(aimed).toEqual([`${HOME}\\Docs`]));
  await dragOver(paneList("Right"), "drag-drop", 7);

  await waitFor(() => expect(droppedInto).toEqual([`${HOME}\\Docs`]));
  expect(drops).toEqual([7]);
  // And shows there.
  await waitFor(() => expect(paneFront("Right").getByText("pasted.txt")).toBeTruthy());
  expect(marks()).toEqual([]);
});

test("files dropped on a folder's row go into it", async () => {
  start();
  const row = await screen.findByText("Docs");

  await dropOn(row);

  await waitFor(() => expect(droppedInto).toEqual([`${HOME}\\Docs`]));
  expect(address()).toBe(HOME);
});

test("files let go just beside the folders are still fetched, once", async () => {
  // The cursor still showed the folder: the core has taken them.
  session = { split: true, active: 0, panes: [onePane([HOME, "C:\\"]).panes[0], onePane([HOME]).panes[0]] };
  start();
  await waitFor(() => expect(paneAddress("Left")).toBe(HOME));
  await waitFor(() => expect(paneAddress("Right")).toBe(HOME));
  await dragOver(paneList("Left"));

  await dragOver(document.body, "drag-drop", 3);

  await waitFor(() => expect(drops).toEqual([3]));
  await new Promise((r) => setTimeout(r, 20));
  expect(drops).toEqual([3]);
});

test("only the tab in front fetches what is dropped on its pane", async () => {
  session = onePane([HOME, "C:\\Users"], 1);
  const user = start();
  await waitFor(() => expect(frontAddress()).toBe("C:\\Users"));
  await user.click(screen.getAllByRole("tab")[0]);
  await waitFor(() => expect(frontAddress()).toBe(HOME));

  await dropOn(screen.getByText("notes.txt"));

  await waitFor(() => expect(droppedInto).toEqual([HOME]));
  await new Promise((r) => setTimeout(r, 20));
  expect(drops).toHaveLength(1);
});

test("a drag is followed in a page that is zoomed", async () => {
  start();
  const row = await screen.findByText("Docs");
  const asked: number[][] = [];
  document.elementFromPoint = (x, y) => (asked.push([x, y]), row);
  vi.stubGlobal("devicePixelRatio", 2);

  await emit("drag-over", { x: 100, y: 60, number: 0 });

  vi.unstubAllGlobals();
  expect(asked).toEqual([[50, 30]]);
});

test("a drop that fails says why in its pane", async () => {
  dropFails = "The disk is full.";
  session = {
    split: true,
    active: 0,
    panes: [{ tabs: [HOME], views: ["details"], front: 0 }, { tabs: [`${HOME}\\Docs`], views: ["details"], front: 0 }],
  };
  start();
  await waitFor(() => expect(paneAddress("Right")).toBe(`${HOME}\\Docs`));

  await dropOn(paneList("Right"));

  await waitFor(() => expect(paneFront("Right").getByRole("alert").textContent).toBe("The disk is full."));
  expect(paneFront("Left").queryByRole("alert")).toBeNull();
});

test("a second drop waits for the first: it is refused, and says so", async () => {
  let done = () => {};
  slow.drop = new Promise((resolve) => (done = resolve));
  start();
  const row = await screen.findByText("Docs");
  await dropOn(row);
  await waitFor(() => expect(droppedInto).toHaveLength(1));

  await dropOn(row, 2);

  expect((await screen.findByRole("alert")).textContent).toContain("again");
  expect(droppedInto).toHaveLength(1);
  done();
});

test("a drag over search hits is refused, and the pane says why", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByRole("searchbox"), "doc");
  await waitFor(() => expect(inRows()[0]).toContain(`${HOME}\\Docs`));

  // Not into the folder found, either.
  await dragOver(filesList().querySelector("td.name"));

  await waitFor(() => expect(whyNot()).toMatch(/search/i));
  expect(aimed.filter(Boolean)).toEqual([]);

  // Nor does it stay for what is beside the pane.
  await dragOver(document.body);
  expect(whyNot()).toBeNull();
  await dragOver(filesList());
  expect(whyNot()).not.toBeNull();

  await dragOver(null, "drag-leave");
  expect(whyNot()).toBeNull();
});

test("a folder the core refuses says why while the drag is over it", async () => {
  refuses[HOME] = "An archive is read only";
  start();
  await screen.findByText("Docs");

  await dragOver(screen.getByText("notes.txt"));
  await waitFor(() => expect(whyNot()).toBe("An archive is read only"));

  await dragOver(screen.getByText("Docs"));
  expect(whyNot()).toBeNull();
});

test("a refusal that comes late is not shown for another folder", async () => {
  let answer = () => {};
  slow[`aim ${HOME}`] = new Promise((resolve) => (answer = resolve));
  refuses[HOME] = "An archive is read only";
  start();
  await dragOver(await screen.findByText("notes.txt"));
  await waitFor(() => expect(aimed).toEqual([HOME]));
  await dragOver(screen.getByText("Docs"));

  answer();

  // Told in turn, so that the last one told is the one that counts.
  await waitFor(() => expect(aimed).toEqual([HOME, `${HOME}\\Docs`]));
  expect(whyNot()).toBeNull();
});

test("a drag that leaves takes its mark with it, and the next one starts afresh", async () => {
  start();
  const row = await screen.findByText("Docs");
  await dragOver(row);
  await waitFor(() => expect(marks()).toHaveLength(1));

  await dragOver(null, "drag-leave");
  expect(marks()).toEqual([]);
  expect(droppedInto).toEqual([]);

  // The core has forgotten the folder: it is told again.
  await dragOver(row);
  await waitFor(() => expect(aimed).toEqual([`${HOME}\\Docs`, `${HOME}\\Docs`]));
});

// Dragging files out: pressed on an element, and moved `by` pixels.
const dragFrom = (element: Element, by = 10, button = 0) => {
  fireEvent.mouseDown(element, { button, buttons: button === 0 ? 1 : 2, clientX: 50, clientY: 50 });
  fireEvent.mouseMove(element, { buttons: button === 0 ? 1 : 2, clientX: 50 + by, clientY: 50 });
};
const inSort = (...names: string[]) => names.map((name) => `${SORT}\\${name}`);

for (const view of ["details", "grid", "columns"]) {
  test(`dragging a selected entry takes all that are selected, in ${view}`, async () => {
    if (view === "grid") fourAcross();
    session = onePane([SORT], 0, [view]);
    const user = start();
    await user.click(await screen.findByText("a.txt"));
    await user.keyboard("{Control>}");
    await user.click(screen.getByText("c.txt"));
    await user.keyboard("{/Control}");

    dragFrom(screen.getByText("a.txt"));

    await waitFor(() => expect(draggedOut).toEqual([inSort("a.txt", "c.txt")]));
  });

  test(`dragging an entry that is not selected selects it alone and takes it, in ${view}`, async () => {
    if (view === "grid") fourAcross();
    session = onePane([SORT], 0, [view]);
    const user = start();
    await user.click(await screen.findByText("a.txt"));

    dragFrom(screen.getByText("b.txt"));

    await waitFor(() => expect(draggedOut).toEqual([inSort("b.txt")]));
    const selected = [...document.querySelectorAll(".selected .name, .selected.name")].map((one) => one.textContent);
    expect(selected).toEqual(["b.txt"]);
  });
}

test("a press that hardly moves is a click, and a double click still opens", async () => {
  const user = await sorting();

  dragFrom(screen.getByText("b.txt"), 4);
  fireEvent.mouseUp(screen.getByText("b.txt"));
  // Let go: moving on is no drag.
  fireEvent.mouseMove(screen.getByText("b.txt"), { buttons: 1, clientX: 90, clientY: 50 });
  await user.click(screen.getByText("b.txt"));
  expect(pickedRows()).toEqual(["b.txt"]);
  await user.dblClick(screen.getByText("b.txt"));

  await waitFor(() => expect(calls).toContainEqual(["open_path", `${SORT}\\b.txt`]));
  expect(draggedOut).toEqual([]);
});

test("no drag starts with another button, or with one let go outside the window", async () => {
  await sorting();
  const row = screen.getByText("b.txt");

  dragFrom(row, 10, 2);
  fireEvent.mouseDown(row, { button: 0, buttons: 1, clientX: 50, clientY: 50 });
  fireEvent.mouseMove(row, { buttons: 0, clientX: 90, clientY: 50 });
  fireEvent.mouseMove(row, { buttons: 1, clientX: 95, clientY: 50 });

  await new Promise((r) => setTimeout(r, 20));
  expect(draggedOut).toEqual([]);
});

test("a press in the field of a name being typed starts no drag", async () => {
  const user = await sorting();
  await user.click(screen.getByText("b.txt"));
  await user.keyboard("{F2}");

  dragFrom(await screen.findByLabelText("New name"));

  await new Promise((r) => setTimeout(r, 20));
  expect(draggedOut).toEqual([]);
});

test("while files are dragged the keys are the drag's, and then the list's again", async () => {
  let done = () => {};
  slow.drag = new Promise((resolve) => (done = resolve));
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByRole("searchbox"), "tri");
  dragFrom(await screen.findByText("tri-b.txt"));
  await waitFor(() => expect(draggedOut).toHaveLength(1));

  // Escape calls the drag off, not the search.
  await user.keyboard("{Escape}{Delete}");
  expect(screen.getByText("tri-a.txt")).toBeTruthy();
  expect(calls.filter(([cmd]) => cmd === "delete")).toEqual([]);
  dragFrom(screen.getByText("tri-a.txt"));
  expect(draggedOut).toEqual([[`${HOME}\\tri-b.txt`]]);

  done();
  await waitFor(() => expect(document.activeElement).toBe(filesList()));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByText("tri-a.txt")).toBeNull());
});

test("a drag that cannot start says why", async () => {
  dragFails = "Not a file or folder that can be copied";
  await sorting();

  dragFrom(screen.getByText("b.txt"));

  expect((await screen.findByRole("alert")).textContent).toBe(dragFails);
});

test("while files are dragged no other drag starts, from the other pane either", async () => {
  let done = () => {};
  slow.drag = new Promise((resolve) => (done = resolve));
  session = { version: 1, split: true, active: 0, hidden: false, preview: false, panes: [SORT, HOME].map((folder) => onePane([folder], 0, ["details"]).panes[0]) } as never;
  start();
  dragFrom(await screen.findByText("b.txt"));
  await waitFor(() => expect(draggedOut).toHaveLength(1));

  dragFrom(await screen.findByText("Docs"));

  await new Promise((r) => setTimeout(r, 20));
  expect(draggedOut).toHaveLength(1);
  done();
  await waitFor(() => expect(document.activeElement?.getAttribute("aria-label")).toBe("Files"));
});

// The menu on the right click: what the last one offers, and a choice in it.
const rightClick = (element: Element) => {
  fireEvent.mouseDown(element, { button: 2, buttons: 2 });
  return fireEvent.contextMenu(element, { button: 2 });
};
const offered = () => menus[menus.length - 1].items.map(({ text, accelerator }) => [text.replace("&", ""), accelerator]);
const names = () => offered().map(([text]) => text);
const choose = (text: string) =>
  act(async () => menus[menus.length - 1].items.find((item) => item.text.replace("&", "") === text)!.handler.onmessage("chosen"));
// The last menu was opened, and has closed if the test does not hold it open.
const opened = async (count = 1) => {
  await waitFor(() => expect(menus).toHaveLength(count));
  await waitFor(() => expect(menus[count - 1]).toHaveProperty("at"));
  await new Promise((r) => setTimeout(r, 10));
};

for (const view of ["details", "grid", "columns"]) {
  test(`a right click on an entry selects it and offers what its keys do, in ${view}`, async () => {
    if (view === "grid") fourAcross();
    session = onePane([SORT], 0, [view]);
    const user = start();
    await user.click(await screen.findByText("a.txt"));

    expect(rightClick(screen.getByText("b.txt"))).toBe(false);

    await opened();
    expect(offered()).toEqual([
      ["Open", "Enter"],
      ["Cut", "Ctrl+X"],
      ["Copy", "Ctrl+C"],
      ["Rename", "F2"],
      ["Delete", "Delete"],
      ["More options", undefined],
    ]);
    expect([...document.querySelectorAll(".selected .name, .selected.name")].map((one) => one.textContent)).toEqual(["b.txt"]);
    await choose("Copy");
    expect(calls).toContainEqual(["copy", [inSort("b.txt"), false]]);
  });

  test(`a right click beside the entries offers what is for the folder, in ${view}`, async () => {
    if (view === "grid") fourAcross();
    session = onePane([SORT], 0, [view]);
    start();
    await screen.findByText("a.txt");

    expect(rightClick(filesList())).toBe(false);

    await opened();
    expect(offered()).toEqual([
      ["Paste", "Ctrl+V"],
      ["New folder", "Ctrl+Shift+N"],
      ["Refresh", "F5"],
    ]);
  });
}

test("Open, Cut, Rename and Delete in the menu do what their keys do", async () => {
  await sorting();
  rightClick(screen.getByText("b.txt"));
  await opened();

  await choose("Open");
  expect(calls).toContainEqual(["open_path", `${SORT}\\b.txt`]);
  await choose("Cut");
  expect(calls).toContainEqual(["copy", [inSort("b.txt"), true]]);
  await choose("Rename");
  expect((screen.getByLabelText("New name") as HTMLInputElement).value).toBe("b.txt");
  rightClick(screen.getByText("c.txt"));
  await opened(2);
  await choose("Delete");
  expect(calls).toContainEqual(["delete", inSort("c.txt")]);
});

test("Paste, New folder and Refresh in the menu do what their keys do", async () => {
  await sorting();
  rightClick(filesList());
  await opened();
  const listed = () => calls.filter(([cmd, path]) => cmd === "list_dir" && path === SORT).length;

  const before = listed();
  await choose("Refresh");
  await waitFor(() => expect(listed()).toBe(before + 1));
  await choose("Paste");
  await waitFor(() => expect(calls).toContainEqual(["paste", SORT]));
  await waitFor(() => expect(listed()).toBe(before + 2));
  await choose("New folder");
  await waitFor(() => expect(calls).toContainEqual(["new_folder", SORT]));
  // As with its key, its name is then typed: the list had the keyboard.
  expect(await screen.findByLabelText("New name")).toBeTruthy();
});

test("a right click on one of several selected entries is for all of them", async () => {
  const user = await sorting();
  await user.click(screen.getByText("a.txt"));
  await user.keyboard("{Control>}");
  await user.click(screen.getByText("c.txt"));
  await user.keyboard("{/Control}");

  rightClick(screen.getByText("a.txt"));

  await opened();
  expect(names()).toEqual(["Cut", "Copy", "Delete", "More options"]);
  expect(pickedRows()).toEqual(["a.txt", "c.txt"]);
  await choose("Delete");
  expect(calls).toContainEqual(["delete", inSort("a.txt", "c.txt")]);
});

test("in an archive the menu offers only what can be done there", async () => {
  session = onePane([`${HOME}\\a.zip`], 0, ["details"]);
  start();
  rightClick(await screen.findByText("b.jpg"));
  await opened();
  expect(names()).toEqual(["Open", "Copy"]);

  rightClick(filesList());
  await opened(2);
  expect(names()).toEqual(["Refresh"]);
});

test("a search hit has the menu of an entry, and beside the hits there is none", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByRole("searchbox"), "tri");
  rightClick(await screen.findByText("tri-b.txt"));
  await opened();
  expect(names()).toEqual(["Open", "Cut", "Copy", "Rename", "Delete", "More options"]);

  expect(rightClick(filesList())).toBe(false);
  await new Promise((r) => setTimeout(r, 20));
  expect(menus).toHaveLength(1);
});

test("the menu key opens the menu at the selected entry", async () => {
  const user = await sorting();
  await user.click(screen.getByText("b.txt"));
  const row = screen.getByText("b.txt").closest("tr")!;
  row.getBoundingClientRect = () => ({ left: 30, bottom: 70 }) as DOMRect;

  fireEvent.contextMenu(filesList(), { button: 0 });

  await opened();
  expect(names()).toContain("Rename");
  await waitFor(() => expect(JSON.parse(JSON.stringify(menus[0].at))).toEqual({ Physical: { x: 30, y: 70 } }));
  // Nothing selected: the folder's.
  await user.keyboard("{Control>}");
  await user.click(screen.getByText("b.txt"));
  await user.keyboard("{/Control}");
  fireEvent.contextMenu(filesList(), { button: 0 });
  await opened(2);
  expect(names()).toContain("Paste");
});

test("a menu closed without a choice changes nothing and leaves the list the keyboard", async () => {
  await sorting();
  (screen.getByRole("searchbox") as HTMLElement).focus();

  rightClick(screen.getByText("b.txt"));
  await opened();

  await waitFor(() => expect(document.activeElement).toBe(filesList()));
  expect(calls.filter(([cmd]) => ["open_path", "copy", "delete", "rename"].includes(cmd as string))).toEqual([]);
});

test("a choice for files that are gone meanwhile does not fall on the next ones", async () => {
  const kept = disk[SORT] as { entries: { name: string }[] };
  await sorting();
  rightClick(screen.getByText("b.txt"));
  await opened();
  disk[SORT] = { ...kept, entries: kept.entries.filter(({ name }) => name !== "b.txt") };
  try {
    await act(async () => emit("folder-changed", SORT));
    await waitFor(() => expect(screen.queryByText("b.txt")).toBeNull());

    await choose("Delete");

    expect(calls.filter(([cmd]) => cmd === "delete")).toEqual([]);
    expect(screen.getByRole("alert").textContent).toBe("What was selected has changed meanwhile: nothing was done.");
  } finally {
    disk[SORT] = kept;
  }
});

test("in a text field and beside another folder's entries there is no menu of ours", async () => {
  session = onePane([SORT], 0, ["columns"]);
  const user = start();
  await user.click(await screen.findByText("b.txt"));
  await user.keyboard("{F2}");

  // The web view's own, with Paste in it.
  expect(rightClick(await screen.findByLabelText("New name"))).toBe(true);
  expect(rightClick(screen.getByLabelText("Address"))).toBe(true);
  // None at all.
  const above = await waitFor(() => document.querySelector(".column:not(.own) .row")!);
  expect(above).toBeTruthy();
  expect(rightClick(above)).toBe(false);

  await new Promise((r) => setTimeout(r, 20));
  expect(menus).toEqual([]);
});

test("a menu that cannot be opened says why", async () => {
  await sorting();
  menuFails = "No menu";

  rightClick(screen.getByText("b.txt"));

  expect((await screen.findByRole("alert")).textContent).toBe("No menu");
});

test("with the keyboard's entry gone, the menu is still for the one that is selected", async () => {
  const kept = disk[SORT] as { entries: { name: string }[] };
  const user = await sorting();
  await user.click(screen.getByText("a.txt"));
  await user.keyboard("{Control>}");
  await user.click(screen.getByText("b.txt"));
  await user.keyboard("{/Control}");
  disk[SORT] = { ...kept, entries: kept.entries.filter(({ name }) => name !== "b.txt") };
  try {
    await act(async () => emit("folder-changed", SORT));
    await waitFor(() => expect(pickedRows()).toEqual(["a.txt"]));

    fireEvent.contextMenu(filesList(), { button: 0 });
    await opened();
    expect(names()).toContain("Open");
    rightClick(screen.getByText("a.txt"));
    await opened(2);
    await choose("Open");

    expect(calls).toContainEqual(["open_path", `${SORT}\\a.txt`]);
    await choose("Rename");
    expect((screen.getByLabelText("New name") as HTMLInputElement).value).toBe("a.txt");
  } finally {
    disk[SORT] = kept;
  }
});

test("a choice for a folder that is gone meanwhile does not fall on the one shown instead", async () => {
  session = onePane([`${HOME}\\Docs`], 0, ["details"]);
  start();
  await screen.findByRole("tabpanel");
  await waitFor(() => expect(address()).toBe(`${HOME}\\Docs`));
  rightClick(filesList());
  await opened();

  gone.push(`${HOME}\\Docs`);
  await act(async () => emit("folder-gone", `${HOME}\\Docs`));
  await waitFor(() => expect(address()).toBe(HOME));
  await choose("Paste");

  expect(calls.filter(([cmd]) => cmd === "paste")).toEqual([]);
  expect(screen.getByRole("alert").textContent).toContain("has changed meanwhile");
});

test("a menu is released before the next one opens, not before its choice can come", async () => {
  await sorting();
  rightClick(screen.getByText("a.txt"));
  await opened();
  // One from before this test may have gone.
  released = [];
  await new Promise((r) => setTimeout(r, 20));
  expect(released).toEqual([]);

  rightClick(screen.getByText("b.txt"));
  await opened(2);

  expect(released).toEqual([1]);
  expect(hung).toEqual([]);
});

test("while a menu is open nothing else is asked about menus, from the other pane or by its tab going", async () => {
  let done = () => {};
  slow.menu = new Promise((resolve) => (done = resolve));
  session = { version: 1, split: true, active: 0, hidden: false, preview: false, panes: [SORT, HOME].map((folder) => onePane([folder], 0, ["details"]).panes[0]) } as never;
  start();
  rightClick(await screen.findByText("b.txt"));
  await opened();

  rightClick(screen.getByText("c.txt"));
  rightClick(await screen.findByText("Docs"));
  await new Promise((r) => setTimeout(r, 20));
  cleanup();

  expect(menus).toHaveLength(1);
  expect(hung).toEqual([]);
  done();
  await new Promise((r) => setTimeout(r, 10));
});

test("in the columns the menu key opens the menu in the tab's own column", async () => {
  session = onePane([SORT], 0, ["columns"]);
  const user = start();
  // The first row: the column above has one too.
  await user.click(await screen.findByText("old"));
  await waitFor(() => expect(document.querySelector(".column:not(.own) .row")).toBeTruthy());
  const item = document.querySelector('.column.own [data-index="0"]')!;
  for (const other of document.querySelectorAll(".column:not(.own) [data-index]"))
    other.getBoundingClientRect = () => ({ left: 1, bottom: 2 }) as DOMRect;
  item.getBoundingClientRect = () => ({ left: 30, bottom: 70 }) as DOMRect;

  fireEvent.contextMenu(filesList(), { button: 0 });

  await waitFor(() => expect(JSON.parse(JSON.stringify(menus[0]?.at ?? null))).toEqual({ Physical: { x: 30, y: 70 } }));
});

test("with the selected entry out of view the menu key opens the menu at the list's top", async () => {
  await sorting();
  const list = filesList();
  list.getBoundingClientRect = () => ({ left: 5, top: 100, bottom: 900 }) as DOMRect;
  list.querySelector('[data-index="0"]')!.removeAttribute("data-index");

  fireEvent.contextMenu(list, { button: 0 });

  await waitFor(() => expect(JSON.parse(JSON.stringify(menus[0]?.at ?? null))).toEqual({ Physical: { x: 5, y: 100 } }));
});

const callsOf = (cmd: string) => calls.filter(([one]) => one === cmd);

test("More options asks for Windows' menu for all that is selected, where the menu was opened", async () => {
  const user = await sorting();
  await user.click(screen.getByText("a.txt"));
  await user.keyboard("{Control>}");
  await user.click(screen.getByText("c.txt"));
  await user.keyboard("{/Control}");
  const listings = callsOf("list_dir").length;
  fireEvent.contextMenu(screen.getByText("a.txt"), { button: 2, clientX: 40, clientY: 60 });
  await opened();

  await choose("More options");

  expect(callsOf("more_options")).toEqual([["more_options", [inSort("a.txt", "c.txt"), 40, 60]]]);
  // What was chosen there may have changed the folder.
  await waitFor(() => expect(callsOf("list_dir").length).toBeGreaterThan(listings));
  expect(callsOf("no_more_options")).toEqual([]);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("More options from the menu key opens at the selected entry", async () => {
  const user = await sorting();
  await user.click(screen.getByText("b.txt"));
  screen.getByText("b.txt").closest("tr")!.getBoundingClientRect = () => ({ left: 30, bottom: 70 }) as DOMRect;
  fireEvent.contextMenu(filesList(), { button: 0 });
  await opened();

  await choose("More options");

  expect(callsOf("more_options")).toEqual([["more_options", [inSort("b.txt"), 30, 70]]]);
});

test("search hits from several folders have no More options", async () => {
  finds["two"] = {
    hits: [
      { ...of("a.txt", 3, 5), name: "two-a.txt" },
      { ...of("sub\\x.txt", 1, 1), name: "two-x.txt" },
    ],
    truncated: false,
  };
  try {
    const user = await sorting();
    await user.type(screen.getByRole("searchbox"), "two");
    await user.click(await screen.findByText("two-a.txt"));
    await user.keyboard("{Control>}");
    await user.click(screen.getByText("two-x.txt"));
    await user.keyboard("{/Control}");

    rightClick(screen.getByText("two-a.txt"));

    await opened();
    expect(names()).toEqual(["Cut", "Copy", "Delete"]);
  } finally {
    delete finds["two"];
  }
});

for (const how of ["a click", "a key"]) {
  test(`${how} while Windows' menu is loading calls it off`, async () => {
    let done = () => {};
    slow.more = new Promise((resolve) => (done = resolve));
    const user = await sorting();
    rightClick(screen.getByText("a.txt"));
    await opened();
    await choose("More options");
    const tab = screen.getByRole("tabpanel");
    expect(tab.classList).toContain("waiting");
    expect(callsOf("no_more_options")).toEqual([]);

    if (how === "a click") await user.click(screen.getByText("b.txt"));
    else await user.keyboard("{ArrowDown}");

    expect(callsOf("no_more_options")[0]).toEqual(["no_more_options", turns[0]]);
    expect(tab.classList).not.toContain("waiting");
    moreShown = false;
    const listings = callsOf("list_dir").length;
    await act(async () => done());
    expect(screen.queryByRole("alert")).toBeNull();
    expect(callsOf("list_dir")).toHaveLength(listings);

    // And nothing is called off by what comes after.
    const before = callsOf("no_more_options").length;
    await user.keyboard("{ArrowDown}");
    expect(callsOf("no_more_options")).toHaveLength(before);
  });
}

test("the next request for Windows' menu has a higher number than the last", async () => {
  await sorting();
  for (const count of [1, 2]) {
    rightClick(screen.getByText("a.txt"));
    await opened(count);
    await choose("More options");
  }
  expect(turns[1]).toBeGreaterThan(turns[0]);
});

test("a menu of Windows' that a click came too late for still has its outcome told", async () => {
  let done = () => {};
  slow.more = new Promise((resolve) => (done = resolve));
  const user = await sorting();
  rightClick(screen.getByText("a.txt"));
  await opened();
  await choose("More options");
  await user.click(screen.getByText("b.txt"));
  moreFails = "it broke";
  await act(async () => done());

  expect(screen.getByRole("alert").textContent).toContain("it broke");
});

test("the mouse no longer says busy once Windows' menu has the keyboard", async () => {
  let done = () => {};
  slow.more = new Promise((resolve) => (done = resolve));
  await sorting();
  rightClick(screen.getByText("a.txt"));
  await opened();
  await choose("More options");
  expect(screen.getByRole("tabpanel").classList).toContain("waiting");

  act(() => void window.dispatchEvent(new Event("blur")));

  expect(screen.getByRole("tabpanel").classList).not.toContain("waiting");
  await act(async () => done());
});

const statusBar = () => screen.getByRole("tabpanel").querySelector(".status")!.textContent;

test("the status bar counts what the folder holds", async () => {
  const user = start();
  await screen.findByText("Docs");

  expect(statusBar()).toContain("2 items");

  await user.dblClick(screen.getByText("Docs"));
  await screen.findByText("This folder is empty");

  expect(statusBar()).toBe("0 items");
});

test("the status bar says how much is selected, with its size if it is files only", async () => {
  const user = start();
  await screen.findByText("Docs");
  await user.type(screen.getByLabelText("Search"), "tri");
  await user.click(await screen.findByText("tri-a.txt"));

  await user.keyboard("{Shift>}{ArrowDown}{/Shift}");

  const size = new Intl.NumberFormat(undefined, { notation: "compact", style: "unit", unit: "byte", unitDisplay: "narrow" });
  expect(statusBar()).toContain(`2 selected, ${size.format(24)}`);

  await user.clear(screen.getByLabelText("Search"));
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{Control>}a{/Control}");

  // A folder among them: what is in it is not known.
  expect(statusBar()).toMatch(/2 selected$/);
});

test("the status bar counts search results, and says when there are more", async () => {
  const user = start();
  await screen.findByText("Docs");

  await user.type(screen.getByLabelText("Search"), "tri");
  await screen.findByText("tri-a.txt");

  expect(statusBar()).toContain("3 results");

  await user.clear(screen.getByLabelText("Search"));
  await user.type(screen.getByLabelText("Search"), "many");
  await screen.findByText("many.txt");

  expect(statusBar()).toContain("1+ results");
});

const PLACES = [
  { name: "Home", path: HOME, kind: "home" },
  { name: "Documents", path: `${HOME}\\Docs`, kind: "folder" },
  { name: "C:", path: "C:\\", kind: "drive" },
];
const sidebar = async () => within(await screen.findByRole("navigation", { name: "Places" }));

test("the sidebar lists the places the core names", async () => {
  places = PLACES;
  start();

  const names = (await sidebar()).getAllByRole("button").map((place) => place.title);

  expect(names).toEqual([HOME, `${HOME}\\Docs`, "C:\\"]);
  expect((await sidebar()).getByRole("button", { name: "Documents" })).toBeTruthy();
});

test("a place clicked opens in the tab in front, and the list has the keyboard", async () => {
  places = PLACES;
  const user = start();
  await screen.findByText("notes.txt");

  await user.click((await sidebar()).getByRole("button", { name: "C:" }));

  expect(await screen.findByText("Users")).toBeTruthy();
  expect(address()).toBe("C:\\");
  expect(document.activeElement).toBe(screen.getByLabelText("Files"));
});

test("the place that is open is marked in the sidebar", async () => {
  places = PLACES;
  const user = start();
  await screen.findByText("notes.txt");
  const current = async () => (await sidebar()).getAllByRole("button").filter((place) => place.getAttribute("aria-current")).map((place) => place.title);

  expect(await current()).toEqual([HOME]);

  await user.click((await sidebar()).getByRole("button", { name: "C:" }));
  await screen.findByText("Users");

  expect(await current()).toEqual(["C:\\"]);
});

test("without an answer about places there is no sidebar, and the rest works", async () => {
  places = "Access is denied.";
  start();

  expect(await screen.findByText("notes.txt")).toBeTruthy();
  expect(screen.queryByRole("navigation")).toBeNull();
});

test("a tab opened after a place was clicked does not go to that place again", async () => {
  places = PLACES;
  const user = start();
  await screen.findByText("notes.txt");
  await user.click((await sidebar()).getByRole("button", { name: "C:" }));
  await user.dblClick(await screen.findByText("Users"));
  await screen.findByText("me");

  await user.keyboard("{Control>}t{/Control}");

  await waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
  await waitFor(() => expect((front().getByLabelText("Address") as HTMLInputElement).value).toBe("C:\\Users"));
  await new Promise((r) => setTimeout(r, 20));
  expect((front().getByLabelText("Address") as HTMLInputElement).value).toBe("C:\\Users");
});

test("with two panes a place opens in the one that has the keyboard, and is marked for it", async () => {
  places = PLACES;
  const user = await twoPanes();

  await user.click((await sidebar()).getByRole("button", { name: "C:" }));

  await waitFor(() => expect(paneAddress("Right")).toBe("C:\\"));
  expect(paneAddress("Left")).toBe(HOME);
  expect((await sidebar()).getByRole("button", { name: "C:" }).getAttribute("aria-current")).toBe("true");
  expect((await sidebar()).getByRole("button", { name: "Home" }).getAttribute("aria-current")).toBeNull();
});

test("a place opens in the tab in front only", async () => {
  places = PLACES;
  const user = start();
  await screen.findByText("Docs");
  await newTab(user);
  await waitFor(() => expect(frontTab()).toBe(1));

  await user.click((await sidebar()).getByRole("button", { name: "C:" }));
  await waitFor(() => expect(frontAddress()).toBe("C:\\"));

  await user.click(screen.getAllByRole("tab")[0]);
  await waitFor(() => expect(frontTab()).toBe(0));
  expect(frontAddress()).toBe(HOME);
});

// Hidden while the address has the keyboard, and still to be found then.
const pathBar = () => screen.getByRole("tabpanel").querySelector<HTMLElement>(".crumbs")!;
const crumbs = () => within(pathBar()).getAllByRole("button").map((crumb) => crumb.getAttribute("aria-label"));
const addressField = () => front().getByLabelText("Address") as HTMLInputElement;

test("the address shows a button for each folder on the way", async () => {
  const user = start();
  await user.dblClick(await screen.findByText("Docs"));
  await screen.findByText("This folder is empty");

  expect(crumbs()).toEqual(["C:", "Users", "me", "Docs"]);
  expect(pathBar().hidden).toBe(false);
});

test("a folder clicked in the address opens, and the list has the keyboard", async () => {
  const user = start();
  await screen.findByText("notes.txt");

  await user.click(within(pathBar()).getByRole("button", { name: "Users" }));

  await waitFor(() => expect(address()).toBe("C:\\Users"));
  expect(crumbs()).toEqual(["C:", "Users"]);
  expect(document.activeElement).toBe(screen.getByLabelText("Files"));
});

test("a click beside the folders, F4 and Alt+D give the path as text, all of it selected", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  const whole = () => {
    expect(document.activeElement).toBe(addressField());
    expect(pathBar().hidden).toBe(true);
    expect([addressField().selectionStart, addressField().selectionEnd]).toEqual([0, HOME.length]);
  };

  await user.keyboard("{F4}");
  whole();

  await user.click(screen.getByText("notes.txt"));
  expect(pathBar().hidden).toBe(false);
  await user.keyboard("{Alt>}d{/Alt}");
  whole();

  await user.click(screen.getByText("notes.txt"));
  await user.click(pathBar());
  whole();
});

test("Escape in the address puts the folders back and changes nothing", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F4}");
  await user.keyboard("C:\\nowhere");

  await user.keyboard("{Escape}");

  expect(pathBar().hidden).toBe(false);
  expect(crumbs()).toEqual(["C:", "Users", "me"]);
  expect(address()).toBe(HOME);
  expect(document.activeElement).toBe(screen.getByLabelText("Files"));
  expect(calls.filter(([cmd]) => cmd === "list_dir")).toHaveLength(1);
});

test("an archive is one of the folders in the address", async () => {
  const user = start();
  await screen.findByText("notes.txt");
  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), `${HOME}\\a.zip\\in{Enter}`);
  await screen.findByText("c.txt");

  expect(crumbs()).toEqual(["C:", "Users", "me", "a.zip", "in"]);

  await user.click(within(pathBar()).getByRole("button", { name: "a.zip" }));

  await waitFor(() => expect(address()).toBe(`${HOME}\\a.zip`));
});

test("Alt+F4 is the window's to close, not the address's", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));

  // True: nothing took the key.
  expect(fireEvent.keyDown(screen.getByLabelText("Files"), { key: "F4", altKey: true })).toBe(true);
  expect(pathBar().hidden).toBe(false);
  await user.keyboard("{F4}");
  expect(pathBar().hidden).toBe(true);
});

test("the path as text is the open folder's, not what was typed and left", async () => {
  const user = start();
  await user.click(await screen.findByText("notes.txt"));
  await user.keyboard("{F4}");
  await user.keyboard("C:\\nowhere");
  await user.click(screen.getByText("notes.txt"));

  await user.keyboard("{F4}");

  expect(address()).toBe(HOME);
  expect([addressField().selectionStart, addressField().selectionEnd]).toEqual([0, HOME.length]);
});

test("a typed path that opens gives the list the keyboard; one that fails keeps it", async () => {
  const user = start();
  await screen.findByText("notes.txt");
  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\nope{Enter}");
  await screen.findByRole("alert");

  expect(document.activeElement).toBe(addressField());
  expect(address()).toBe("C:\\nope");

  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), `${HOME}\\Docs{Enter}`);
  await screen.findByText("This folder is empty");

  await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Files")));
  expect(pathBar().hidden).toBe(false);
});

disk["\\\\nas\\share"] = { path: "\\\\nas\\share", parent: null, entries: [dir("x", "\\\\nas\\share\\x")] };
disk["\\\\nas\\share\\x"] = { path: "\\\\nas\\share\\x", parent: "\\\\nas\\share", entries: [] };

test("a share is the first folder in the address, as a drive is", async () => {
  const user = start();
  await screen.findByText("notes.txt");
  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "\\\\nas\\share\\x{Enter}");
  await screen.findByText("This folder is empty");

  expect(crumbs()).toEqual(["\\\\nas\\share", "x"]);

  await user.click(within(pathBar()).getByRole("button", { name: "\\\\nas\\share" }));
  await waitFor(() => expect(address()).toBe("\\\\nas\\share"));

  await user.click(within(pathBar()).getByRole("button", { name: "\\\\nas\\share" }));
  await user.clear(screen.getByLabelText("Address"));
  await user.type(screen.getByLabelText("Address"), "C:\\Users{Enter}");
  await screen.findByText("me");
  await user.click(within(pathBar()).getByRole("button", { name: "C:" }));
  await waitFor(() => expect(address()).toBe("C:\\"));
  expect(crumbs()).toEqual(["C:"]);
});
