import SwiftUI
import YapSpeech

/// Asks before the one network use speech recognition needs, with its size and host.
struct SpeechDownloadCard: View {
    @Environment(CaptureModel.self) private var model

    private var manifest: ModelManifest { model.speechInstaller.manifest }
    private var size: String { manifest.totalBytes.formatted(.byteCount(style: .file)) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Download speech recognition")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.ink)
            switch model.speechModel {
            case .notDownloaded, .ready:
                Text("Transcripts are written on this iPhone. That needs a one-time \(size) download from \(manifest.host). Your recordings stay on this iPhone.")
                    .font(.footnote)
                    .foregroundStyle(.ink)
                downloadButton("Download \(size)")
            case .downloading(let fraction):
                ProgressView(value: fraction)
                    .tint(.ink)
                Text("\(fraction.formatted(.percent.precision(.fractionLength(0)))) of \(size) from \(manifest.host)")
                    .font(.footnote.monospacedDigit())
                    .foregroundStyle(.inkMuted)
            case .downloadFailed(let failure):
                Text(failure.message(host: manifest.host, size: size))
                    .font(.footnote)
                    .foregroundStyle(.failure)
                downloadButton("Try again")
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.surface, in: .rect(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.hairline))
        .animation(.stateChange, value: model.speechModel)
    }

    private func downloadButton(_ title: String) -> some View {
        Button(title) {
            Task { await model.downloadSpeechModel() }
        }
        .font(.subheadline.weight(.semibold))
        .buttonStyle(.borderless)
        .foregroundStyle(.ink)
    }
}

private extension ModelInstallFailure {
    func message(host: String, size: String) -> String {
        switch self {
        case .unreachable: "Couldn't reach \(host). Check your connection, then try again."
        case .notEnoughSpace: "Not enough free space. Speech recognition needs \(size)."
        case .damaged: "The download was damaged. Try again."
        case .couldNotSave: "Couldn't save the download on this iPhone. Try again."
        }
    }
}
