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

let calls: [string, unknown][];
// A path listed here answers only once its promise resolves: a slow folder.
let slow: Record<string, Promise<void>>;

beforeEach(() => {
  calls = [];
  slow = {};
  mockIPC(async (cmd, args) => {
    const path = (args as { path: string | null }).path;
    calls.push([cmd, path]);
    if (cmd !== "list_dir") return;
    await slow[path ?? HOME];
    const listing = disk[path ?? HOME];
    if (!listing) throw "The system cannot find the path specified.";
    return listing;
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

test("moves selection with the keyboard", async () => {
  const user = start();
  await screen.findByText("Docs");

  screen.getByLabelText("Files").focus();
  await user.keyboard("{ArrowDown}{Enter}");
  await waitFor(() => expect(calls).toContainEqual(["open_path", `${HOME}\\notes.txt`]));

  await user.keyboard("{Backspace}");
  await waitFor(() => expect(address()).toBe("C:\\Users"));
});
