import UIKit

/// One set of text input traits an app can give a field, named as people know the field.
/// The keyboard reads these traits to choose its layout and return key. Settings › Keyboard ›
/// Try the keyboard steps through `all`, and UI capture shoots each one.
struct TextInputVariant {
    let title: String
    let sample: String
    var keyboardType: UIKeyboardType = .default
    var returnKeyType: UIReturnKeyType = .default
    var textContentType: UITextContentType?
    var autocapitalization: UITextAutocapitalizationType = .sentences
    var autocorrection: UITextAutocorrectionType = .default
    var isSecure = false

    /// Number, decimal and phone pads have no return key.
    var hasReturnKey: Bool { ![.numberPad, .decimalPad, .phonePad].contains(keyboardType) }

    /// iOS swaps in its own keyboard for secure and phone fields; other keyboards never see them.
    var usesSystemKeyboard: Bool { isSecure || keyboardType == .phonePad }

    /// "Web address · Go", or just the title for a pad without a return key.
    var label: String { hasReturnKey ? "\(title) · \(returnKeyType.title)" : title }

    @MainActor func apply(to field: UITextField) {
        field.keyboardType = keyboardType
        field.returnKeyType = returnKeyType
        field.textContentType = textContentType
        field.autocapitalizationType = autocapitalization
        field.autocorrectionType = autocorrection
        field.isSecureTextEntry = isSecure
    }

    private static let sentence = "Meet at the cafe on Main St at 6"

    static let all: [TextInputVariant] = [
        TextInputVariant(title: "Message", sample: sentence),
        TextInputVariant(title: "Search", sample: "cafes near me", keyboardType: .webSearch, returnKeyType: .search, autocapitalization: .none),
        TextInputVariant(title: "Web address", sample: "yapstack.dev", keyboardType: .URL, returnKeyType: .go, textContentType: .URL, autocapitalization: .none, autocorrection: .no),
        TextInputVariant(title: "Email", sample: "sam@example.com", keyboardType: .emailAddress, returnKeyType: .next, textContentType: .emailAddress, autocapitalization: .none, autocorrection: .no),
        TextInputVariant(title: "Number pad", sample: "42", keyboardType: .numberPad),
        TextInputVariant(title: "Decimal", sample: "3.50", keyboardType: .decimalPad),
        TextInputVariant(title: "Phone", sample: "555 0123", keyboardType: .phonePad, textContentType: .telephoneNumber),
        TextInputVariant(title: "Password", sample: "cafe-at-6", textContentType: .password, autocapitalization: .none, autocorrection: .no, isSecure: true),
        TextInputVariant(title: "Name", sample: "Sam Rivera", textContentType: .name, autocapitalization: .words),
        TextInputVariant(title: "Text", sample: sentence, returnKeyType: .go),
        TextInputVariant(title: "Text", sample: sentence, returnKeyType: .send),
        TextInputVariant(title: "Text", sample: sentence, returnKeyType: .done),
        TextInputVariant(title: "Text", sample: sentence, returnKeyType: .next),
        TextInputVariant(title: "Text", sample: sentence, returnKeyType: .join),
        TextInputVariant(title: "Text", sample: sentence, returnKeyType: .continue),
    ]
}

extension UIReturnKeyType {
    /// The key's name as people know it.
    var title: String {
        switch self {
        case .go: "Go"
        case .google, .yahoo, .search: "Search"
        case .join: "Join"
        case .next: "Next"
        case .route: "Route"
        case .send: "Send"
        case .done: "Done"
        case .emergencyCall: "Emergency Call"
        case .continue: "Continue"
        default: "Return"
        }
    }
}
