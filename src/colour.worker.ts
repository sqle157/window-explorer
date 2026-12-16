import { colour, type Ask } from "./colour";

// Off the page's own thread: the first text of a language takes up to a
// quarter of a second to begin.
onmessage = (e: MessageEvent<Ask>) =>
  colour(e.data, (done) => postMessage(done)).catch((error) => console.error("Not coloured:", error));
