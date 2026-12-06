import AVFoundation
import Network
import SwiftUI
import YapSpeech

/// The first-run steps, in order. Each can be passed; nothing here blocks recording.
enum FirstRunStep: String {
    case microphone
    case microphoneOff
    case speechModel
    case firstRecording

    var number: Int {
        switch self {
        case .microphone, .microphoneOff: 1
        case .speechModel: 2
        case .firstRecording: 3
        }
    }
}

/// Microphone, then the speech model's size, source and network, then a first voice note.
struct FirstRunView: View {
    @Environment(CaptureModel.self) private var model
    @Environment(\.openURL) private var openURL
    @State private var step: FirstRunStep
    @State private var network = NetworkPath()
    let finish: (_ recordVoiceNote: Bool) -> Void

    init(step: FirstRunStep, finish: @escaping (Bool) -> Void) {
        _step = State(initialValue: step)
        self.finish = finish
    }

    /// Skips what's already settled: a microphone answer given before, a model already on disk.
    static func firstStep(speechModel: SpeechModelStatus) -> FirstRunStep {
        if AVAudioApplication.shared.recordPermission == .undetermined { return .microphone }
        return speechModel == .ready ? .firstRecording : .speechModel
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Step \(step.number) of 3")
                .font(.footnote.monospacedDigit())
                .foregroundStyle(.inkSecondary)
                .padding(.top, 14)
            VStack(alignment: .leading, spacing: 0) {
                page
            }
            .frame(maxHeight: .infinity, alignment: .top)
            .transition(.opacity)
            .id(step)
        }
        .padding(.horizontal, 24)
        .padding(.bottom, 8)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(.canvas)
        .animation(.state, value: step)
        .animation(.state, value: model.speechModel)
    }

    @ViewBuilder private var page: some View {
        switch step {
        case .microphone:
            Hero(symbol: "mic", title: "Record on this iPhone", lead: "YapStack uses the microphone only while you record a meeting or a voice note you start. Audio saves on this iPhone as you record.")
            Spacer()
            Actions {
                Button("Continue") {
                    Task {
                        let granted = await AVAudioApplication.requestRecordPermission()
                        step = granted ? afterMicrophone : .microphoneOff
                    }
                }
                .buttonStyle(InkCapsuleStyle(expands: true))
            } secondary: {
                Button("Not now") { step = afterMicrophone }
            }
        case .microphoneOff:
            Hero(symbol: "mic", title: "The microphone is off for YapStack", lead: "Recording needs it. Turn on Microphone in Settings, then come back. Everything else works as usual.", dimmed: true)
            Spacer()
            Actions {
                Button("Open Settings") {
                    if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                }
                .buttonStyle(InkCapsuleStyle(expands: true))
            } secondary: {
                Button("Continue without") { step = afterMicrophone }
            }
        case .speechModel:
            SpeechModelStep(network: network) { step = .firstRecording }
        case .firstRecording:
            Hero(symbol: nil, title: "Make your first recording", lead: "Try a voice note. Say a sentence or two, then tap Stop. The transcript appears a few seconds later.")
            VStack(spacing: 10) {
                Button {
                    finish(true)
                } label: {
                    Image(systemName: "mic.fill")
                        .font(.system(size: 30, weight: .medium))
                        .foregroundStyle(.onInk)
                        .frame(width: 76, height: 76)
                        .background(.ink, in: .circle)
                }
                .buttonStyle(PressStyle())
                .accessibilityLabel("Record a voice note")
                Text("Voice note")
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
            }
            .frame(maxWidth: .infinity)
            .padding(.top, 48)
            Spacer()
            Actions {
                EmptyView()
            } secondary: {
                Button("Not now") { finish(false) }
            }
        }
    }

    private var afterMicrophone: FirstRunStep {
        model.speechModel == .ready ? .firstRecording : .speechModel
    }
}

/// Size, source and network before anything downloads; the cellular cost before, never after.
private struct SpeechModelStep: View {
    @Environment(CaptureModel.self) private var model
    let network: NetworkPath
    let next: () -> Void

    private var manifest: ModelManifest { model.speechInstaller.manifest }

