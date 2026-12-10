/// Copy for the first-run welcome checklist. Owner-ruled strings live here so
/// tests reference the constants rather than restating the words.

export const WELCOME_TITLE = "Welcome to YapStack";
export const WELCOME_LEAD =
  "Check these and you're ready. Everything after the first two can wait.";

export const SPEECH_TITLE = "Speech recognition";
export const SPEECH_DONE = (size: string | null) =>
  size ? `Ready · ${size} on this computer` : "Ready on this computer";

export const MIC_TITLE = "Your mic";
export const MIC_OPEN = "Say a few words to check that YapStack can hear you.";
export const MIC_TEST = "Test your mic";
export const MIC_LISTENING = "Listening. Say something.";
export const MIC_DONE = "YapStack can hear you";
export const MIC_BLOCKED = "Your mic is turned off for YapStack in System Settings.";

export const WINDOWS_MIC_TITLE = "Windows is blocking your mic";
export const WINDOWS_MIC_BODY =
  "Turn on 'Let desktop apps access your microphone', then come back.";

export const DICTATION_TITLE = "Your first dictation";
export const DICTATION_HOLD = (key: string) =>
  `Hold ${key} in any app, speak, then let go. Your words are typed where you were.`;
export const DICTATION_TOGGLE = (key: string) =>
  `Press ${key} in any app, speak, then press it again. Your words are typed where you were.`;
export const DICTATION_OFF = "Dictation is off.";
export const DICTATION_TURN_ON = "Turn on dictation";
export const DICTATION_DONE = "You've dictated";

export const SYSTEM_AUDIO_TITLE = "This computer's sound";
export const SYSTEM_AUDIO_OPEN =
  "To hear the other side of calls, macOS needs Screen Recording allowed. Until then, recordings use your mic only.";
export const SYSTEM_AUDIO_DONE = "Allowed";
export const SYSTEM_AUDIO_ALLOW = "Allow";
export const SYSTEM_AUDIO_BLOCKED =
  "Screen Recording is off for YapStack, so recordings use your mic only.";

export const PASTE_TITLE = "Paste into other apps";
export const PASTE_OPEN =
  "Dictation pastes your words by pressing ⌘V for you. macOS needs Accessibility allowed for that, and asks about System Events on the first paste.";
export const PASTE_ROW_BLOCKED = "macOS is stopping YapStack from pasting.";
export const PASTE_DONE = "Allowed";

export const PASTE_BLOCKED_TITLE = "Paste needs your permission";
export const PASTE_BLOCKED_BODY =
  "Your words were copied instead. Allow YapStack in System Settings, then paste with ⌘V.";
export const PASTE_BLOCKED_ACTION = "Show me how";

export const HELPER_STEP = "Turn on YapStack in the list, then come back.";
export const HELPER_STEP_RELAUNCH =
  "Turn on YapStack in the list, then quit and reopen YapStack.";
export const OPEN_SYSTEM_SETTINGS = "Open System Settings";
export const OPEN_WINDOWS_SETTINGS = "Open Windows settings";
export const QUIT_AND_REOPEN = "Quit and reopen";

export const AI_TITLE = "AI rewrite";
export const AI_OPEN =
  "Tidy dictations and summarize recordings with a provider you choose. It stays off until you connect one.";
export const AI_CONNECT = "Connect a provider";
export const AI_DONE = "A provider is connected";

export const SYNC_TITLE = "Use on more than one device";
export const SYNC_OPEN =
  "Sync keeps your notes the same everywhere, end-to-end encrypted to a relay you run.";
export const SYNC_SET_UP = "Set up sync";
export const SYNC_DONE = "Sync is on";

export const OPTIONAL = "Optional";

export const START = "Start using YapStack";
export const FINISH_LATER = "Finish later";
export const NOT_NOW = "Not now";
export const YOURE_SET = (record: string, dictate: string) =>
  `You're set. New recording: ${record}. Dictate: ${dictate}.`;
export const WHAT_LEAVES_LINK = "What leaves this computer";
export const ANALYTICS_CHANGE = "Change";

export const FINISH_SETUP = (left: number) => `Finish setup · ${left} left`;
