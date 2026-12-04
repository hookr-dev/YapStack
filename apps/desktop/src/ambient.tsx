import React from "react";
import ReactDOM from "react-dom/client";
import { Ambient } from "@/components/ambient/Ambient";
import { isMac } from "@/lib/utils";
import "./index.css";

// The ambient surface has its own entry so its webview loads only what it
// draws: no store, no database, no main-window hooks.
window.addEventListener("contextmenu", (e) => e.preventDefault());
document.documentElement.dataset.platform = isMac ? "macos" : "windows";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Ambient />
  </React.StrictMode>,
);
