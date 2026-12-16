import Foundation

/// The iPhone's settings pages, in the order the desktop's settings sidebar lists its own.
public enum SettingsPage: String, CaseIterable, Hashable, Sendable {
    case general, recording, speechRecognition, keyboard, dictation, ai, sync, about

    public var title: String {
        switch self {
        case .general: "General"
        case .recording: "Recording"
        case .speechRecognition: "Speech recognition"
        case .keyboard: "Keyboard"
        case .dictation: "Dictation"
        case .ai: "AI"
        case .sync: "Sync"
        case .about: "Help and about"
        }
    }
}

/// One searchable settings row. Keywords reuse the desktop's `SETTINGS_INDEX` synonyms
/// for the rows both apps have, so a search finds the same thing on either.
public struct SettingEntry: Identifiable, Hashable, Sendable {
    public let id: String
    public let page: SettingsPage
    public let title: String
    public let keywords: [String]
}

private let speechEngineWords = [
    "parakeet", "nvidia", "whisper", "model", "engine", "neural engine", "accelerator", "core ml", "coreml",
    "gpu", "cpu",
]

public enum SettingsIndex {
    public static let entries: [SettingEntry] = [
        SettingEntry(
            id: "haptics", page: .general, title: "Haptics",
            keywords: ["vibration", "feedback", "taps", "buzz"]
        ),
        SettingEntry(
            id: "analytics", page: .general, title: "Usage analytics",
            keywords: ["privacy", "telemetry", "tracking", "usage data"]
        ),
        SettingEntry(
            id: "microphone", page: .recording, title: "Microphone",
            keywords: [
                "capture source", "input device", "mic", "system audio", "computer sound", "headset", "audio input",
                "meeting",
            ]
        ),
        SettingEntry(
            id: "speech-recognition", page: .speechRecognition, title: "Speech recognition",
            keywords: speechEngineWords + ["transcription engine", "on device", "download", "model files", "ane"]
        ),
        SettingEntry(
            id: "languages", page: .speechRecognition, title: "Languages",
            keywords: ["language", "english", "multilingual", "supported languages", "accuracy"]
        ),
        SettingEntry(
            id: "keep-microphone-ready", page: .keyboard, title: "Stay ready for",
            keywords: [
                "keyboard dictation", "keep microphone ready", "ready", "dictate", "voice typing", "live activity",
                "session", "minutes", "warm",
            ]
        ),
        SettingEntry(
            id: "keyboard-autocorrect", page: .keyboard, title: "Autocorrect",
            keywords: ["autocorrect", "spelling", "correction", "typing", "suggestions"]
        ),
        SettingEntry(
            id: "keyboard-learned-words", page: .keyboard, title: "Reset learned words",
            keywords: ["learned words", "dictionary", "predictions", "next word", "reset", "forget"]
        ),
        SettingEntry(
            id: "dictation-slots", page: .dictation, title: "Dictation slots",
            keywords: [
                "slot", "shortcut", "keybind", "style", "verbatim", "standard", "formal", "casual", "prompt", "output",
                "paste", "ai rewrite", "model", "profile",
            ]
        ),
        SettingEntry(
            id: "providers", page: .ai, title: "Providers",
            keywords: [
                "connection", "connections", "connect", "profile", "profiles", "api key", "openai", "openrouter",
                "ollama", "lm studio", "llama.cpp", "local server", "base url", "endpoint",
            ]
        ),
        SettingEntry(
            id: "sync", page: .sync, title: "Sync",
            keywords: [
                "devices", "account", "sign in", "sign out", "password", "server", "relay", "self-hosted", "encryption",
                "end-to-end", "audio backup", "downloaded audio", "connection", "computer", "share",
            ]
        ),
        SettingEntry(
            id: "recording-log", page: .about, title: "Recording log",
            keywords: ["log", "logs", "debug", "diagnostics", "troubleshoot", "support", "errors"]
        ),
        SettingEntry(
            id: "version", page: .about, title: "Version",
            keywords: ["update", "upgrade", "release", "about"]
        ),
    ]

    /// Title hits rank above keyword hits, and prefix hits above substring hits, as on the
    /// desktop. Index order breaks ties, so results read in page order.
    public static func search(_ query: String, in entries: [SettingEntry] = entries) -> [SettingEntry] {
        let q = fold(query.trimmingCharacters(in: .whitespacesAndNewlines))
        guard !q.isEmpty else { return [] }
        return entries.enumerated()
            .compactMap { index, entry -> (rank: Int, index: Int, entry: SettingEntry)? in
                rank(entry, q).map { ($0, index, entry) }
            }
            .sorted { ($0.rank, $0.index) < ($1.rank, $1.index) }
            .map(\.entry)
    }

    private static func rank(_ entry: SettingEntry, _ q: String) -> Int? {
        let title = fold(entry.title)
        if title.hasPrefix(q) { return 0 }
        if title.contains(q) { return 1 }
        let keywords = entry.keywords.map(fold)
        if keywords.contains(where: { $0.hasPrefix(q) }) { return 2 }
        if keywords.contains(where: { $0.contains(q) }) { return 3 }
        return nil
    }

    /// Lowercase and strip diacritics, so "resume" finds "résumé".
    private static func fold(_ text: String) -> String {
        text.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: nil).lowercased()
    }
}
