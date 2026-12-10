import SwiftUI
import YapCore

/// Settings › Keyboard. Each keyboard setting is its own section with a one-line footer.
struct KeyboardSettings: View {
    @AppStorage(DictationSessionLength.storageKey) private var sessionLength = DictationSessionLength.default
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
                Text("Steps one field through the kinds apps ask for, such as search, web address and email.")
            }

            Section {
                Picker("Keep microphone ready", selection: $sessionLength) {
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
                Text("When the microphone isn't ready, the keyboard records and transcribes by itself with Apple's speech recognition, on this iPhone, instead of opening YapStack. If it can't finish, the recording appears in your library.")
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
        let base = "How long the keyboard can dictate without opening YapStack. A Live Activity shows while the microphone is ready, and nothing is kept until you tap the mic."
        return sessionLength == .untilEnded
            ? base + " iOS ends it after 8 hours."
            : base + " Each dictation starts the time again."
    }
}
