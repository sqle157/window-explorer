// @vitest-environment node
// As in the worker it runs in, there is no page.
import { bundledLanguages } from "shiki/langs";
import { expect, test, vi } from "vitest";
import { colour, languageOf, type Coloured, type Piece } from "./colour";

let id = 0;

/** The blocks of a file called `name`, coloured. */
async function coloured(name: string, ...blocks: string[]) {
  const done: Piece[][] = [];
  await colour({ id: ++id, name, blocks }, (some) => {
    expect(some.from).toBe(done.length);
    done.push(...some.blocks);
  });
  return done;
}

const written = (pieces: Piece[]) => pieces.map(([text]) => text).join("");
/** The colour `text` is in. */
const colourOf = (pieces: Piece[], text: string) => pieces.find(([one]) => one.includes(text))?.[1];

test("keywords, strings and comments have their own colours, and the text is unchanged", async () => {
  const text = 'const a = "one"; // said\r\n\r\n\treturn a;\r\n';
  const [pieces] = await coloured("a.ts", text);

  expect(written(pieces)).toBe(text);
  const colours = ["const", "one", "said"].map((word) => colourOf(pieces, word));
  expect(colours.every((one) => /^#[0-9a-f]{6}$/i.test(one!))).toBe(true);
  expect(new Set(colours).size).toBe(3);
  expect(colourOf(pieces, ";")).toBeNull();
});

test("what opens in one block goes on in the next", async () => {
  const [first, second] = await coloured("a.ts", "/* opened\n", "still said */ const a = 1;\n");

  expect(written(second)).toBe("still said */ const a = 1;\n");
  expect(colourOf(second, "still")).toBe(colourOf(first, "opened"));
  expect(colourOf(second, "const")).not.toBe(colourOf(first, "opened"));
});

test("a name has the language of its type, or of itself", () => {
  const languages = Object.entries({
    "a.ts": "ts",
    "A.PY": "py",
    "a.h": "cpp",
    "a.psm1": "powershell",
    "a.csproj": "xml",
    "app.config": "xml",
    ".bashrc": "bash",
    Makefile: "make",
    Dockerfile: "dockerfile",
    "CMakeLists.txt": "cmake",
  });
  expect(languages.map(([name]) => [name, languageOf(name)])).toEqual(languages);
});

test("plain text, logs and tables have no language", async () => {
  const names = ["a.txt", "a.log", "a.csv", "a.tsv", "LICENSE", ".gitignore", "a.constructor"];
  expect(names.map(languageOf)).toEqual(names.map(() => null));
  expect(await coloured("a.txt", "const a = 1;\n")).toEqual([]);
});

test("every language named is one there is", async () => {
  for (const name of "a.h a.htm a.xsd a.mk a.pyi a.pm a.exs a.ml a.m a.mm a.psd1 a.vbs a.gradle a.env a.conf a.patch a.fsx a.s a.ndjson a.map a.gql".split(" "))
    expect((await coloured(name, "a\n")).map(written), name).toEqual(["a\n"]);
}, 60_000);

test("an endless line stays plain, and the lines around it do not", async () => {
  const endless = `const b = "${"x".repeat(100_000)}";`;
  const [pieces] = await coloured("a.js", `const a = 1;\n${endless}\nconst c = 3;\n`);

  expect(written(pieces)).toBe(`const a = 1;\n${endless}\nconst c = 3;\n`);
  expect(pieces.filter(([text]) => text.includes("const b")).map(([, one]) => one)).toEqual([null]);
  expect(pieces.filter(([text, one]) => text.includes("const") && one)).toHaveLength(2);
});

test("a newer request stops the one before it", async () => {
  const posted: Coloured[] = [];
  const blocks = Array.from({ length: 400 }, () => "const a = { b: [1, 2, 'three'] };\n".repeat(20));
  const older = colour({ id: ++id, name: "a.ts", blocks }, (some) => posted.push(some));
  await new Promise<void>((going) => {
    const look = setInterval(() => posted.length && (clearInterval(look), going()), 1);
  });
  const before = posted.length;

  await colour({ id: ++id, name: "", blocks: [] }, () => {});
  await older;

  expect(posted.length).toBe(before);
  expect(posted.flatMap((some) => some.blocks).length).toBeLessThan(400);
});

test("colouring that fails posts nothing, and leaves the worker to the next text", async () => {
  const said = vi.spyOn(console, "error").mockImplementation(() => {});
  const posted = vi.fn();
  vi.stubGlobal("window", globalThis);
  vi.stubGlobal("onmessage", null);
  vi.stubGlobal("postMessage", posted);
  await import("./colour.worker");
  const tell = (name: string) => onmessage!.call(window, { data: { id: ++id, name, blocks: ["local a = 1\n"] } } as MessageEvent);
  const lua = vi.spyOn(bundledLanguages, "lua").mockRejectedValue(new Error("gone"));

  await tell("a.lua");
  expect(said).toHaveBeenCalledOnce();
  expect(posted).not.toHaveBeenCalled();

  lua.mockRestore();
  await tell("a.lua");
  expect(posted).toHaveBeenCalledOnce();
  said.mockRestore();
  vi.unstubAllGlobals();
});
