import SwiftUI
import UIKit
import YapCore
import YapLibrary

/// One line of the Dictations list: what went in, then the slot and the time.
struct DictationRow: View {
    let dictation: DictationEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(dictation.outputText)
                .font(.body)
                .foregroundStyle(.ink)
                .lineLimit(2)
            Text("\(dictation.slotName) · \(Date(timeIntervalSince1970: TimeInterval(dictation.createdAt)), format: .dateTime.hour().minute())")
                .font(.subheadline)
                .foregroundStyle(.inkSecondary)
        }
        .accessibilityElement(children: .combine)
    }
}

/// A dictation: what was inserted, or the words as heard, with Copy and Re-insert. Re-insert
/// puts it first in the keyboard's Recents, where one tap inserts it in any app.
struct DictationDetailView: View {
    @Environment(CaptureModel.self) private var model
    let id: DictationEntry.ID
    @State private var showsHeard = false
    @State private var confirmation: String?

    enum Version: Hashable { case output, heard }

    var body: some View {
        if let dictation = model.dictations.first(where: { $0.id == id }) {
            content(dictation)
        } else {
            ContentUnavailableView("Dictation deleted", systemImage: "text.bubble")
        }
    }

    private func content(_ dictation: DictationEntry) -> some View {
        let text = showsHeard ? dictation.inputText : dictation.outputText
        return List {
            Section {
                Picker("Version", selection: $showsHeard) {
                    Text("Inserted").tag(false)
                    Text("As heard").tag(true)
                }
                .pickerStyle(.segmented)
                .listRowInsets(EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16))
                Text(text)
                    .font(.body)
                    .foregroundStyle(.ink)
                    .textSelection(.enabled)
            } footer: {
                Text(footer(dictation))
            }

            Section {
                Button("Copy", systemImage: "doc.on.doc") {
                    UIPasteboard.general.string = text
                    confirmation = "Copied"
                }
                Button("Re-insert from the keyboard", systemImage: "keyboard") {
                    model.offerToKeyboard(text)
                    confirmation = "First in the keyboard's Recents"
                }
            } footer: {
                if let confirmation { Text(confirmation) }
            }
        }
        .navigationTitle(dictation.slotName)
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: showsHeard) { confirmation = nil }
    }

    private func footer(_ dictation: DictationEntry) -> String {
        let when = Date(timeIntervalSince1970: TimeInterval(dictation.createdAt)).formatted(date: .abbreviated, time: .shortened)
        if showsHeard { return "\(when). The words before style and AI." }
        return dictation.aiEnabled ? "\(when). Styled, then rewritten by the slot's AI." : "\(when). Styled by the slot."
    }
}
