#if DEBUG
import SwiftUI
import YapCore
import YapKeyboardUI

/// Renders the keyboard in a fixed state for design review screenshots: launch with
/// `-galleryPhase idle|idleHere|ready|readyOpenEnded|typing|keyPop|accents|numbers|symbols|shifted|recent|menu|opening|starting|listening|listeningHere|paused|finishing|finishingHere|inserted|undone|kept|rescued|error|errorHere|fullAccess|compact|compactListening|homeButton|slot|slots|rewriting|aiFailed|aiFailedSlots|compactSlot|held`.
struct KeyboardGallery: View {
    let state: KeyboardState
    let phaseName: String

    init(phaseName: String) {
        self.phaseName = phaseName
        let state = KeyboardState()
        let now = Date()
        state.showsGlobeKey = phaseName == "homeButton"
        state.recent = [
            RecentDictation(text: "I'll bring them. Running about ten minutes late, so start without me.", createdAt: now.addingTimeInterval(-120)),
            RecentDictation(text: "Can we push the review to Thursday afternoon?", createdAt: now.addingTimeInterval(-3_600)),
            RecentDictation(text: "Thanks, that works for me.", createdAt: now.addingTimeInterval(-3 * 3_600)),
        ]
        state.phase = switch phaseName {
        case "opening": .opening
        case "starting": .starting
        case "listening", "listeningHere", "compactListening": .listening(startedAt: now.addingTimeInterval(-7))
        case "paused": .paused(elapsed: 7)
        case "finishing", "finishingHere": .finishing(elapsed: 9)
        case "rewriting": .rewriting(provider: "Gemini")
        case "aiFailed", "aiFailedSlots": .inserted(text: "I'll bring them. Running about ten minutes late, so start without me.")
        case "inserted": .inserted(text: "I'll bring them. Running about ten minutes late, so start without me.")
        case "undone": .undone(text: "I'll bring them.")
        case "kept": .kept
        case "error": .failed(.appNotRunning)
        case "errorHere": .failed(.inKeyboard(.recognition))
        default: .idle
        }
        state.availability = switch phaseName {
        case "ready": .ready(until: now.addingTimeInterval(9 * 60 - 5))
        case "readyOpenEnded", "listening", "compactListening", "paused", "finishing", "inserted", "undone", "kept": .ready(until: nil)
        default: .cold
        }
        state.face = phaseName.hasPrefix("compact") ? .compact : .typing
        state.panel = switch phaseName {
        case "recent": .recents
        case "menu": .menu
        case "slots", "aiFailedSlots": .slots
        default: nil
        }
        state.layer = switch phaseName {
        case "numbers": .numbers
        case "symbols": .symbols
        default: .letters
        }
        state.shift = ShiftLatch(phaseName == "shifted" ? .locked : ["typing", "keyPop", "accents"].contains(phaseName) ? .off : .once)
        if phaseName == "fullAccess" { state.warning = .fullAccess }
        if ["slot", "slots", "rewriting", "aiFailed", "aiFailedSlots", "compactSlot"].contains(phaseName) {
            state.slots = [
                SlotOption(id: "1", name: "Dictate", detail: "Standard · No AI", isUntouchedDefault: true),
                SlotOption(id: "2", name: "Clean & Focus", detail: "Standard · AI on this iPhone"),
                SlotOption(id: "3", name: "Engineer", detail: "Formal · AI with Gemini"),
            ]
            state.slotID = "3"
        }
        if phaseName == "held" {
            state.rescued = RescuedDictation(
                text: "Add the idempotency guard to the export worker.",
                notice: AINotice(headline: "AI failed", detail: "Gemini: The request timed out.")
            )
        }
        if phaseName == "slots" { state.knowsMicHold = false }
        if phaseName.hasPrefix("aiFailed") {
            state.aiNotice = AINotice(
                headline: "AI failed",
                detail: "Gemini: The API key was rejected. The text went in without the rewrite."
            )
        }
        if phaseName == "rescued" {
            state.rescued = RescuedDictation(text: "Pick up milk and the printouts on the way in.")
        }
        if phaseName == "keyPop" { state.press.balloon = .character("g") }
        if phaseName == "accents" {
            state.press.alternates = KeyPress.Alternates(key: .character("e"), options: KeyAlternates.alternates(for: "e") ?? [], selected: 2)
        }
        if phaseName == "typing" {
            state.suggestions = SuggestionSlots.arrange(typed: "printuots", corrections: ["printouts", "printout"], completions: [], autocorrection: "printouts")
        }
        state.dictatesHere = ["idleHere", "starting", "listeningHere", "finishingHere", "errorHere"].contains(phaseName)
        if state.dictatesHere { state.source = .keyboard }
        switch phaseName {
        case "listeningHere": state.liveText = LiveText(settled: "Can you bring the printouts", volatile: " from yesterday's review")
        case "finishingHere": state.liveText = LiveText(settled: "Can you bring the printouts from yesterday's review?")
        default: break
        }
        for level in Self.sampleLevels { state.appendLevel(level) }
        self.state = state
    }

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                Spacer()
                Bubble(text: "Are you still good for the 9:30? I booked the small room.", incoming: true)
                Bubble(text: "Yes, see you there", incoming: false)
                Bubble(text: "Great. Can you bring the printouts from yesterday?", incoming: true)
                Text(phaseName == "typing" ? "Sure, I'll bring the printuots" : "Sure,")
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .overlay(Capsule().stroke(Color(uiColor: .separator)))
            }
            .padding()
            YapKeyboardView(state: state)
                .frame(height: state.height)
                .padding(.bottom, 34)
                .background(.bar)
        }
        .ignoresSafeArea(edges: .bottom)
    }

    private static let sampleLevels: [Double] = (0..<64).map { index in
        let position = Double(index) / 63
        return 0.2 + 0.55 * abs(sin(position * 9)) * (0.5 + 0.5 * sin(position * 2.3))
    }
}

