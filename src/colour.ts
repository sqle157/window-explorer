import type { GrammarState } from "shiki/core";
import { bundledLanguages } from "shiki/langs";

/// A run of text and its colour; null for the colour of plain text.
export type Piece = [text: string, colour: string | null];
/// A text to colour, in blocks of whole lines that follow one another.
export type Ask = { id: number; name: string; blocks: string[] };
/// Blocks of it coloured, the first of them being block `from`.
export type Coloured = { id: number; from: number; blocks: Piece[][] };

const THEME = "dark-plus";
// Longer lines stay plain: one can take seconds.
const LONGEST = 5000;
// How long to work, in milliseconds, before handing over what is done and
// looking for a newer request.
const STINT = 16;

// Types and whole names shiki does not know by themselves.
const LANGUAGES = new Map(
  Object.entries({
    bash: ".bashrc .profile",
    cmake: "cmakelists.txt",
    cpp: "h cc cxx hh hpp hxx",
    diff: "patch",
    dotenv: "env",
    elixir: "ex exs",
    fsharp: "fsx",
    groovy: "gradle",
    html: "htm xhtml",
    ini: "cfg conf inf .gitconfig .editorconfig .npmrc",
    json: "map .prettierrc .eslintrc .babelrc",
    jsonl: "ndjson",
    make: "mk makefile gnumakefile",
    asm: "s",
    "objective-c": "m",
    "objective-cpp": "mm",
    ocaml: "ml",
    perl: "pl pm",
    powershell: "psm1 psd1",
    python: "pyi",
    vb: "vbs",
    xml: "xsd xslt svg csproj config",
  }).flatMap(([language, names]) => names.split(" ").map((name) => [name, language] as const)),
);
// Not code, whatever shiki has for them.
const PLAIN = new Set(["log", "csv", "tsv"]);
const KNOWN = new Set(Object.keys(bundledLanguages));

/// The language a file of this name is written in, as shiki calls it; null
/// where there is nothing to colour.
export function languageOf(name: string): string | null {
  const whole = name.toLowerCase();
  const type = whole.slice(whole.lastIndexOf(".") + 1);
  if (PLAIN.has(type)) return null;
  return LANGUAGES.get(whole) ?? LANGUAGES.get(type) ?? (KNOWN.has(type) ? type : null);
}

/// Loaded with the first text that has a language, and kept.
let loading: ReturnType<typeof load> | undefined;
async function load() {
  const [{ createHighlighterCore }, { createOnigurumaEngine }] = await Promise.all([
    import("shiki/core"),
    import("shiki/engine/oniguruma"),
  ]);
  return createHighlighterCore({
    themes: [import("shiki/themes/dark-plus.mjs")],
    langs: [],
    engine: createOnigurumaEngine(import("shiki/wasm")),
  });
}

let latest = 0;

/// Colours the blocks in order and hands them to `post`, some at a time.
/// Stops when a newer request comes. Nothing is posted for a text without a
/// language.
export async function colour({ id, name, blocks }: Ask, post: (done: Coloured) => void) {
  latest = id;
  const lang = languageOf(name);
  if (!lang) return;
  const shiki = await (loading ??= load());
  await shiki.loadLanguage(bundledLanguages[lang as keyof typeof bundledLanguages]);
  let grammarState: GrammarState | undefined;
  let done: Piece[][] = [];
  let from = 0;
  let since = performance.now();
  for (let at = 0; at < blocks.length && latest === id; at++) {
    const text = blocks[at];
    // The end of the last line is not the start of another.
    const { tokens, fg, grammarState: state } = shiki.codeToTokens(text.replace(/\r?\n$/, ""), {
      lang,
      theme: THEME,
      grammarState,
      tokenizeMaxLineLength: LONGEST,
    });
    grammarState = state;
    done.push(pieces(text, tokens.flat(), fg));
    if (at < blocks.length - 1 && performance.now() - since < STINT) continue;
    post({ id, from, blocks: done });
    done = [];
    from = at + 1;
    await new Promise((rest) => setTimeout(rest));
    since = performance.now();
  }
}

/// The whole of `text` in pieces: the line ends between the tokens too.
function pieces(text: string, tokens: { content: string; offset: number; color?: string }[], plain?: string) {
  const all: Piece[] = [];
  const add = (some: string, colour: string | null) => {
    const last = all[all.length - 1];
    // White space has no colour of its own.
    if (last && (last[1] === colour || !some.trim())) last[0] += some;
    else if (some) all.push([some, colour]);
  };
  let end = 0;
  for (const { content, offset, color } of tokens) {
    add(text.slice(end, offset), null);
    end = offset + content.length;
    add(content, !color || color.toLowerCase() === plain?.toLowerCase() ? null : color);
  }
  add(text.slice(end), null);
  return all;
}
