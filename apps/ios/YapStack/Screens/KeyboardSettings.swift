import SwiftUI
import YapCore

/// Settings › Keyboard. Each keyboard setting is its own section with a one-line footer.
struct KeyboardSettings: View {
    @AppStorage(KeyboardPreference.sessionLength, store: KeyboardPreference.shared) private var sessionLength = DictationSessionLength.default
    @AppStorage(KeyboardPreference.dictatesInKeyboard, store: KeyboardPreference.shared)
    private var dictatesInKeyboard = KeyboardPreference.dictatesInKeyboardDefault
    @AppStorage(KeyboardPreference.forgetLearnedWords, store: KeyboardPreference.shared)
    private var forgetLearnedWords = false
    @State private var confirmsReset = false

    var body: some View {
        List {
            Section {
                NavigationLink("Try the keyboard") { KeyboardTryout() }
            } footer: {
                Text("Try search, web address, email and other fields.")
            }

            Section {
                Picker("Stay ready for", selection: $sessionLength) {
                    ForEach(DictationSessionLength.allCases, id: \.self) { length in
                        Text(length.title).tag(length)
                    }
                }
            } footer: {
                Text(sessionLengthFooter)
            }

            Section {
                Toggle("Dictate in the keyboard", isOn: $dictatesInKeyboard)
            } footer: {
                Text("When keyboard dictation isn't ready, the keyboard uses Apple speech recognition instead of opening YapStack. If it can't finish, the recording goes to your library.")
            }

            Section {
                Button("Reset keyboard dictionary", role: .destructive) { confirmsReset = true }
                    .disabled(forgetLearnedWords)
                    .confirmationDialog("Forget the words the keyboard learned?", isPresented: $confirmsReset, titleVisibility: .visible) {
                        Button("Reset dictionary", role: .destructive) { forgetLearnedWords = true }
                    }
            } footer: {
                Text(forgetLearnedWords
                    ? "The keyboard forgets them the next time it opens."
                    : "Words you kept by tapping them in quotes are never corrected. Resetting lets autocorrect fix them again.")
            }
        }
    }

    private var sessionLengthFooter: String {
        let base = "How long the keyboard dictates without opening YapStack. Nothing is recorded until you tap the mic."
        return sessionLength == .untilEnded
            ? base + " iOS ends it after 8 hours."
            : base + " Each dictation restarts the timer."
    }
}
