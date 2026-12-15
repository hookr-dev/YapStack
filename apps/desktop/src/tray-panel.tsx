import React from "react";
import ReactDOM from "react-dom/client";
import { TrayPanel } from "@/components/tray-panel/TrayPanel";
import "./index.css";

// The panel has its own entry so its webview loads only what it draws: no
// store, no database, no main-window hooks.
window.addEventListener("contextmenu", (e) => e.preventDefault());

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <TrayPanel />
  </React.StrictMode>,
);
