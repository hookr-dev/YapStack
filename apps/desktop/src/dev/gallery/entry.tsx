import ReactDOM from "react-dom/client";
import { useAppStore } from "@/stores/appStore";
import { installTauriShim } from "./ipc";
import { EMPTY_LIBRARY } from "./library";
import { STATES_BY_ID } from "./states";
import { GalleryFrame, GalleryIndex, type GalleryTheme } from "./Gallery";

const params = new URLSearchParams(window.location.search);
const state = STATES_BY_ID.get(params.get("state") ?? "");
const library = state?.library?.(Date.now()) ?? EMPTY_LIBRARY;
installTauriShim(() => library, state?.commands?.());

const root = ReactDOM.createRoot(document.getElementById("root")!);

if (state) {
  const theme: GalleryTheme = params.get("theme") === "dark" ? "dark" : "light";
  document.documentElement.classList.toggle("dark", theme === "dark");
  const { settings } = useAppStore.getState();
  useAppStore.setState({ settings: { ...settings, theme }, ...state.store?.() });
  root.render(<GalleryFrame state={state} />);
} else {
  document.documentElement.classList.toggle(
    "dark",
    window.matchMedia("(prefers-color-scheme: dark)").matches,
  );
  root.render(<GalleryIndex />);
}