    var body: some View {
        switch model.speechModel {
        case .notDownloaded, .downloadFailed:
            Hero(symbol: "arrow.down.to.line", title: "Download the speech model", lead: "Transcription runs on this iPhone, so your recordings never leave it to be transcribed.", top: 56)
            VStack(spacing: 0) {
                Fact(name: "Size", value: manifest.sizeText)
                Divider()
                Fact(name: "Source", value: manifest.host)
                Divider()
                Fact(name: "Network", value: network.kind.title)
            }
            .padding(.top, 28)
            if network.kind == .cellular {
                Label("You're on cellular. This download uses \(manifest.sizeText) of your data plan.", systemImage: "exclamationmark.circle")
                    .font(.subheadline)
                    .foregroundStyle(.ink)
                    .padding(.top, 16)
            }
            if case .downloadFailed(let failure) = model.speechModel {
                Text(failure.message(manifest: manifest))
                    .font(.subheadline)
                    .foregroundStyle(.failure)
                    .padding(.top, 16)
            }
            Spacer()
            Actions {
                Button(network.kind == .cellular ? "Download on cellular" : "Download · \(manifest.sizeText)") {
                    Task { await model.downloadSpeechModel() }
                }
                .buttonStyle(InkCapsuleStyle(expands: true))
            } secondary: {
                Button(network.kind == .cellular ? "Wait for Wi‑Fi" : "Later · recordings keep their audio", action: next)
            }
        case .downloading(let fraction):
            Hero(symbol: "arrow.down.to.line", title: "Downloading the speech model", lead: "Keep YapStack open, or come back later. You can record in the meantime.", top: 56)
            Progress(fraction: fraction, caption: manifest.progressText(fraction))
            Spacer()
            Actions {
                EmptyView()
            } secondary: {
                Button("Record in the meantime", action: next)
            }
        case .ready:
            Hero(symbol: "checkmark", title: "Ready to transcribe", lead: "Speech recognition is on this iPhone now. It works offline, and recordings are transcribed right after you stop.", top: 56)
            Progress(fraction: 1, caption: "\(manifest.sizeText) · stored on this iPhone")
            Spacer()
            Actions {
                Button("Continue", action: next)
                    .buttonStyle(InkCapsuleStyle(expands: true))
            } secondary: {
                EmptyView()
            }
        }
    }
}

private struct Hero: View {
    let symbol: String?
    let title: String
    let lead: String
    var dimmed = false
    var top: CGFloat = 84

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let symbol {
                Image(systemName: symbol)
                    .font(.system(size: 44, weight: .regular))
                    .foregroundStyle(dimmed ? .inkSecondary : .ink)
                    .frame(width: 56, height: 56, alignment: .leading)
                    .padding(.bottom, 24)
            }
            Text(title)
                .font(.largeTitle.bold())
                .foregroundStyle(.ink)
            Text(lead)
                .font(.body)
                .lineSpacing(2)
                .foregroundStyle(.inkSecondary)
                .padding(.top, 12)
        }
        .padding(.top, top)
    }
}

private struct Fact: View {
    let name: String
    let value: String

    var body: some View {
        LabeledContent(name, value: value)
            .font(.body)
            .foregroundStyle(.ink)
            .padding(.vertical, 12)
    }
}

/// Light numerals that echo the recorder clock, over a 6pt bar.
private struct Progress: View {
    let fraction: Double
    let caption: String

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(fraction.formatted(.percent.precision(.fractionLength(0))))
                .font(.system(size: 56, weight: .light).monospacedDigit())
                .foregroundStyle(.ink)
                .contentTransition(.numericText())
            GeometryReader { geometry in
                Capsule()
                    .fill(.ink)
                    .frame(width: geometry.size.width * fraction)
            }
            .frame(height: 6)
            .background(.controlFill, in: .capsule)
            .padding(.top, 18)
            Text(caption)
                .font(.footnote.monospacedDigit())
                .foregroundStyle(.inkSecondary)
                .padding(.top, 10)
        }
        .padding(.top, 36)
    }
}

private struct Actions<Primary: View, Secondary: View>: View {
    @ViewBuilder let primary: Primary
    @ViewBuilder let secondary: Secondary

    var body: some View {
        VStack(spacing: 6) {
            primary
                .frame(maxWidth: .infinity)
            secondary
                .font(.body)
                .foregroundStyle(.inkSecondary)
                .frame(maxWidth: .infinity, minHeight: 44)
        }
    }
}

/// Whether a download would use Wi‑Fi or the cellular data plan, kept current.
@Observable @MainActor
final class NetworkPath {
    enum Kind {
        case wifi
        case cellular
        case offline

        var title: String {
            switch self {
            case .wifi: "Wi‑Fi"
            case .cellular: "Cellular"
            case .offline: "Not connected"
            }
        }
    }

    private(set) var kind = Kind.wifi
    @ObservationIgnored private let monitor = NWPathMonitor()

    init() {
        #if DEBUG
        if UserDefaults.standard.bool(forKey: "simulateCellular") {
            kind = .cellular
            return
        }
        #endif
        monitor.pathUpdateHandler = { [weak self] path in
            let kind: Kind = path.status != .satisfied ? .offline : path.usesInterfaceType(.cellular) ? .cellular : .wifi
            Task { @MainActor in self?.kind = kind }
        }
        monitor.start(queue: .main)
    }

    deinit {
        monitor.cancel()
    }
}
