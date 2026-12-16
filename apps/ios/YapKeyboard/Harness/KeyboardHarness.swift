#if DEBUG
import Foundation
import ObjectiveC
import UIKit
import notify
import os
import YapCore
import YapKeyboardUI

/// Debug-only UI capture hook. A UI test posts the Darwin notification
/// `dev.yapstack.harness.seed.<name>`, and the keyboard on screen shows that seed's fixed state,
/// with no microphone, recognizer or network. Once the seed is in the state, the keyboard posts
/// `dev.yapstack.harness.applied.<name>`, so the test fails instead of shooting the wrong state.
/// After each seed the keyboard logs its geometry under the `dev.yapstack.harness` subsystem, so a
/// script can measure the space around it.
enum KeyboardHarness {
    static let prefix = "dev.yapstack.harness.seed."
    static let appliedPrefix = "dev.yapstack.harness.applied."
    static let log = Logger(subsystem: "dev.yapstack.harness", category: "geometry")

    @MainActor static weak var controller: KeyboardViewController?
    @MainActor static var lastSeed: String?
    /// Survives the keyboard reappearing, so a whole pass can run with the device's inset.
    @MainActor static var simulatedTopInset: CGFloat = 0

    @MainActor static func install() {
        swizzle(#selector(UIViewController.viewDidAppear(_:)), with: #selector(KeyboardViewController.harness_viewDidAppear(_:)))
        swizzle(#selector(UIViewController.viewDidLayoutSubviews), with: #selector(KeyboardViewController.harness_viewDidLayoutSubviews))
        for seed in KeyboardSeed.all {
            var token: Int32 = 0
            notify_register_dispatch(prefix + seed.name, &token, .main) { _ in
                MainActor.assumeIsolated { apply(seed.name) }
            }
        }
        // Answers only when no emoji fell back to the shared emoji font, so a test waiting on it fails otherwise.
        var fallbackToken: Int32 = 0
        notify_register_dispatch("dev.yapstack.harness.emojiFallbacks", &fallbackToken, .main) { _ in
            MainActor.assumeIsolated {
                if EmojiRendering.fallbacks == 0 { notify_post("dev.yapstack.harness.emojiFallbacks.none") }
            }
        }
        var token: Int32 = 0
        notify_register_dispatch("dev.yapstack.harness.geometry", &token, .main) { _ in
            MainActor.assumeIsolated { logGeometry(reason: "request") }
        }
        // iOS 27 on a device gives the keyboard's input view a top safe-area inset of about 17pt;
        // the simulator gives none. These add or remove that inset, to see what each state does with it.
        for inset in [0, 17] {
            var token: Int32 = 0
            notify_register_dispatch("dev.yapstack.harness.topInset.\(inset)", &token, .main) { _ in
                MainActor.assumeIsolated {
                    simulatedTopInset = CGFloat(inset)
                    controller?.additionalSafeAreaInsets.top = simulatedTopInset
                    if let seed = lastSeed { apply(seed) }
                }
            }
        }
    }

    private static func swizzle(_ original: Selector, with replacement: Selector) {
        let type: AnyClass = KeyboardViewController.self
        guard let a = class_getInstanceMethod(type, original), let b = class_getInstanceMethod(type, replacement) else {
            assertionFailure("KeyboardHarness can't swizzle \(original) with \(replacement)")
            return
        }
        if class_addMethod(type, original, method_getImplementation(b), method_getTypeEncoding(b)) {
            class_replaceMethod(type, replacement, method_getImplementation(a), method_getTypeEncoding(a))
        } else {
            method_exchangeImplementations(a, b)
        }
    }

    @MainActor static func apply(_ name: String) {
        guard let controller, let seed = KeyboardSeed.all.first(where: { $0.name == name }) else {
            log.error("seed \(name, privacy: .public) has no keyboard on screen")
            return
        }
        lastSeed = name
        KeyboardSeed.reset(controller.state)
        seed.apply(controller.state)
        notify_post(appliedPrefix + name)
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { logGeometry(reason: "seed \(name)") }
    }

    @MainActor static func logGeometry(reason: String) {
        guard let controller, let view = controller.view, let window = view.window else { return }
        let state = controller.state
        var chain: [String] = []
        var node: UIView? = view
        while let current = node {
            let frame = current.convert(current.bounds, to: window)
            chain.append("\(type(of: current)) \(rect(frame)) safe=\(insets(current.safeAreaInsets))")
            node = current.superview
        }
        let host = controller.children.first?.view
        let line = [
            "reason=\(reason)",
            "seed=\(lastSeed ?? "none")",
            "simulatedInset=\(simulatedTopInset)",
            "stateHeight=\(state.height)",
            "phone=\(state.phone.systemRowBelow ? "faceID" : "homeButton")x\(state.phone.rowScale)",
            "face=\(state.face)",
            "panel=\(state.panel.map { "\($0)" } ?? "nil")",
            "view=\(rect(view.convert(view.bounds, to: window)))",
            "viewSafe=\(insets(view.safeAreaInsets))",
            "host=\(host.map { rect($0.convert($0.bounds, to: window)) } ?? "-")",
            "hostSafe=\(host.map { insets($0.safeAreaInsets) } ?? "-")",
            "window=\(rect(window.bounds)) windowSafe=\(insets(window.safeAreaInsets))",
            "chain=\(chain.joined(separator: " | "))",
        ].joined(separator: " ")
        log.notice("\(line, privacy: .public)")
    }

    private static func rect(_ r: CGRect) -> String {
        String(format: "{%.1f,%.1f,%.1f,%.1f}", r.minX, r.minY, r.width, r.height)
    }

    private static func insets(_ i: UIEdgeInsets) -> String {
        String(format: "{t%.1f,l%.1f,b%.1f,r%.1f}", i.top, i.left, i.bottom, i.right)
    }
}

extension KeyboardViewController {
    @objc dynamic func harness_viewDidAppear(_ animated: Bool) {
        harness_viewDidAppear(animated)
        KeyboardHarness.controller = self
        KeyboardHarness.lastSeed = nil
        additionalSafeAreaInsets.top = KeyboardHarness.simulatedTopInset
        KeyboardHarness.logGeometry(reason: "appear")
    }

    @objc dynamic func harness_viewDidLayoutSubviews() {
        harness_viewDidLayoutSubviews()
        guard KeyboardHarness.controller === self else { return }
        KeyboardHarness.logGeometry(reason: "layout")
    }
}

@_cdecl("yap_keyboard_harness_install")
func yapKeyboardHarnessInstall() {
    MainActor.assumeIsolated { KeyboardHarness.install() }
}

/// One fixed keyboard state for capture. `reset` clears everything a seed may set, so seeds
/// never leak into each other.
@MainActor
struct KeyboardSeed: Sendable {
    let name: String
    let apply: @MainActor @Sendable (KeyboardState) -> Void

    static let sentence = "I'll bring them. Running about ten minutes late, so start without me."

    @MainActor static func reset(_ state: KeyboardState) {
        state.phase = .idle
        state.panel = nil
        state.face = .typing
        state.layer = .letters
        // The hosts' text ends in "Sure, ", where Apple's keyboard shows lower case.
        state.shift = ShiftLatch(.off)
        state.warning = nil
        state.rescued = nil
        state.aiNotice = nil
        state.suggestions = .empty
        state.liveText = LiveText()
        state.source = .app
        state.dictatesHere = false
        state.availability = .cold
        state.press = KeyPress()
        state.clearLevels()
        for index in 0..<KeyboardState.levelHistory {
            let position = Double(index) / Double(KeyboardState.levelHistory - 1)
            state.appendLevel(0.2 + 0.55 * abs(sin(position * 9)) * (0.5 + 0.5 * sin(position * 2.3)))
        }
        state.recent = [
            RecentDictation(text: sentence, createdAt: Date().addingTimeInterval(-120)),
            RecentDictation(text: "Can we push the review to Thursday afternoon?", createdAt: Date().addingTimeInterval(-3_600)),
            RecentDictation(text: "Thanks, that works for me.", createdAt: Date().addingTimeInterval(-3 * 3_600)),
        ]
        state.slots = [
            SlotOption(id: "1", name: "Dictate", detail: "Standard · No AI", isUntouchedDefault: true),
            SlotOption(id: "2", name: "Clean & Focus", detail: "Standard · AI on this iPhone"),
            SlotOption(id: "3", name: "Engineer", detail: "Formal · AI with Gemini"),
        ]
        state.slotID = "1"
        state.playsHaptics = true
        state.sessionStart = .start
        state.sessionLength = .fifteenMinutes
        state.dictatesInKeyboardSetting = true
        state.emojiSearch = nil
        state.emojiTonePicker = nil
        state.emojiTones = EmojiSkinTones()
    }

    static let emojiRecents = ["😂", "❤️", "👍", "🙏", "😭", "🥹", "🍕", "🎉", "😊", "🔥", "✨", "👀", "😅", "🙌", "💯"]

    /// The panel as the emoji key opens it, with a fixed Frequently used.
    private static func emoji(_ state: KeyboardState, _ section: EmojiSection = .recents) {
        state.openEmoji()
        state.emojiRecents = emojiRecents
        state.emojiSection = section
    }

    /// Posted once `measureEmoji` has logged its last step, so the test waits on it, not a clock.
    static let emojiMeasured = "dev.yapstack.harness.emojiMemory.done"

    /// The footprint at each step a user could take: the catalog read, 50 typed words that each
    /// name an emoji, the panel drawn, a jump through every category, a scroll past every emoji,
    /// a search, and the panel closed with the catalog kept, as it is for the suggestion bar.
    private static func measureEmoji(_ state: KeyboardState) {
        func log(_ moment: String) {
            KeyboardHarness.log.notice("footprint emoji \(moment, privacy: .public): \(MemoryFootprint.current() ?? -1, format: .fixed(precision: 2), privacy: .public) MB")
        }
        func pause(_ seconds: Double) async { try? await Task.sleep(for: .seconds(seconds)) }
        Task { @MainActor in
            log(state.emojiCatalog == nil ? "before catalog" : "catalog already loaded")
            state.onOpenEmoji()
            guard let catalog = state.emojiCatalog else { return log("no catalog") }
            log("catalog read (\(catalog.emoji.count) emoji)")
            let words = catalog.emoji.lazy.map { $0.name.lowercased() }.filter { catalog.suggestion(for: $0) != nil }.prefix(50)
            for word in words {
                let emoji = catalog.suggestion(for: word)
                state.suggestions = SuggestionSlots.arrange(typed: word, corrections: [], completions: [])
                    .offering(emoji: emoji, as: emoji.map(state.glyph(for:)))
                await pause(0.15)
            }
            state.suggestions = .empty
            await pause(1)
            log("typed \(words.count) words that name an emoji")
            emoji(state, .category(.smileysAndPeople))
            await pause(1.5)
            log("panel drawn")
            for category in EmojiCategory.allCases {
                state.emojiSection = .category(category)
                await pause(0.5)
            }
            await pause(1)
            log("every category, ending on flags")
            EmojiRendering.scrollThroughEveryEmoji()
            for _ in 0..<120 where !EmojiRendering.scrolledThrough { await pause(0.5) }
            await pause(1)
            log("scrolled past every emoji")
            state.emojiSearch = "heart"
            await pause(1.5)
            log("searching heart (\(catalog.search("heart").count) results)")
            state.panel = nil
            await pause(1.5)
            log("panel closed, catalog kept; renderer holds \(EmojiRendering.summary)")
            // Freed memory the allocator hasn't handed back still counts; this hands it back, so what
            // remains is memory something still holds.
            malloc_zone_pressure_relief(nil, 0)
            await pause(0.5)
            log("after the allocator returns freed pages")
            notify_post(emojiMeasured)
        }
    }

    private static func listening(_ state: KeyboardState) {
        state.availability = .ready(until: nil)
        state.phase = .listening(startedAt: Date().addingTimeInterval(-7))
    }

    private static func listeningHere(_ state: KeyboardState) {
        state.dictatesHere = true
        state.source = .keyboard
        state.liveText = LiveText(settled: "Can you bring the printouts", volatile: " from yesterday's review")
        state.phase = .listening(startedAt: Date().addingTimeInterval(-7))
    }

    private static func aiFailed(_ state: KeyboardState) {
        state.slotID = "3"
        state.phase = .inserted(text: sentence)
        state.aiNotice = AINotice(headline: "AI failed", detail: "Gemini: The API key was rejected. The text went in without the rewrite.")
    }

    private static let failures: [(String, KeyboardFailure)] = [
        ("appNotRunning", .appNotRunning),
        ("captureInProgress", .dictation(.captureInProgress)),
        ("microphoneUnavailable", .dictation(.microphoneUnavailable)),
        ("noSpeech", .dictation(.transcription(.noSpeech, audio: .nothingToSave))),
        ("recognitionFailed", .dictation(.transcription(.recognitionFailed, audio: .saved))),
        ("speechModelMissing", .dictation(.transcription(.speechModelMissing, audio: .saved))),
        ("appClosed", .dictation(.transcription(.appClosed, audio: .saved))),
        ("kbMicrophone", .inKeyboard(.microphone, audioSaved: false)),
        ("kbRecognition", .inKeyboard(.recognition, audioSaved: true)),
        ("kbStoppedEarly", .inKeyboard(.stoppedEarly, audioSaved: true)),
        ("needsMicrophone", .cannotDictateHere(.microphoneNotGranted)),
        ("lowMemory", .cannotDictateHere(.lowMemory)),
        ("speechNotInstalled", .cannotDictateHere(.speechAssetNotInstalled)),
        ("speechUnavailable", .cannotDictateHere(.recognizerUnavailable)),
        ("failedTwice", .cannotDictateHere(.heldOffAfterFailures)),
        ("resultNotReceived", .resultNotReceived(audioSaved: true)),
    ]

    private static func compact(_ name: String, _ body: @escaping @MainActor @Sendable (KeyboardState) -> Void) -> KeyboardSeed {
        KeyboardSeed(name: name) { state in
            state.face = .compact
            body(state)
        }
    }

    static let all: [KeyboardSeed] = {
        var seeds: [KeyboardSeed] = [
            KeyboardSeed(name: "idle") { _ in },
            KeyboardSeed(name: "idleNoSlot") { $0.slots = []; $0.slotID = nil },
            KeyboardSeed(name: "ready") { $0.availability = .ready(until: Date().addingTimeInterval(9 * 60 - 5)) },
            KeyboardSeed(name: "typing") {
                $0.suggestions = SuggestionSlots.arrange(typed: "meet", corrections: [], completions: ["meeting", "meetings"])
            },
            KeyboardSeed(name: "autocorrect") {
                $0.suggestions = SuggestionSlots.arrange(typed: "printuots", corrections: ["printouts", "printout"], completions: [], autocorrection: "printouts")
            },
            KeyboardSeed(name: "numbers") { $0.layer = .numbers },
            KeyboardSeed(name: "symbols") { $0.layer = .symbols },
            KeyboardSeed(name: "opening") { $0.phase = .opening },
            KeyboardSeed(name: "starting") { $0.dictatesHere = true; $0.source = .keyboard; $0.phase = .starting },
            KeyboardSeed(name: "recording") { listening($0) },
            KeyboardSeed(name: "recordingHere") { listeningHere($0) },
            KeyboardSeed(name: "paused") { $0.availability = .ready(until: nil); $0.phase = .paused(elapsed: 7) },
            KeyboardSeed(name: "transcribing") { $0.phase = .finishing(elapsed: 9) },
            KeyboardSeed(name: "rewriting") { $0.slotID = "3"; $0.phase = .rewriting(provider: "Gemini") },
            KeyboardSeed(name: "inserted") { $0.phase = .inserted(text: sentence) },
            KeyboardSeed(name: "undone") { $0.phase = .undone(text: sentence) },
            KeyboardSeed(name: "kept") { $0.phase = .kept },
            KeyboardSeed(name: "aiFailed") { aiFailed($0) },
            KeyboardSeed(name: "fullAccess") { $0.warning = .fullAccess; $0.slots = []; $0.slotID = nil },
            KeyboardSeed(name: "rescued") { $0.rescued = RescuedDictation(text: "Pick up milk and the printouts on the way in.") },
            KeyboardSeed(name: "recents") { $0.panel = .recents(fromMenu: false) },
            KeyboardSeed(name: "menu") { $0.panel = .menu },
            KeyboardSeed(name: "menuNoFullAccess") {
                $0.warning = .fullAccess
                $0.slots = []
                $0.slotID = nil
                $0.recent = []
                $0.sessionStart = .allowFullAccess
                $0.sessionLength = nil
                $0.dictatesInKeyboardSetting = nil
                $0.panel = .menu
            },
            KeyboardSeed(name: "menuMicDenied") {
                $0.sessionStart = .allowMicrophone
                $0.panel = .menu
            },
            KeyboardSeed(name: "menuReady") {
                $0.availability = .ready(until: Date().addingTimeInterval(12 * 60 - 5))
                $0.slotID = "2"
                $0.panel = .menu
            },
            KeyboardSeed(name: "slots") { $0.panel = .slots },
            KeyboardSeed(name: "predictions") { $0.suggestions = .predicted(["you", "if", "the"]) },
            KeyboardSeed(name: "memory") { _ in
                for (moment, megabytes) in TypingSuggestions.measureMemory(footprint: MemoryFootprint.current) {
                    KeyboardHarness.log.notice("footprint \(moment, privacy: .public): \(megabytes ?? -1, format: .fixed(precision: 2), privacy: .public) MB")
                }
            },
            KeyboardSeed(name: "slotsAIFailed") { aiFailed($0); $0.panel = .slots },
            KeyboardSeed(name: "emoji") { emoji($0) },
            KeyboardSeed(name: "emojiTones") {
                emoji($0)
                $0.emojiTonePicker = EmojiTonePicker(section: .recents, glyph: "👍")
            },
            KeyboardSeed(name: "emojiSearch") { emoji($0); $0.emojiSearch = "heart" },
            KeyboardSeed(name: "emojiSuggestion") {
                $0.onOpenEmoji()
                let pizza = $0.emojiCatalog?.suggestion(for: "pizza")
                $0.suggestions = SuggestionSlots.arrange(typed: "pizza", corrections: [], completions: ["pizzas", "pizzeria"])
                    .offering(emoji: pizza)
            },
            KeyboardSeed(name: "emojiMemory") { measureEmoji($0) },
        ]
        seeds += zip(KeyboardSeedNames.emojiCategories, EmojiCategory.allCases).map { name, category in
            KeyboardSeed(name: "emoji-\(name)") { emoji($0, .category(category)) }
        }
        seeds += failures.map { name, failure in KeyboardSeed(name: "error-\(name)") { $0.phase = .failed(failure) } }
        seeds += [
            compact("compact") { _ in },
            compact("compactReady") { $0.availability = .ready(until: Date().addingTimeInterval(9 * 60 - 5)) },
            compact("compactRecording") { listening($0) },
            compact("compactRecordingHere") { listeningHere($0) },
            compact("compactTranscribing") { $0.phase = .finishing(elapsed: 9) },
            compact("compactRewriting") { $0.slotID = "3"; $0.phase = .rewriting(provider: "Gemini") },
            compact("compactInserted") { $0.phase = .inserted(text: sentence) },
            compact("compactAIFailed") { aiFailed($0) },
            compact("compactError") { $0.phase = .failed(.dictation(.transcription(.noSpeech, audio: .nothingToSave))) },
            compact("compactErrorHere") { $0.phase = .failed(.inKeyboard(.recognition, audioSaved: true)) },
            compact("compactFullAccess") { $0.warning = .fullAccess; $0.slots = []; $0.slotID = nil },
            compact("compactRecents") { $0.panel = .recents(fromMenu: false) },
            compact("compactSlots") { $0.panel = .slots },
        ]
        seeds += [
            KeyboardSeed(name: "switchToCompact") { $0.show(.compact) },
            KeyboardSeed(name: "switchToTyping") { $0.face = .compact; $0.show(.typing) },
        ]
        assert(seeds.map(\.name).sorted() == KeyboardSeedNames.all.sorted(), "KeyboardSeedNames and the seed table disagree")
        return seeds
    }()
}
#endif
