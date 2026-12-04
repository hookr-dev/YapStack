import React from "react";
import ReactDOM from "react-dom/client";
import { TrayPanel } from "@/components/tray-panel/TrayPanel";
import { isMac } from "@/lib/utils";
import "./index.css";

// The panel has its own entry so its webview loads only what it draws: no
// store, no database, no main-window hooks.
window.addEventListener("contextmenu", (e) => e.preventDefault());
// Picks the platform's panel tint and type sizes in index.css.
document.documentElement.dataset.platform = isMac ? "macos" : "windows";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <TrayPanel />
  </React.StrictMode>,
);
