import SwiftUI
import UIKit

/// A plain app with one focused field, so UI capture can show any keyboard in a known host.
/// Launch with `-host message|notes|search|websearch|searchfield|url|email|numberpad|decimalpad|asciinumberpad|returnkey`;
/// `returnkey` takes `-returnKeyType <UIReturnKeyType raw value>`.
@main
struct CaptureHostApp: App {
    var body: some Scene {
        WindowGroup {
            HostScreen(kind: HostKind(rawValue: UserDefaults.standard.string(forKey: "host") ?? "") ?? .message)
                .ignoresSafeArea(.keyboard)
        }
    }
}

enum HostKind: String {
    /// A chat-style text view at the bottom of the screen.
    case message
    /// A full-screen text view with a formatting toolbar above the keyboard, as Notes has.
    case notes
    case search
    /// A text field that takes a web address or a search, as a browser's address bar does.
    case websearch
    /// An empty web search field asking for Search, which greys its return key until it has text.
    case searchfield
    case url
    case email
    /// Empty digit fields: `.numberPad`, `.decimalPad` and `.asciiCapableNumberPad`.
    case numberpad
    case decimalpad
    case asciinumberpad
    /// A plain text field with the return key type from `-returnKeyType`, already holding text so
    /// a key that waits for text is enabled.
    case returnkey
}

private struct HostScreen: UIViewControllerRepresentable {
    let kind: HostKind

    func makeUIViewController(context: Context) -> HostViewController { HostViewController(kind: kind) }
    func updateUIViewController(_ controller: HostViewController, context: Context) {}
}

final class HostViewController: UIViewController {
    let kind: HostKind
    private var field: UIResponder?

    init(kind: HostKind) {
        self.kind = kind
        super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let title = UILabel()
        title.text = "Host: \(kind.rawValue)"
        title.font = .preferredFont(forTextStyle: .footnote)
        title.textColor = .secondaryLabel
        title.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(title)
        NSLayoutConstraint.activate([
            title.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 4),
            title.centerXAnchor.constraint(equalTo: view.centerXAnchor),
        ])

        let control: UIView
        switch kind {
        case .message, .notes:
            let text = UITextView()
            text.font = .preferredFont(forTextStyle: .body)
            text.text = kind == .notes ? "Groceries\nMilk, bread, " : "Sure, "
            text.accessibilityIdentifier = "hostField"
            if kind == .message {
                text.layer.cornerRadius = 18
                text.layer.borderWidth = 1
                text.layer.borderColor = UIColor.separator.cgColor
                text.textContainerInset = UIEdgeInsets(top: 8, left: 10, bottom: 8, right: 10)
            } else {
                text.inputAccessoryView = Self.formattingBar()
            }
            control = text
            field = text
        case .search:
            let bar = UISearchBar()
            bar.placeholder = "Search"
            bar.searchTextField.accessibilityIdentifier = "hostField"
            control = bar
            field = bar.searchTextField
        case .returnkey:
            let text = UITextField()
            text.borderStyle = .roundedRect
            text.returnKeyType = UIReturnKeyType(rawValue: UserDefaults.standard.integer(forKey: "returnKeyType")) ?? .default
            text.text = "Sure"
            text.accessibilityIdentifier = "hostField"
            control = text
            field = text
        case .searchfield, .numberpad, .decimalpad, .asciinumberpad:
            let text = UITextField()
            text.borderStyle = .roundedRect
            text.keyboardType = switch kind {
            case .numberpad: .numberPad
            case .decimalpad: .decimalPad
            case .asciinumberpad: .asciiCapableNumberPad
            default: .webSearch
            }
            if kind == .searchfield {
                text.returnKeyType = .search
                text.enablesReturnKeyAutomatically = true
                text.autocapitalizationType = .none
            }
            text.placeholder = kind == .searchfield ? "Search" : "0"
            text.accessibilityIdentifier = "hostField"
            control = text
            field = text
        case .websearch, .url, .email:
            let text = UITextField()
            text.borderStyle = .roundedRect
            text.keyboardType = switch kind {
            case .websearch: .webSearch
            case .url: .URL
            default: .emailAddress
            }
            text.textContentType = kind == .email ? .emailAddress : .URL
            text.autocapitalizationType = .none
            text.autocorrectionType = .no
            text.returnKeyType = kind == .email ? .next : .go
            text.placeholder = kind == .email ? "name@example.com" : "Search or enter website"
            text.accessibilityIdentifier = "hostField"
            control = text
            field = text
        }
        control.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(control)
        let guide = view.keyboardLayoutGuide
        var constraints = [
            control.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 12),
            control.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -12),
        ]
        switch kind {
        case .message:
            constraints += [control.bottomAnchor.constraint(equalTo: guide.topAnchor, constant: -8), control.heightAnchor.constraint(equalToConstant: 40)]
        case .notes:
            constraints += [control.topAnchor.constraint(equalTo: title.bottomAnchor, constant: 8), control.bottomAnchor.constraint(equalTo: guide.topAnchor)]
        case .search, .websearch, .searchfield, .url, .email, .numberpad, .decimalpad, .asciinumberpad, .returnkey:
            constraints += [control.topAnchor.constraint(equalTo: title.bottomAnchor, constant: 12)]
        }
        NSLayoutConstraint.activate(constraints)
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        field?.becomeFirstResponder()
    }

    private static func formattingBar() -> UIToolbar {
        let bar = UIToolbar(frame: CGRect(x: 0, y: 0, width: 320, height: 44))
        let symbols = ["textformat", "checklist", "tablecells", "paperclip", "pencil.tip.crop.circle"]
        var items: [UIBarButtonItem] = []
        for symbol in symbols {
            if !items.isEmpty { items.append(.flexibleSpace()) }
            items.append(UIBarButtonItem(image: UIImage(systemName: symbol), style: .plain, target: nil, action: nil))
        }
        bar.items = items
        bar.sizeToFit()
        return bar
    }
}