/// A focused text field, so the simulator shows whichever keyboard is current: launch with
/// `-keyboardHost YES`, and `-keyboardHostDark YES` for a field that asks for a dark keyboard.
struct KeyboardHost: View {
    @State private var text = "Sure, "
    @FocusState private var isFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Spacer()
            Bubble(text: "Are you still good for the 9:30? I booked the small room.", incoming: true)
            Bubble(text: "Yes, see you there", incoming: false)
            Bubble(text: "Great. Can you bring the printouts from yesterday?", incoming: true)
            TextField("Message", text: $text)
                .focused($isFocused)
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .overlay(Capsule().stroke(Color(uiColor: .separator)))
                .onAppear { isFocused = true }
        }
        .padding()
        .background {
            KeyboardAppearanceSetter(isDark: UserDefaults.standard.bool(forKey: "keyboardHostDark"))
        }
    }
}

/// SwiftUI has no keyboard-appearance modifier, so this sets it on every text field in the window.
private struct KeyboardAppearanceSetter: UIViewRepresentable {
    let isDark: Bool

    func makeUIView(context: Context) -> UIView {
        UITextField.appearance().keyboardAppearance = isDark ? .dark : .default
        return UIView()
    }

    func updateUIView(_ view: UIView, context: Context) {}
}

private struct Bubble: View {
    let text: String
    let incoming: Bool

    var body: some View {
        Text(text)
            .padding(.horizontal, 13)
            .padding(.vertical, 8)
            .foregroundStyle(incoming ? Color.primary : Color(uiColor: .systemBackground))
            .background(incoming ? Color(uiColor: .systemGray5) : .primary, in: RoundedRectangle(cornerRadius: 18))
            .frame(maxWidth: .infinity, alignment: incoming ? .leading : .trailing)
    }
}
#endif
