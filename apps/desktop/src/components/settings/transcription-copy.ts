import type { CaptureSourceDto } from "@/lib/tauri";

/// Copy for Settings › Transcription. The speech model's name appears only in
/// the (i) sheet and the Speech details fold (O-6).

export const SPEECH_MODEL_NAME = "Parakeet TDT v3 by NVIDIA";
export const SPEECH_MODEL_HOST = "huggingface.co";

export const LANGUAGES_SUMMARY = (count: number) =>
  `YapStack understands ${count} European languages and picks the one being spoken.`;
export const LANGUAGE_UNSUPPORTED_TITLE = (language: string) =>
  `${language} isn't supported yet.`;
export const LANGUAGE_UNSUPPORTED_BODY =
  "YapStack transcribes the languages in the list and detects which one is being spoken.";

export const FLOW_TITLE = "How your words get here";

export const FLOW_SPEAK_DETAIL: Record<CaptureSourceDto, string> = {
  MicOnly: "Your mic.",
  SystemOnly: "This computer's sound.",
  Mixed: "Your mic and this computer's sound.",
};
export const FLOW_RECOGNITION_DETAIL =
  "Turns speech into text on this computer. Your audio isn't sent anywhere to be transcribed.";
export const FLOW_TRANSCRIPT_LOCAL = "Saved in YapStack on this computer.";
export const FLOW_TRANSCRIPT_SYNCED =
  "Saved in YapStack on this computer. Sync sends an end-to-end encrypted copy to your other devices.";
export const FLOW_AI_DETAIL =
  "Only if you turn it on for a dictation slot or an insight. Then the text goes to the provider you chose.";

export const RECOGNITION_STATUS = {
  ready: "Ready",
  downloading: (percent: number) => `Downloading · ${percent}%`,
  preparing: "Getting ready",
  error: "Not working",
  idle: "Not started",
} as const;

export const DOWNLOAD_DISCLOSURE = (size: string | null, downloaded: boolean) =>
  `Speech recognition ${downloaded ? "was" : "is"} a one-time ${size ? `${size} ` : ""}download from ${SPEECH_MODEL_HOST}.`;

export const SHEET_LEAD =
  "Speech is turned into text on this computer. Your audio isn't sent anywhere to be transcribed.";
export const SHEET_STAYS_LOCAL = "Your audio and transcripts stay on this computer.";
export const SHEET_SYNCED =
  "Sync also sends your transcripts, and any audio you back up, end-to-end encrypted to your relay so your other devices can read them. The relay can't.";
export const SHEET_DOWNLOAD = `The speech model was downloaded once from ${SPEECH_MODEL_HOST}. That site saw an ordinary connection from this computer, like any download.`;
export const SHEET_AI =
  "AI rewrite sends text to the provider you chose, only when you turn it on.";

export const SETUP_FAILED_TITLE = "Transcription isn't working right now.";
export const DOWNLOAD_FAILED_TITLE = "Couldn't download speech recognition.";
export const SETUP_FAILED_BODY = "Your recordings and transcripts are safe.";
export const SWITCH_FAILED_BODY = "Transcription still works.";
export const MODEL_DOWNLOAD_FAILED_TITLE = "Couldn't download that speech model.";
export const MODEL_DELETE_FAILED_TITLE = "Couldn't delete that speech model.";
export const MODEL_ACTION_FAILED_BODY = "The speech model in use is unchanged.";
