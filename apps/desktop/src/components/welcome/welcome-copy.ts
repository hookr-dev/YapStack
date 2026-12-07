/// Copy for the first-run setup flow. Owner-ruled strings live here so tests
/// reference the constants rather than restating the words.

export const SETUP_LABEL = "YapStack setup";
export const NOT_NOW = "Not now";
export const BACK = "Back";
export const CONTINUE = "Continue";
export const SKIP = "Skip";
export const SKIP_FOR_NOW = "Skip for Now";
export const RESUMED = "Picked up where you left off.";
export const PROGRESS_LABEL = "Setup progress";
export const SPEECH_CHIP = "Speech model";

export const WELCOME_TITLE = "Welcome to YapStack";
export const WELCOME_BODY =
  "It transcribes your meetings, types what you say into any app, and can rewind the last few minutes of sound, all on this computer.";
export const WELCOME_NOTE =
  "Setup takes about a minute. Everything here can be changed later in Settings.";
export const GET_STARTED = "Get Started";

export const MIC_TITLE = "Let YapStack hear you";
export const MIC_TITLE_WINDOWS = "Check your microphone";
export const MIC_BODY = "YapStack listens only when you record, dictate, or turn on Rewind.";
export const MIC_BODY_WINDOWS =
  "Say a few words. On Windows, this computer's audio needs no extra permission, so meetings capture both sides.";
export const MIC_ALLOW = "Allow Microphone";
export const MIC_ASKING = "Waiting for your answer…";
export const MIC_NOTHING_RECORDED = "Nothing is recorded during this check.";
export const MIC_SAY_SOMETHING = "Say something to test it.";
export const MIC_HEARD = "YapStack can hear you.";
export const MIC_OFF = "The mic is off for YapStack.";
export const MIC_OFF_HOW =
  "In System Settings, open Privacy & Security › Microphone and turn on YapStack. This page notices the change on its own.";
export const MIC_WAITING = "Waiting for the change in System Settings…";
export const DEFAULT_DEVICE = "System Default";
export const DEVICE_LABEL = "Microphone";

export const WINDOWS_MIC_TITLE = "Check Windows mic access";
export const WINDOWS_MIC_BODY =
  "Windows has one switch that lets desktop apps use the microphone. YapStack needs it on.";
export const WINDOWS_MIC_SWITCH = "Let desktop apps access your microphone";
export const WINDOWS_MIC_WHERE = "Settings › Privacy & security › Microphone";
export const WINDOWS_MIC_ON = "On";
export const WINDOWS_MIC_OFF = "Off";
export const WINDOWS_MIC_BLOCKED =
  "Windows is blocking the mic for desktop apps. Turn this switch on and the page updates on its own.";
export const WINDOWS_MIC_WAITING = "Waiting for the change in Windows Settings…";

export const SYSTEM_AUDIO_TITLE = "Hear the other side of calls";
export const SYSTEM_AUDIO_BODY =
  "To record what others say in a meeting, YapStack needs this computer's audio. macOS files that under Screen & System Audio Recording. YapStack keeps the sound and never captures your screen.";
export const SYSTEM_AUDIO_YOU = "Your voice";
export const SYSTEM_AUDIO_YOU_FROM = "From the microphone";
export const SYSTEM_AUDIO_OTHERS = "Everyone else on the call";
export const SYSTEM_AUDIO_OTHERS_FROM = "From this computer's audio";
export const READY = "Ready";
export const NOT_SET_UP = "Not set up";
export const ALLOWED = "Allowed";
export const OFF = "Off";
export const SYSTEM_AUDIO_ALLOW = "Allow…";
export const SYSTEM_AUDIO_NOTE_OPEN = "Optional. Without it, meeting recordings only have your side.";
export const SYSTEM_AUDIO_NOTE_ASKED =
  "If you allowed it, macOS applies this after YapStack reopens. You can do that at the end of setup.";
export const SYSTEM_AUDIO_NOTE_OFF =
  "Recordings will use your mic only. You can change this in Settings › Recording.";

export const SPEECH_TITLE = "Download speech recognition";
export const SPEECH_BODY =
  "Speech turns into text on this computer, so YapStack needs its speech model once. Your audio is never uploaded to be transcribed.";
