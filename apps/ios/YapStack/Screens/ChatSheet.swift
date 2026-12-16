import SwiftUI
import YapCore
import YapLibrary

/// AI chat over one session, as the desktop's chat bar: it reads the session's transcript and
/// notes, answers on the chat's model (the default model unless the pill picks another), and keeps
/// the conversation in the library, where the desktop finds it after sync. No tools yet.
struct ChatSheet: View {
    @Environment(AISettings.self) private var ai
    @Environment(\.dismiss) private var dismiss
    let item: LibraryEntry
    let library: LibraryStore
    @State private var chat: ChatConversation?

    var body: some View {
        NavigationStack {
            Group {
                if ai.config.providers.isEmpty {
                    NoProviderView()
                } else if let chat {
                    ChatThread(chat: chat, item: item)
                }
            }
            .background(.canvas)
            .navigationTitle("Chat")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Close", systemImage: "xmark") { dismiss() }
                }
                if let chat, !chat.exchanges.isEmpty, !ai.config.providers.isEmpty {
                    ToolbarItem(placement: .topBarTrailing) {
                        Menu {
                            Button("Clear", systemImage: "trash", role: .destructive) { chat.clear() }
                                .disabled(chat.isStreaming)
                        } label: {
                            Label("More", systemImage: "ellipsis")
                        }
                    }
                }
            }
        }
        .task {
            guard chat == nil else { return }
            let chat = ChatConversation(sessionID: item.id, storage: library, responder: responder) { [ai] in ai.config }
            chat.load()
            self.chat = chat
            #if DEBUG
            await ChatSeed.apply(to: chat, library: library) { !ai.config.providers.isEmpty }
            #endif
        }
        .onDisappear { chat?.stop() }
    }

    private var responder: ChatResponder {
        #if DEBUG
        if let stub = ChatSeed.responder(keys: ai.keys) { return stub }
        #endif
        return ChatResponder(keys: ai.keys)
    }
}

/// The desktop's empty state when no provider is connected, linking to Settings › AI.
private struct NoProviderView: View {
    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: "sparkles")
                .font(.system(size: 30, weight: .regular))
                .foregroundStyle(.inkSecondary)
                .accessibilityHidden(true)
            Text("Connect an AI provider to start chatting.")
                .font(.body)
                .foregroundStyle(.ink)
                .multilineTextAlignment(.center)
            NavigationLink {
                SettingsPageView(page: .ai)
            } label: {
                Text("Set up AI")
            }
            .buttonStyle(FillCapsuleStyle())
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct ChatThread: View {
    @Bindable var chat: ChatConversation
    let item: LibraryEntry
    @State private var draft = ""
    @FocusState private var composing: Bool

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if let problem = chat.storageProblem {
                        LocalityNote(text: problem, symbol: "exclamationmark.circle", isFailure: true)
                    }
                    if chat.exchanges.isEmpty {
                        EmptyChat(item: item, resolution: chat.resolution)
                    }
                    ForEach(chat.exchanges) { exchange in
                        ExchangeView(chat: chat, exchange: exchange)
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 16)
            }
            .scrollDismissesKeyboard(.interactively)
            .defaultScrollAnchor(chat.exchanges.isEmpty ? .top : .bottom)
            .onChange(of: chat.streaming?.text) { proxy.scrollTo("end", anchor: .bottom) }
            .onChange(of: chat.exchanges.count) { proxy.scrollTo("end", anchor: .bottom) }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) { composer }
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                ChatModelPill(chat: chat)
                Spacer(minLength: 0)
            }
            if let context = chat.lastContext, context.isCut {
                LocalityNote(text: cutNote(context), symbol: "info.circle")
            }
            HStack(alignment: .bottom, spacing: 8) {
                TextField("Ask about your notes...", text: $draft, axis: .vertical)
                    .lineLimit(1...5)
                    .focused($composing)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(.controlFill, in: .rect(cornerRadius: 20))
                    .accessibilityIdentifier("chatInput")
                if chat.isStreaming {
                    Button("Stop", systemImage: "stop.circle.fill") { chat.stop() }
                        .labelStyle(.iconOnly)
                        .font(.system(size: 32))
                        .foregroundStyle(.ink)
                } else {
                    Button("Send", systemImage: "arrow.up.circle.fill") {
                        if chat.send(draft) { draft = "" }
                    }
                    .labelStyle(.iconOnly)
                    .font(.system(size: 32))
                    .foregroundStyle(canSend ? AnyShapeStyle(.ink) : AnyShapeStyle(.inkTertiary))
                    .disabled(!canSend)
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .padding(.bottom, 8)
        .background(.canvas)
        .overlay(alignment: .top) { Divider() }
    }

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func cutNote(_ context: ChatSessionContext) -> String {
        if context.transcriptCutAt != nil, context.transcript.isEmpty {
            return context.notesTruncated
                ? "This chat reads the start of the notes. The rest doesn't fit this model."
                : "This chat reads the notes only. The transcript doesn't fit this model."
        }
        if let cut = context.transcriptCutAt {
            return "This chat reads the transcript up to \(cut.clockText). The rest doesn't fit this model."
        }
        return "This chat reads the start of the notes. The rest doesn't fit this model."
    }
}

