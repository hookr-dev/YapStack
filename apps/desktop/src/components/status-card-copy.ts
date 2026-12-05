/// Status card copy the renderer owns. The status words themselves come from
/// the Rust presence payload.
export const MIC_FALLBACK_LABEL = "Your mic";
export const SYSTEM_SOUND_LABEL = "This computer's sound";
export const DIAGNOSTICS_LINK = "Diagnostics…";
export const BACKGROUND_CATCHING_UP = "Catching up on earlier audio";
export const backgroundDownloading = (percent: number) =>
  `Downloading speech recognition · ${percent}%`;
export const rewindReady = (seconds: number) =>
  `Rewind: ${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")} ready`;
