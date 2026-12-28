/// Opens the stats of the finished recording on screen, from anywhere in the app.
export function openSessionStats() {
  window.dispatchEvent(new CustomEvent("yapstack:open-session-stats"));
}
