import CoreTransferable
import YapLibrary

/// A saved session's transcript for the share sheet, read from the library only when shared.
struct TranscriptExport: Transferable {
    let sessionID: String
    let library: LibraryStore

    static var transferRepresentation: some TransferRepresentation {
        ProxyRepresentation { (export: TranscriptExport) in
            try export.library.transcriptText(of: export.sessionID)
        }
    }
}
