import { afterEach, beforeEach, expect, test } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import Box from "./Box";

const entry = (path: string, isDir = false) => ({ name: path.split("\\").pop(), path, isDir, size: 1, modifiedMs: 0 });

// What `find` answers for each text; anything else finds nothing.
const finds: Record<string, unknown[]> = {
  rep: ["report.txt", "reply.txt", "repair.txt"].map((name) => entry(`C:\\work\\${name}`)),
  re: [entry("D:\\old\\readme.md")],
  docs: [entry("C:\\work\\docs", true)],
  zip: [entry("C:\\work\\a.zip")],
  drive: [entry("C:\\", true)],
};
// A text here is answered only once its promise resolves.
let slow: Record<string, Promise<void>>;
// Set to make `find` or `open_path` fail with this text.
let findFails: string | null;
let openFails: string | null;
// What the core was told to do, other than to find.
let told: [string, unknown][];

beforeEach(() => {
  slow = {};
  findFails = openFails = null;
  told = [];
  // The test page does not scroll. WebView2 answers with a promise.
  Element.prototype.scrollIntoView = () => Promise.resolve() as unknown as void;
  mockIPC(async (cmd, args) => {
    if (cmd === "find") {
      const { query } = args as { query: string };
      await slow[query];
      if (findFails) throw findFails;
      return finds[query] ?? [];
    }
    told.push([cmd, args]);
    if (cmd === "open_path" && openFails) throw openFails;
  });
});

afterEach(() => {
  cleanup();
  clearMocks();
  Reflect.deleteProperty(document, "hidden");
});

const input = () => screen.getByRole<HTMLInputElement>("combobox", { name: "Search all drives" });
const hits = () => screen.queryAllByRole("option").map((hit) => hit.textContent);
const chosen = () => screen.getByRole("option", { selected: true });

/// The box with `text` typed into it, and its hits there if it has any.
async function typed(text: string) {
  const user = userEvent.setup();
  render(<Box />);
  await user.type(input(), text);
  if (finds[text]) await screen.findByText(finds[text].map((hit) => (hit as { name: string }).name)[0] || "C:\\");
  return user;
}

test("shows hits with their folders as one types, the first selected", async () => {
  await typed("rep");

  expect(hits()).toEqual(["report.txtC:\\work", "reply.txtC:\\work", "repair.txtC:\\work"]);
  expect(chosen().textContent).toContain("report.txt");
  expect(input().getAttribute("aria-activedescendant")).toBe(chosen().id);
  expect(document.activeElement).toBe(input());
});

test("an answer that comes late does not replace a later one", async () => {
  let answer = () => {};
  slow.re = new Promise((done) => (answer = done));
  const user = userEvent.setup();
  render(<Box />);
  await user.type(input(), "re");
  await new Promise((done) => setTimeout(done, 120));
  await user.type(input(), "p");
  await screen.findByText("report.txt");

  answer();
  await new Promise((done) => setTimeout(done, 20));

  expect(hits()[0]).toContain("report.txt");
});

test("Down and Up move the selection, no further than the ends", async () => {
  const user = await typed("rep");

  await user.keyboard("{ArrowUp}");
  expect(chosen().textContent).toContain("report.txt");
  await user.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}");
  expect(chosen().textContent).toContain("repair.txt");
  await user.keyboard("{ArrowUp}");
  expect(chosen().textContent).toContain("reply.txt");
  expect(document.activeElement).toBe(input());
});

test("Enter opens the selected file and closes the box", async () => {
  const user = await typed("rep");

  await user.keyboard("{ArrowDown}{Enter}");

  await waitFor(() => expect(told).toEqual([["open_path", { path: "C:\\work\\reply.txt" }], ["hide_box", {}]]));
});

test("a click opens the file clicked", async () => {
  const user = await typed("rep");

  await user.click(screen.getByText("repair.txt"));

  await waitFor(() => expect(told[0]).toEqual(["open_path", { path: "C:\\work\\repair.txt" }]));
});

test("Enter before the hits are there opens the first of them, not one shown before", async () => {
  const user = await typed("re");
  let answer = () => {};
  slow.rep = new Promise((done) => (answer = done));

  await user.type(input(), "p{Enter}");
  expect(told).toEqual([]);
  answer();

  await waitFor(() => expect(told[0]).toEqual(["open_path", { path: "C:\\work\\report.txt" }]));
});

test("a file that does not open says why, and the box stays", async () => {
  openFails = "Access is denied.";
  const user = await typed("rep");

  await user.keyboard("{Enter}");

  expect((await screen.findByRole("alert")).textContent).toBe("Access is denied.");
  expect(told.map(([cmd]) => cmd)).toEqual(["open_path"]);
});

test.each([
  ["docs", "C:\\work\\docs"],
  ["zip", "C:\\work\\a.zip"],
])("Enter on a folder or an archive shows what is in it in the app (%s)", async (text, folder) => {
  const user = await typed(text);

  await user.keyboard("{Enter}");

  await waitFor(() => expect(told).toEqual([["show_in_app", { folder, at: null }]]));
});

test("Ctrl+Enter shows the file in its folder in the app", async () => {
  const user = await typed("rep");

  await user.keyboard("{Control>}{Enter}{/Control}");

  await waitFor(() => expect(told).toEqual([["show_in_app", { folder: "C:\\work", at: "C:\\work\\report.txt" }]]));
});

test("Escape closes the box, which is empty when it opens again", async () => {
  const user = await typed("rep");

  await user.keyboard("{Escape}");
  expect(told).toEqual([["hide_box", {}]]);

  Object.defineProperty(document, "hidden", { configurable: true, value: true });
  fireEvent(document, new Event("visibilitychange"));
  expect(input().value).toBe("");
  expect(hits()).toEqual([]);
});

test("without an index the box says so", async () => {
  findFails = "The pipe is not there.";
  await typed("rep1");

  expect((await screen.findByRole("status")).textContent).toContain("The index is not there");
});

test("nothing found is said", async () => {
  await typed("qqq");

  await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Nothing found."));
});