export const SPEECH_MODEL = "Model";
export const SPEECH_SIZE = "Size";
export const SPEECH_SIZE_VALUE = (size: string) => `${size}, downloaded once`;
export const SPEECH_FROM = "From";
export const SPEECH_KEPT = "Kept";
export const SPEECH_KEPT_VALUE = "On this computer";
export const SPEECH_PROGRESS = (percent: number, of: string | null) =>
  of ? `${percent}% of ${of}` : `${percent}%`;
export const SPEECH_PREPARING = "Getting speech ready…";
export const SPEECH_READY = (size: string | null) =>
  size ? `Ready · ${size} on this computer` : "Ready on this computer";
export const SPEECH_BACKGROUND = "You can keep going. It finishes in the background.";
export const SPEECH_FAILED = "The download stopped.";
export const TRY_AGAIN = "Try Again";

export const PRACTICE_TITLE = "Try your first dictation";
export const PRACTICE_BODY =
  "Hold the shortcut, say a sentence, then let go. Your words land where the cursor is.";
export const PRACTICE_TOGGLE_BODY =
  "Press the shortcut, say a sentence, then press it again. Your words land where the cursor is.";
export const PRACTICE_FIELD = "Practice box";
export const PRACTICE_PLACEHOLDER = "Click here, then hold the shortcut and talk.";
export const PRACTICE_HINT = "Hold the keys, or hold this:";
export const HOLD_TO_TALK = "Hold to Talk";
export const PRACTICE_NEEDS_MIC = "Dictation needs the microphone.";
export const SET_UP_MIC = "Set Up Mic";
export const PRACTICE_WAITING = "Getting speech ready…";
export const PRACTICE_OFF = "Dictation is off.";
export const TURN_ON = "Turn On";
export const PRACTICE_DONE = "That's it. It works the same in any app.";
export const HUD_DICTATING = "Dictating";
export const HUD_TRANSCRIBING = "Transcribing";
export const HUD_PASTED = "Pasted";
export const HUD_NO_SPEECH = "Hold a little longer while you talk";
export const HUD_NO_INPUT = "No audio detected";
export const HUD_FAILED = "That didn't work. Try again.";

export const PASTE_ASK = "Let YapStack paste into other apps";
export const PASTE_ASK_OPEN =
  "macOS needs Accessibility allowed for this. Until then, your words are copied.";
export const PASTE_ASK_OFF = "Off. Your words are copied, then you press ⌘V.";

export const AI_TITLE = "Rewrite with AI, if you want";
export const AI_BODY = "A model you choose can tidy dictations and summarize meetings.";
export const AI_NOTE =
  "Nothing is sent anywhere until you connect a provider. Speech recognition never needs one.";
export const AI_SKIP = "Continue Without AI";

export const DONE_TITLE = "You're set";
export const DONE_WHERE = (where: string) => `YapStack is in the ${where}`;
export const DONE_WHERE_MAC = "menu bar";
export const DONE_WHERE_WINDOWS = "system tray, next to the clock";
export const DONE_WHERE_NOTE = "Click its icon to record, turn on Rewind, or see recent dictations.";
export const DONE_DICTATES = "dictates into any app";
export const DONE_DICTATES_NOTE = "Change shortcuts in Settings › Dictation.";
export const DONE_PASTES = "Pastes into other apps";
export const DONE_PASTES_NOTE = "Your words land where the cursor is.";
export const DONE_COPIES = "Copies your words";
export const DONE_COPIES_NOTE = "Press ⌘V to paste. Allow pasting any time in Settings › Dictation.";
export const DONE_REOPEN = "Reopen once for call audio";
export const DONE_REOPEN_NOTE = "macOS turns on this computer's audio after YapStack restarts.";
export const QUIT_AND_REOPEN = "Quit & Reopen";
export const START = "Start Using YapStack";

export const FINISH_SETUP = "Finish setup";
export const FINISH_SETUP_LABEL = (left: number) => `Finish setup, ${left} left`;

/// Shared with the status card and the stopped-paste toast.
export const HELPER_STEP = "Turn on YapStack in the list, then come back.";
export const OPEN_SYSTEM_SETTINGS = "Open System Settings";
export const OPEN_WINDOWS_SETTINGS = "Open Windows Settings";

export const PASTE_BLOCKED_TITLE = "Paste needs your permission";
export const PASTE_BLOCKED_BODY =
  "Your words were copied instead. Allow YapStack in System Settings, then paste with ⌘V.";
export const PASTE_BLOCKED_ACTION = "Show me how";
