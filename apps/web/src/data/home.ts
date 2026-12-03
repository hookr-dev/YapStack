/**
 * Homepage copy for yapstack.app ("The Live Session" direction).
 *
 * Release posture: describes the code on `main` as the current release.
 * Every claim is true on main. Sources are noted inline as `// src:` comments.
 * Never add: speaker identification/diarization, mobile apps, Linux,
 * calendar/Obsidian/MCP integrations, meeting auto-detection, testimonials,
 * user/star counts, ratings, or benchmarks not documented in CHANGELOG/ADRs.
 *
 * Shortcut strings: `mac` uses macOS glyphs, `win` uses Windows names.
 * The builder picks one by visitor OS and defaults to `mac` when unknown.
 */

const RELEASES = "https://github.com/hookr-dev/YapStack/releases/latest";
const REPO = "https://github.com/hookr-dev/YapStack";

export const home = {
  seo: {
    primaryKeyword: "private AI meeting notes",
    secondaryKeywords: [
      "offline meeting transcription",
      "AI note taker without bot",
      "open source meeting notes app",
      "voice dictation mac",
      "on-device transcription",
      "retroactive recording",
    ],
  },

  meta: {
    // 56 chars
    title: "YapStack: Private AI Meeting Notes, No Bot, Open Source",
    // 152 chars
    description:
      "Private AI meeting notes for Mac and Windows. Record and transcribe calls on your own computer, with no bot. Dictate into any app. Free and open source.",
    keywords: [
      "private AI meeting notes",
      "offline meeting transcription",
      "AI note taker without bot",
      "open source meeting notes app",
      "on-device transcription",
      "voice dictation Mac",
      "voice dictation Windows",
      "retroactive recording",
      "local LLM meeting notes",
    ],
  },

  jsonLd: {
    softwareApplication: {
      name: "YapStack",
      applicationCategory: "BusinessApplication",
      operatingSystem: "macOS 14+, Windows (x64)",
      license: "https://www.gnu.org/licenses/agpl-3.0.html",
      price: "0",
      priceCurrency: "USD",
      downloadUrl: RELEASES,
      // featureList: only things shipped on main.
      featureList: [
        "Records microphone and system audio without a meeting bot",
        "On-device speech-to-text in 25 languages",
        "Rewind: keep audio from before you pressed record",
        "AI meeting notes with timestamp citations",
        "Voice dictation into any app",
        "Full-text search across sessions, notes, transcripts and dictations",
        "Bring your own AI provider or a local model",
        "Optional self-hosted end-to-end encrypted sync",
      ],
    },
  },

  hero: {
    eyebrow: "Meeting notes and dictation for macOS and Windows",
    // H1. Contains the primary keyword naturally.
    headline: "Private AI meeting notes. No bot required.",
    headlineAlt: "Your calls, transcribed on your own computer.",
    // 29 words. Answers search intent inside the first 100 words.
    subhead:
      "YapStack records your mic and system audio, transcribes it on your computer, and turns it into searchable notes with citations. Or hold a shortcut and dictate into any app.",
    primaryCta: {
      label: "Download for macOS",
      sublabel: ".dmg · macOS 14+",
      href: RELEASES,
    },
    windowsCta: {
      label: "Download for Windows",
      sublabel: ".exe · x64",
      href: RELEASES,
    },
    secondaryCta: { label: "View source on GitHub", href: REPO },
    trustLine: [
      "Free",
      "Open source (AGPL-3.0)",
      "macOS & Windows",
      "No YapStack account",
      "Alpha",
    ],
  },

  worksWith: {
    line: "No bot joins your call. If it plays sound on your computer, YapStack can record it.",
    apps: [
      "Zoom",
      "Google Meet",
      "Microsoft Teams",
      "Slack huddles",
      "Discord",
      "Browser calls",
    ],
    footnote:
      "YapStack listens to your own audio devices. It does not connect to any meeting service.",
  },

  /**
   * Chapters in scroll order. The pinned app window advances through
   * `sessionState` as each chapter enters. All transcript references point at
   * `demoMeeting.transcript[].t`.
   */
  chapters: [
    {
      id: "record",
      railLabel: "Record",
      title: "Record any call without inviting a bot",
      body:
        "YapStack captures your microphone and your computer's audio as two separate streams, so nothing joins the meeting and nobody gets a bot notification. Speech becomes text on your own machine as people talk.",
      points: [
        "Capture modes: Mixed, Microphone Only, System Only.",
        "Lines are labelled You (mic) or Other (system audio). This is not speaker identification.",
        "English and 24 other European languages, detected automatically.",
      ],
      link: { label: "How bot-free recording works", href: "/features/bot-free-recording/" },
      secondaryLink: { label: "Meeting transcription", href: "/features/meeting-transcription/" },
      sessionState: {
        pane: "session",
        sidebar: "Folder 'Q3 Planning' (nested under 'Product') selected; session 'Q3 Roadmap Planning Sync' highlighted.",
        header: "Title 'Q3 Roadmap Planning Sync'. Red REC dot plus timer counting up from 0:00. Amber live waveform beside the timer.",
        transcript:
          "Top-anchored. Lines 0:00 (You, right bubble) and 0:42 (Other, left bubble) are already in; 1:19 develops from noise, then 2:01 fills in below it. Timer keeps counting.",
        notes: "Notes forming: the session title and one bullet (demoMeeting.liveNote), caret blinking.",
        activeElement: "REC timer and waveform (amber).",
        overlay: null,
      },
    },
    {
      id: "rewind",
      railLabel: "Rewind",
      title: "Forgot to hit record? Rewind and keep it",
      body:
        "While YapStack is capturing, it keeps the last few minutes of audio in memory. Start a session from that point in the past, and the audio you would have missed is saved and transcribed in the background while live transcription carries on. Buffered audio you never use is discarded and never written to disk.",
      points: [
        "Shortcut ⌘⌥R on macOS, Ctrl+Alt+R on Windows.",
        "Keep the whole buffer or just the last few minutes.",
      ],
      shortcut: { mac: "⌘⌥R", win: "Ctrl+Alt+R" },
      link: { label: "How Rewind works", href: "/features/rewind/" },
      sessionState: {
        pane: "session",
        sidebar: "Unchanged.",
        header:
          "Toolbar Rewind button opens the dropdown (strings in demoMeeting.rewind). Cursor lands on 'Full buffer (300s)'.",
        transcript:
          "The transcript stays visible, dimmed, while the playhead scrubs backwards to 0:00 on a thin timeline. A 'Processing prior audio' divider appears above the live tail (4:12). The rewound lines 0:00 to 2:01 backfill at the top, each developing from noise and returning to full strength.",
        notes: "Unchanged from Record.",
        activeElement: "Rewind dropdown, then the 'Processing prior audio' divider.",
        overlay: "Small caption: 'Rewind reaches back as far as the buffer holds.'",
      },
    },
    {
      id: "ask",
      railLabel: "Ask",
      title: "AI notes you can check against the recording",
      body:
        "Ask the meeting a question, or use one click for a summary, key points, action items or minutes. Every answer carries timestamp citations that jump to that moment in the transcript and audio. When the AI renames, tags, files or saves something for you, you can undo it.",
      points: [
        "One-click actions: Summarize, Key Points, Action Items, Meeting Minutes.",
        "Citations are timestamp chips. Click one to jump to that line and play it.",
        "Undo on every action the AI takes.",
        "Live Insights can comment on the transcript while the meeting is running. Off by default.",
      ],
      link: { label: "AI meeting notes with citations", href: "/features/ai-meeting-notes/" },
      secondaryLink: { label: "Live Insights", href: "/features/live-insights/" },
      sessionState: {
        pane: "session + chat",
        sidebar: "Unchanged.",
        header: "Recording stopped. Timer reads 8:16. Audio player bar appears.",
        transcript:
          "Full selection of demo lines visible. When a citation chip is hovered or reached by scroll, the matching bubble pulses amber and the transcript scrolls to it (5:17 first).",
        notes:
          "Chat panel: user bubble with demoMeeting.ai.question. Tool chips appear in order (demoMeeting.ai.toolCalls), each with Undo. Answer streams with amber ⏱ citation chips. Then notes pane fills with demoMeeting.ai.note.",
        activeElement: "Citation chip ⏱ 5:17 linked to the 5:17 bubble.",
        overlay: null,
      },
    },
    {
      id: "find",
      railLabel: "Find",
      title: "Find anything you've ever said",
      body:
        "One shortcut searches every folder, session, note, transcript line and dictation at once. Nested folders, tags and pins keep the archive in order. Give a folder some 'Context for AI' and the assistant knows what that folder is for.",
      points: [
        "Nested folders, tags, pins and drag-and-drop.",
        "AI suggests a folder for each session. Accept it or pick another.",
        "Copy or export a transcript as Markdown or plain text: all of it, just your side, or just theirs.",
      ],
      shortcut: { mac: "⌘K", win: "Ctrl+K" },
      link: { label: "Search and organize", href: "/features/search-and-organize/" },
      secondaryLink: { label: "Notes and transcripts", href: "/features/notes-and-transcripts/" },
      sessionState: {
        pane: "command palette over the session view",
        sidebar: "Dimmed behind the palette.",
        header: "Dimmed.",
        transcript: "Dimmed.",
        notes: "Dimmed.",
        activeElement:
          "⌘K palette with placeholder 'Search or type a command...'. Query 'workspaces' types in, then the four grouped hits in demoMeeting.search appear under their group headings.",
        overlay: null,
      },
    },
    {
      id: "dictate",
      railLabel: "Dictate",
      title: "Dictate into any app",
      body:
        "Hold a shortcut, speak, let go, and the text is pasted at your cursor in email, Slack, a doc or your code editor. Speech recognition runs on your device, so dictation works offline. Give a slot an AI profile and it cleans up filler and false starts before pasting.",
      points: [
        "Hold to talk, or switch to Toggle.",
        "Output to Paste, Clipboard Only or New Note. Paste goes through the clipboard and replaces what you had copied.",
        "Every dictation is kept in a searchable history.",
      ],
      shortcuts: [
        { slot: "Raw Dictation", mac: "⌃⇧D", win: "Ctrl+Shift+D" },
        { slot: "Clean & Focus", mac: "⌃⇧C", win: "Ctrl+Shift+C" },
        { slot: "Engineer", mac: "⌃⇧X", win: "Ctrl+Shift+X" },
      ],
      link: { label: "Voice dictation", href: "/features/voice-dictation/" },
      secondaryLink: { label: "AI dictation cleanup", href: "/features/ai-dictation-cleanup/" },
      sessionState: {
        pane: "the app window slides back; a fake chat-app compose box sits in front",
        sidebar: "Hidden.",
        header: "Hidden.",
        transcript: "Hidden.",
        notes: "Hidden.",
        activeElement:
          "Keycap chip ⌃⇧C held. Dictation bubble shows a live waveform with demoMeeting.dictation.raw developing. On release, the compose box receives demoMeeting.dictation.cleaned at the cursor.",
        overlay: "Small caption: 'Clean & Focus with an AI profile assigned'.",
      },
    },
    {
      id: "ai",
      railLabel: "Models",
      title: "Your AI, a local model, or none at all",
      body:
        "Connect a cloud provider, or run a model on your own machine. Transcription never needs AI, so you can skip it entirely. If a connection fails, YapStack tells you. It never quietly sends your text somewhere else.",
      points: [
        "AI Connections and Profiles: pick a different model for chat, actions and each dictation slot.",
        "Use a local model and no text leaves your machine.",
        "Every AI feature is optional.",
      ],
      providers: [
        "OpenAI",
        "OpenRouter",
        "Ollama",
        "LM Studio",
        "llama.cpp",
        "vLLM",
        "Any OpenAI-compatible endpoint",
      ],
      link: { label: "Bring your own AI", href: "/features/bring-your-own-ai/" },
      secondaryLink: { label: "Run a local LLM", href: "/guides/local-llm/" },
      sessionState: {
        pane: "session + chat",
        sidebar: "Unchanged.",
        header: "Unchanged.",
        transcript: "Unchanged.",
        notes:
          "Chat bar model pill opens. Options list 'Default', an OpenAI model, and a local Ollama model at http://127.0.0.1:11434/v1. Selection moves to the local model; the pill updates.",
        activeElement: "Model pill in the chat bar.",
        overlay: null,
      },
    },
    {
      id: "sync",
      railLabel: "Sync",
      title: "Sync across devices through a server you run",
      body:
        "Sync is off by default. Turn it on and your devices sync through a small relay you host yourself, with content encrypted on your device before it uploads. The relay stores ciphertext it cannot read.",
      points: [
        "Relay never sees transcripts, notes, titles, audio, AI prompts or your password.",
        "New devices are approved by comparing a security code on both screens.",
        "The relay runs on your own server with Docker.",
      ],
      link: { label: "Encrypted sync", href: "/features/encrypted-sync/" },
      secondaryLink: { label: "Self-host the relay", href: "/guides/self-host-sync-relay/" },
      sessionState: {
        pane: "two windows side by side (labelled 'MacBook' and 'Windows PC')",
        sidebar: "Both show 'Q3 Roadmap Planning Sync'.",
        header: "Both windows show the same completed session.",
        transcript:
          "A note edit on the first window travels as an encrypted packet (rendered as scrambled glyphs, never readable text) through a box labelled 'Your relay', then appears decrypted on the second window.",
        notes: "Edit: action item 'Priya: invite-and-roles flows by the 15th' gets ticked.",
        activeElement: "The packet in transit, shown as ciphertext.",
        overlay: "Label on the relay box: 'Stores ciphertext only'.",
      },
    },
  ],

  /**
   * Fictional demo meeting. Adapted from scripts/demo/seed_demo.py (HERO_RAW).
   * Timestamps are the seed script's computed segment starts.
   * `who` is the audio source, not a speaker: Me = mic, Them = system audio (the app's labels).
   */
  demoMeeting: {
    title: "Q3 Roadmap Planning Sync",
    folderPath: ["Product", "Q3 Planning"],
    tags: ["roadmap", "q3-planning", "decision"],
    duration: "8:16",
    /** What the notes pane holds while the meeting is still being recorded. */
    liveNote: {
      title: "Q3 Roadmap Planning Sync",
      bullet: "Goal: leave with a committed plan, not a wish list",
    },
    transcript: [
      { t: "0:00", who: "Me", text: "Alright, I think we're all here. Let's get into it. This is the Q3 roadmap sync, and the goal today is to walk out with a committed plan, not a wish list." },
      { t: "0:42", who: "Them", text: "So offline is the heaviest lift by far. The core problem is the sync engine wasn't designed for conflict resolution. We're talking a rewrite of the merge layer, not a patch." },
      { t: "1:19", who: "Me", text: "Eight percent. Okay. Priya, where's design on offline?" },
      { t: "2:01", who: "Them", text: "I can confirm that. Three of our top five accounts by revenue have flagged workspaces as a blocker to expanding seats." },
      { t: "4:12", who: "Me", text: "If I'm being honest, offline is the one that doesn't fit. It's the most expensive and the demand is the softest of the three." },
      { t: "4:32", who: "Them", text: "That's a good point, they're not independent. You basically can't do offline and workspaces in the same quarter without the sync rewrite blocking both." },
      { t: "5:17", who: "Me", text: "Agreed, I'll handle that messaging. Okay, decision: Q3 ships the mobile beta and shared workspaces. Offline mode moves to Q4. Let's lock it." },
      { t: "5:40", who: "Them", text: "I'll own workspaces backend and the permissions model directly. For mobile, I want to hand the TestFlight and packaging to Sam." },
      { t: "5:53", who: "Me", text: "Works. So Devin owns workspaces backend, Sam owns mobile build-and-release, with you reviewing." },
      { t: "5:58", who: "Them", text: "Yep. I'll have a TestFlight build in front of the team by end of next week, so we're not waiting until the end of the quarter to find out signing is broken." },
      { t: "6:11", who: "Me", text: "Love that, de-risk the boring stuff early. Priya, the workspaces design cycle, what do you need and when can the team review?" },
      { t: "6:20", who: "Them", text: "I need the permissions model from Devin locked by Wednesday. If I have that, I can have invite-and-roles flows ready for review by the fifteenth." },
      { t: "7:15", who: "Me", text: "Perfect. And I'll update the public roadmap doc, brief sales that workspaces is officially committed for Q3, and set up the beta TestFlight group." },
    ],
    rewind: {
      // Exact strings from apps/desktop/src/components/BackfillDropdown.tsx and
      // SessionHeader.tsx with a full 5-minute buffer (300s). Steps shown are
      // those shorter than the available audio (lib/backfill.ts: 30, 60, 120, 300).
      button: "Rewind (300s)",
      tooltip: "Rewind (300s available)",
      menu: ["Full buffer (300s)", "Last 30s", "Last 60s", "Last 120s"],
      shortcutLabel: "New Session (Rewind)",
      shortcut: { mac: "⌘⌥R", win: "Ctrl+Alt+R" },
      processingDivider: "Processing prior audio",
    },
    ai: {
      question: "Summarize the decisions and pull out the action items with owners.",
      toolCalls: [
        { label: "Added tags: roadmap, q3-planning, decision", undo: "Undo" },
        { label: "Saved decisions and action items to notes", undo: "Undo" },
      ],
      answer: [
        { text: "Decision: Q3 ships the mobile beta and shared workspaces. Offline mode moves to Q4.", cites: ["5:17"] },
        { text: "Offline was cut because it and workspaces both need the sync rewrite, so they block each other.", cites: ["4:32"] },
      ],
      actionItems: [
        { owner: "Devin", task: "TestFlight build in front of the team by end of next week", cites: ["5:58"] },
        { owner: "Priya", task: "Invite-and-roles flows ready for review by the 15th", cites: ["6:20"] },
        { owner: "Maya", task: "Update the roadmap doc, brief sales, set up the beta TestFlight group", cites: ["7:15"] },
      ],
      note: {
        title: "Q3 Roadmap: Decisions & Action Items",
        lines: [
          "Q3 ships the mobile beta and shared workspaces. ⏱ 5:17",
          "Offline mode moves to Q4.",
          "☐ Devin: TestFlight build by end of next week ⏱ 5:58",
          "☐ Priya: invite-and-roles flows by the 15th ⏱ 6:20",
          "☐ Maya: roadmap doc, sales brief, beta group ⏱ 7:15",
        ],
      },
      oneClickActions: ["Summarize", "Key Points", "Action Items", "Meeting Minutes"],
    },
    search: {
      shortcut: { mac: "⌘K", win: "Ctrl+K" },
      placeholder: "Search or type a command...",
      query: "workspaces",
      // Group headings are the real CommandGroup headings in SearchCommand.tsx.
      hits: [
        { group: "Sessions", title: "Q3 Roadmap Planning Sync", detail: "Q3 Planning · 8:16" },
        { group: "Notes", title: "Q3 Roadmap: Decisions & Action Items", detail: "Q3 ships the mobile beta and shared workspaces." },
        { group: "Transcripts", title: "Q3 Roadmap Planning Sync · 2:01", detail: "…flagged workspaces as a blocker to expanding seats." },
        { group: "Dictations", title: "Clean & Focus", detail: "For shared workspaces we need viewer, editor, and admin roles…" },
      ],
    },
    dictation: {
      slot: "Clean & Focus",
      keys: { mac: "⌃⇧C", win: "Ctrl+Shift+C" },
      target: "Message to #product",
      raw: "uh so the the main thing is we need to like ship the the mobile beta before before end of quarter you know and workspaces too",
      cleaned: "The main priority is shipping the mobile beta before the end of the quarter, along with shared workspaces.",
      note: "Cleanup runs only when the slot has an AI profile. Raw Dictation pastes exactly what you said.",
    },
  },

  privacyLedger: {
    heading: "What leaves your machine",
    intro:
      "Speech-to-text runs on your computer, and your audio, transcripts and notes are saved to your disk. Here is the complete list of what does use the network.",
    rows: [
      {
        when: "Normal use",
        what:
          "Your audio, transcripts and notes never leave your machine. The app checks for updates, downloads its speech model once on first use, and sends anonymous usage stats with no content, which you can turn off.",
      },
      {
        when: "AI features (optional)",
        what:
          "If you connect a cloud AI provider, the text you send it goes to that provider. Use a local model and nothing leaves.",
      },
      {
        when: "Sync (optional, off by default)",
        what:
          "Encrypted changes and encrypted audio go to the relay you run. It sees account and device metadata, never your content.",
      },
    ],
    footnote: "Recording consent and compliance with local law are your responsibility.",
    link: { label: "Full privacy details", href: "/privacy/" },
    secondaryLink: { label: "On-device speech-to-text", href: "/features/on-device-speech-to-text/" },
  },

  openSource: {
    heading: "Free and open source, for good",
    body:
      "YapStack is free, with no feature paywall. The source is public under AGPL-3.0-only, so you can read exactly what it does with your audio. LICENSING.md makes four commitments about how any commercial side will work.",
    promises: [
      {
        title: "AGPL-3.0-only, no CLA",
        text: "We never collect relicensing rights, so the project cannot be switched to a proprietary license.",
      },
      {
        title: "Limits, never features",
        text: "Any hosted tier may differ only in quantitative limits. No feature is ever withheld from the open-source build.",
      },
      {
        title: "Self-hosting is the top tier, forever",
        text: "A self-hosted relay defaults to unlimited everything.",
      },
      {
        title: "Zero phone-home",
        text: "The relay's only outbound calls go to the storage and database you configure. It cannot be remotely disabled.",
      },
    ],
    links: [
      { label: "Our open-source promise", href: "/open-source/" },
      { label: "Source on GitHub", href: REPO },
      { label: "LICENSING.md", href: `${REPO}/blob/main/LICENSING.md` },
    ],
  },

  featureIndex: {
    heading: "Every feature",
    intro:
      "Each feature has its own page with the details, shortcuts and limits.",
    groups: [
      {
        name: "Capture",
        items: [
          { href: "/features/meeting-transcription/", label: "Meeting transcription", line: "Turn any call into a transcript on your own computer." },
          { href: "/features/bot-free-recording/", label: "Bot-free recording", line: "Record mic and system audio. Nothing joins the meeting." },
          { href: "/features/rewind/", label: "Rewind", line: "Keep the minutes before you pressed record." },
          { href: "/features/on-device-speech-to-text/", label: "On-device speech-to-text", line: "Fast transcription on your computer, in 25 languages." },
        ],
      },
      {
        name: "Dictation",
        items: [
          { href: "/features/voice-dictation/", label: "Voice dictation", line: "Hold a shortcut and type with your voice in any app." },
          { href: "/features/ai-dictation-cleanup/", label: "AI dictation cleanup", line: "Strip filler and false starts with your own prompts." },
        ],
      },
      {
        name: "AI",
        items: [
          { href: "/features/ai-meeting-notes/", label: "AI meeting notes", line: "Summaries and action items with timestamp citations." },
          { href: "/features/live-insights/", label: "Live Insights", line: "AI commentary on the transcript while the meeting runs." },
          { href: "/features/bring-your-own-ai/", label: "Bring your own AI", line: "OpenAI, OpenRouter, or a local model. Or none." },
        ],
      },
      {
        name: "Notes & search",
        items: [
          { href: "/features/notes-and-transcripts/", label: "Notes and transcripts", line: "Rich-text notes beside an editable transcript, with version history." },
          { href: "/features/audio-playback/", label: "Audio playback", line: "Replay at 0.5× to 2× and jump from any timestamp." },
          { href: "/features/search-and-organize/", label: "Search and organize", line: "⌘K search, nested folders, tags and pins." },
        ],
      },
      {
        name: "Desktop & sync",
        items: [
          { href: "/features/desktop-integration/", label: "Desktop integration", line: "Menu bar and tray app with global shortcuts." },
          { href: "/features/encrypted-sync/", label: "Encrypted sync", line: "Optional end-to-end encrypted sync through a relay you host." },
        ],
      },
    ],
    allLink: { label: "All features", href: "/features/" },
  },

  platform: {
    line: "macOS and Windows · Linux and mobile not available",
    links: [
      { label: "YapStack for Mac", href: "/mac/" },
      { label: "YapStack for Windows", href: "/windows/" },
    ],
  },

  faq: [
    {
      q: "Does a bot join my Zoom, Google Meet or Teams calls?",
      a: "No. YapStack records your microphone and your computer's system audio directly, so it works with any meeting app without adding a participant to the call.",
    },
    {
      q: "Does it work offline?",
      a: "Yes, after a one-time speech model download. Recording, transcription, dictation, notes and search all run locally. You only need a connection for cloud AI or sync, and both are optional.",
    },
    {
      q: "Is YapStack really free?",
      a: "Yes. It is free and open source under AGPL-3.0-only, with no feature paywall and no YapStack account. Cloud AI needs your own provider account, or you can use a local model.",
    },
    {
      q: "Which languages does it transcribe?",
      a: "English and 24 other European languages, detected automatically. Other languages are not supported yet.",
    },
    {
      q: "Does it know who is speaking?",
      a: "No. Lines are labelled Me or Them based on which audio source they came from: your microphone or your computer's audio. It does not identify individual speakers.",
    },
    {
      q: "What if I forget to press record?",
      a: "Press ⌘⌥R (Ctrl+Alt+R on Windows). YapStack keeps the last 5 minutes of audio in memory by default, up to 10, and starts the session from that point. Unused buffered audio is discarded and never saved.",
    },
  ],
  faqLink: { label: "More questions", href: "/faq/" },

  finalCta: {
    heading: "Your next meeting can stay on your computer",
    body:
      "Free and open source, for macOS and Windows.",
    buttons: [
      { label: "Download for macOS", href: RELEASES, variant: "primary" },
      { label: "Download for Windows", href: RELEASES, variant: "secondary" },
      { label: "View on GitHub", href: REPO, variant: "ghost" },
    ],
    alphaNote: "YapStack is in alpha, so data formats may change between releases.",
    links: [
      { label: "Getting started", href: "/guides/getting-started/" },
      { label: "Changelog", href: "/changelog/" },
    ],
  },
} as const;

export type Home = typeof home;
