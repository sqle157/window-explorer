import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import Box from "./Box";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    {/* The search box is a window of its own on the same page. */}
    {location.search === "?box" ? <Box /> : <App />}
  </React.StrictMode>,
);
