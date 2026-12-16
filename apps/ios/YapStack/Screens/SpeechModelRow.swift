import SwiftUI
import YapSpeech

/// Asks before the one network use speech recognition needs, with its size and host.
/// A row with a real button, never a framed card.
struct SpeechModelRow: View {
    @Environment(CaptureModel.self) private var model

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "arrow.down.to.line")
                .font(.system(size: 17, weight: .medium))
                .foregroundStyle(.inkSecondary)
                .frame(width: 28)
            VStack(alignment: .leading, spacing: 4) {
                switch model.speechModel {
                case .notDownloaded, .ready:
                    Text("The speech model isn't downloaded yet. Recordings keep their audio until it is.")
                        .font(.subheadline)
                        .foregroundStyle(.ink)
                    Text("\(model.speechInstaller.manifest.sizeText) from \(model.speechInstaller.manifest.host)")
                        .font(.footnote)
                        .foregroundStyle(.inkSecondary)
                    downloadButton("Download · \(model.speechInstaller.manifest.sizeText)")
                case .downloading(let fraction):
                    Text("Downloading the speech model")
                        .font(.subheadline)
                        .foregroundStyle(.ink)
                    ProgressView(value: fraction)
                        .tint(.ink)
                        .padding(.vertical, 4)
                    Text(model.speechInstaller.manifest.progressText(fraction))
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(.inkSecondary)
                case .downloadFailed(let failure):
                    Text(failure.message(manifest: model.speechInstaller.manifest))
                        .font(.subheadline)
                        .foregroundStyle(.failure)
                    downloadButton("Try again")
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .animation(.state, value: model.speechModel)
    }

    private func downloadButton(_ title: String) -> some View {
        Button(title) {
            Task { await model.downloadSpeechModel() }
        }
        .buttonStyle(InkCapsuleStyle(height: 44))
        .padding(.top, 8)
    }
}

extension ModelManifest {
    var sizeText: String { totalBytes.formatted(.byteCount(style: .file)) }

    func progressText(_ fraction: Double) -> String {
        let done = Int64(Double(totalBytes) * fraction).formatted(.byteCount(style: .file))
        return "\(done) of \(sizeText) · from \(host)"
    }
}

extension ModelInstallFailure {
    func message(manifest: ModelManifest) -> String {
        switch self {
        case .unreachable: "Couldn't download the speech model. Check your connection, then try again."
        case .interrupted: "The download paused when YapStack left the screen or lost its connection. Try again to continue where it stopped."
        case .connectionLost: "The download stopped when YapStack left the screen or lost its connection. Try again."
        case .notEnoughSpace: "Not enough free space. The speech model needs \(manifest.sizeText)."
        case .damaged: "The download was damaged. Try again."
        case .couldNotSave: "Couldn't save the download on this iPhone. Try again."
        }
    }
}