private struct EmptyChat: View {
    let item: LibraryEntry
    let resolution: ModelResolution

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(item.isTypedNote ? "Ask about this note" : "Ask about this recording")
                .font(.title3.weight(.semibold))
                .foregroundStyle(.ink)
            Text(item.isTypedNote
                ? "Answers come from the note."
                : "Answers come from the transcript and the notes, and can point to the moment they come from.")
                .font(.subheadline)
                .foregroundStyle(.inkSecondary)
            switch resolution {
            case let .ready(_, provider, _):
                LocalityNote(text: provider.locality, symbol: provider.kind.isOnDevice ? "iphone" : "arrow.up.right")
            case let .unavailable(unavailable):
                LocalityNote(text: unavailable.message, symbol: "exclamationmark.circle")
            case .off:
                EmptyView()
            }
        }
        .padding(.top, 24)
    }
}

private struct ExchangeView: View {
    let chat: ChatConversation
    let exchange: ChatExchange

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let question = exchange.question {
                UserBubble(text: question)
            }
            if let answer = exchange.answer {
                AnswerBubble(text: answer, citations: citations, streaming: false)
            } else if let streaming = chat.streaming, streaming.sendID == exchange.id {
                AnswerBubble(text: streaming.text, citations: citations, streaming: true)
            } else if let failure = chat.failure, failure.sendID == exchange.id {
                retry(LocalityNote(text: failure.message, symbol: "exclamationmark.circle", isFailure: true))
            } else {
                retry(LocalityNote(text: "No answer was saved for this question.", symbol: "clock.arrow.circlepath"))
            }
        }
    }

    private var citations: [String: Double] { chat.lastContext?.citations ?? [:] }

    private func retry(_ note: LocalityNote) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            note
            Button("Retry") { chat.retry(exchange.id) }
                .buttonStyle(FillCapsuleStyle())
                .disabled(chat.isStreaming)
        }
    }
}

private struct UserBubble: View {
    let text: String

    var body: some View {
        HStack {
            Spacer(minLength: 48)
            Text(text)
                .font(.body)
                .foregroundStyle(.onChatBubble)
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(.chatBubble, in: UnevenRoundedRectangle(
                    topLeadingRadius: 18, bottomLeadingRadius: 18, bottomTrailingRadius: 6, topTrailingRadius: 18
                ))
                .textSelection(.enabled)
        }
    }
}

private struct AnswerBubble: View {
    let text: String
    let citations: [String: Double]
    let streaming: Bool
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            (Text(rendered) + Text(streaming ? " ▍" : "").foregroundStyle(.inkTertiary))
                .font(.body)
                .foregroundStyle(.ink)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(.controlFill, in: UnevenRoundedRectangle(
                    topLeadingRadius: 18, bottomLeadingRadius: 6, bottomTrailingRadius: 18, topTrailingRadius: 18
                ))
                .textSelection(.enabled)
                .padding(.trailing, 24)
                .accessibilityIdentifier(streaming ? "chatStreaming" : "chatAnswer")
            if !streaming {
                Button(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc") {
                    UIPasteboard.general.string = text
                    copied = true
                }
                .labelStyle(.iconOnly)
                .font(.footnote)
                .foregroundStyle(.inkSecondary)
                .frame(minWidth: 32, minHeight: 32)
            }
        }
    }

    private var rendered: AttributedString {
        let display = ChatCitations.display(text, citations: citations, streaming: streaming)
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: display, options: options)) ?? AttributedString(display)
    }
}

/// The desktop's chat model pill: this chat's own model, or "Use default". It opens the same
/// picker as Settings.
private struct ChatModelPill: View {
    @Environment(AISettings.self) private var ai
    let chat: ChatConversation

    var body: some View {
        NavigationLink {
            ModelPickerList(
                title: "Model for this chat",
                modes: .inherit,
                choice: Binding(
                    get: { chat.override.map(SlotModelChoice.model) ?? .inherit },
                    set: { chat.setOverride($0.ref) }
                ),
                inheritTarget: ai.config.defaultModel
            )
        } label: {
            HStack(spacing: 5) {
                Image(systemName: symbol)
                    .imageScale(.small)
                Text(title)
                    .lineLimit(1)
                Image(systemName: "chevron.up.chevron.down")
                    .imageScale(.small)
            }
            .font(.footnote.weight(.medium))
            .foregroundStyle(isUnavailable ? AnyShapeStyle(.failure) : AnyShapeStyle(.inkSecondary))
            .padding(.horizontal, 10)
            .frame(minHeight: 30)
            .background(.controlFill, in: .capsule)
        }
        .disabled(chat.isStreaming)
        .accessibilityLabel("Model for this chat: \(title)")
    }

    private var isUnavailable: Bool {
        if case .unavailable = chat.resolution { true } else { false }
    }

    private var title: String {
        let ref = chat.override ?? ai.config.defaultModel
        guard let ref else { return "Choose a model" }
        return isUnavailable ? "\(displayName(ref.model)) · Unavailable" : displayName(ref.model)
    }

    private var symbol: String {
        if case let .ready(_, provider, _) = chat.resolution {
            return provider.kind.isOnDevice ? "iphone" : "arrow.up.right"
        }
        return "exclamationmark.circle"
    }
}
