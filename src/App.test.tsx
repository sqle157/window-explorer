import { afterEach, beforeEach, expect, test } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { VirtuosoMockContext } from "react-virtuoso";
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

beforeEach(() => {
  calls = [];
  queries = [];
  slow = {};
  deleting = true;
  gone = [];
  mockIPC(async (cmd, args) => {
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
      await slow[query];
      if (!finds[query]) throw "search failed";
      return finds[query];
    }
    if (cmd !== "list_dir") return;
    await slow[path ?? HOME];
    const listing = disk[path ?? HOME] as { entries: { path: string }[] } | undefined;
    if (!listing) throw "The system cannot find the path specified.";
    return { ...listing, entries: listing.entries.filter((e) => !gone.includes(e.path)) };
  });
});

afterEach(() => {
  cleanup();
  clearMocks();
});

function start() {
  render(<App />, {
    wrapper: ({ children }) => (
      <VirtuosoMockContext.Provider value={{ viewportHeight: 600, itemHeight: 28 }}>
        {children}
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
