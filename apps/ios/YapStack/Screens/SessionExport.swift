import CoreTransferable
import SwiftUI
import UniformTypeIdentifiers
import YapLibrary

extension UTType {
    /// Markdown, declared by the system; plain text where it isn't.
    static let markdownText = UTType("net.daringfireball.markdown") ?? .plainText
}

/// A saved session for the share sheet, as one Markdown document (title, notes, transcript),
/// read from the library only when shared.
struct SessionMarkdown: Transferable {
    let sessionID: String
    let title: String
    let library: LibraryStore

    static var transferRepresentation: some TransferRepresentation {
        ProxyRepresentation { (export: SessionMarkdown) in
            try export.library.exportMarkdown(of: export.sessionID, title: export.title)
        }
    }
}

/// The same document as a `.md` file, for Export to Files.
struct MarkdownFile: FileDocument {
    static let readableContentTypes: [UTType] = [.markdownText, .plainText]
    var text: String

    init(text: String) {
        self.text = text
    }

    init(configuration: ReadConfiguration) throws {
        text = configuration.file.regularFileContents.map { String(decoding: $0, as: UTF8.self) } ?? ""
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: Data(text.utf8))
    }
}
