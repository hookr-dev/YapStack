import SwiftUI
import UIKit
import YapCore
import YapKeyboardUI

final class KeyboardViewController: UIInputViewController {
    private let state = KeyboardState()
    private var resultObserver: DarwinNotificationObserver?
    private let sharedDefaults = UserDefaults(suiteName: AppGroup.identifier)
    private static let pendingRequestKey = "pendingDictationRequestID"
    private var failedResult: DictationResult?
    private var lastInsertion: String?
    private var receiptDismissal: Task<Void, Never>?

    override func viewDidLoad() {
        super.viewDidLoad()
        wireActions()

        let host = UIHostingController(rootView: YapKeyboardView(state: state))
        host.view.backgroundColor = .clear
        host.view.translatesAutoresizingMaskIntoConstraints = false
        addChild(host)
        view.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            view.heightAnchor.constraint(equalToConstant: YapKeyboardView.height),
        ])
        host.didMove(toParent: self)

        resultObserver = DarwinNotificationObserver(name: DictationSignal.resultPosted) { [weak self] in
            Task { @MainActor in self?.collectResult() }
        }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        state.showsGlobeKey = needsInputModeSwitchKey
        if !hasFullAccess {
            state.phase = .needsFullAccess
        } else if state.phase == .needsFullAccess {
            state.phase = .idle
        }
        syncWithDocument()
        // The extension may have been suspended or relaunched while the user
        // was in the app, missing the Darwin notification.
        collectResult()
    }

    override func textDidChange(_ textInput: UITextInput?) {
        super.textDidChange(textInput)
        syncWithDocument()
    }

    private func syncWithDocument() {
        state.returnKeyTitle = Self.returnKeyTitle(for: textDocumentProxy.returnKeyType)
        guard state.shift != .locked else { return }
        state.shift = shouldAutoCapitalize ? .once : .off
    }

    private var shouldAutoCapitalize: Bool {
        switch textDocumentProxy.autocapitalizationType ?? .sentences {
        case .none: return false
        case .allCharacters, .words: return true
        default:
            let before = textDocumentProxy.documentContextBeforeInput ?? ""
            let trimmed = before.trimmingCharacters(in: .whitespaces)
            return trimmed.isEmpty || before.hasSuffix("\n")
                || (before.hasSuffix(" ") && [".", "!", "?"].contains(trimmed.last.map(String.init) ?? ""))
        }
    }

    private static func returnKeyTitle(for type: UIReturnKeyType?) -> String? {
        switch type {
        case .go: "go"
        case .google, .yahoo, .search: "search"
        case .join: "join"
        case .next: "next"
        case .route: "route"
        case .send: "send"
        case .done: "done"
        case .continue: "continue"
        default: nil
        }
    }

    private func wireActions() {
        state.onDictate = { [weak self] in self?.startDictation(DictationRequest(slotID: self?.state.selectedSlot.id)) }
        state.onRetry = { [weak self] in
            guard let self, let failed = failedResult else { return }
            startDictation(DictationRequest(id: failed.requestID, slotID: state.selectedSlot.id))
        }
        state.onStopAndInsert = { [weak self] in
            guard let self else { return }
            DarwinNotificationObserver.post(DictationSignal.stopRequested)
            state.phase = .finishing(slotName: state.selectedSlot.name)
        }
        state.onUndo = { [weak self] in
            guard let self, let insertion = lastInsertion else { return }
            deleteBackward(insertion)
            lastInsertion = nil
            state.phase = .idle
        }
        state.onInsertRaw = { [weak self] in
            guard let self, let failed = failedResult else { return }
            failedResult = nil
            insert(failed.rawText)
        }
        state.onText = { [weak self] text in self?.textDocumentProxy.insertText(text) }
        state.onDeleteBackward = { [weak self] in self?.textDocumentProxy.deleteBackward() }
        state.onNextKeyboard = { [weak self] in self?.advanceToNextInputMode() }
        state.onOpenApp = { [weak self] in
            guard let self, let url = URL(string: "\(DictationRequest.scheme)://") else { return }
            HostAppOpener.open(url, from: self)
        }
    }

    private func startDictation(_ request: DictationRequest) {
        sharedDefaults?.set(request.id.uuidString, forKey: Self.pendingRequestKey)
        failedResult = nil
        state.phase = .openingApp
        HostAppOpener.open(request.url, from: self)
    }

    private func collectResult() {
        guard
            let pendingID = sharedDefaults?.string(forKey: Self.pendingRequestKey).flatMap(UUID.init(uuidString:)),
            let mailbox = DictationMailbox(),
            let result = try? mailbox.take(requestID: pendingID)
        else { return }
        sharedDefaults?.removeObject(forKey: Self.pendingRequestKey)
        if let failure = result.cleanupFailure {
            failedResult = result
            state.phase = .failed(reason: failure)
        } else {
            insert(result.cleanedText ?? result.rawText)
        }
    }

    private func insert(_ text: String) {
        textDocumentProxy.insertText(text)
        lastInsertion = text
        state.phase = .inserted(wordCount: text.split(whereSeparator: \.isWhitespace).count)
        receiptDismissal?.cancel()
        receiptDismissal = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(5))
            guard !Task.isCancelled, let self, case .inserted = state.phase else { return }
            state.phase = .idle
        }
    }

    private func deleteBackward(_ text: String) {
        for _ in text { textDocumentProxy.deleteBackward() }
    }
}
