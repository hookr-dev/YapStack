import AVFoundation
import Foundation

/// One capture written by a process that may die before it finishes with it: raw mono 16-bit
/// little-endian PCM beside a JSON manifest. The manifest is written before the first sample, so
/// another process can recover the audio whether or not the writer sealed it.
public struct SealedAudio: Codable, Equatable, Sendable, Identifiable {
    public enum State: String, Codable, Sendable {
        /// The writer is still appending, or died while it was.
        case recording
        /// The writer closed the file; nothing more will be appended.
        case sealed
    }

    public let id: UUID
    public let startedAt: Date
    public let sampleRate: Int
    public var state: State

    public init(id: UUID = UUID(), startedAt: Date, sampleRate: Int, state: State = .recording) {
        self.id = id
        self.startedAt = startedAt
        self.sampleRate = sampleRate
        self.state = state
    }
}

/// A directory of `SealedAudio`, written by one process and collected by another.
public struct SealedAudioInbox: Sendable {
    /// A capture still `recording` whose audio hasn't grown for this long belongs to a writer
    /// that is gone.
    public static let abandonedAfter: TimeInterval = 10

    public let directory: URL

    public init(directory: URL) {
        self.directory = directory
    }

    /// Where the keyboard leaves its own recordings for the app, and the app leaves Keyboard
    /// dictation audio that didn't become text. Under Library, so a device's
    /// App Group container listing shows it. Nil when the App Group is unreachable.
    public static func keyboardCaptures(fileManager: FileManager = .default) -> SealedAudioInbox? {
        AppGroup.containerURL(fileManager: fileManager)
            .map { SealedAudioInbox(directory: $0.appending(path: "Library/KeyboardCaptures", directoryHint: .isDirectory)) }
    }

    public func pcmURL(for id: UUID) -> URL { directory.appending(path: "\(id.uuidString).pcm", directoryHint: .notDirectory) }
    private func manifest(for id: UUID) -> SharedFile<SealedAudio> {
        SharedFile(url: directory.appending(path: "\(id.uuidString).json", directoryHint: .notDirectory))
    }

    /// Writes the manifest and an empty audio file, and returns a writer that appends to it.
    public func begin(_ audio: SealedAudio) throws -> SealedAudioWriter {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let url = pcmURL(for: audio.id)
        guard FileManager.default.createFile(atPath: url.path, contents: nil) else { throw CocoaError(.fileWriteUnknown) }
        try manifest(for: audio.id).write(audio)
        return try SealedAudioWriter(handle: FileHandle(forWritingTo: url), audio: audio, manifest: manifest(for: audio.id))
    }

    /// Copies a recording in, already sealed. Throws without leaving a partial copy.
    public func save(recordingAt url: URL, startedAt: Date) throws {
        let file = try AVAudioFile(forReading: url)
        let format = StreamingAudioConverter.speechFormat
        guard
            let converter = StreamingAudioConverter(from: file.processingFormat, to: format),
            let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: 65_536)
        else { throw CocoaError(.fileReadCorruptFile) }
        let writer = try begin(SealedAudio(startedAt: startedAt, sampleRate: Int(format.sampleRate)))
        do {
            while file.framePosition < file.length {
                try file.read(into: buffer)
                try writer.append(PCMData.int16Bytes(converter.convert(buffer)))
            }
            try writer.append(PCMData.int16Bytes(converter.flush()))
            try writer.seal()
        } catch {
            discard(writer.audio.id)
            throw error
        }
    }

    /// Captures another process can take: every sealed one, and any `recording` one whose
    /// writer stopped appending more than `abandonedAfter` ago. Oldest first.
    public func pending(now: Date = Date()) -> [SealedAudio] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []
        return names.filter { $0.hasSuffix(".json") }
            .compactMap { name in UUID(uuidString: String(name.dropLast(5))).flatMap { manifest(for: $0).read() } }
            .filter { audio in
                switch audio.state {
                case .sealed: true
                case .recording: now.timeIntervalSince(lastWrite(audio.id) ?? audio.startedAt) >= Self.abandonedAfter
                }
            }
            .sorted { $0.startedAt < $1.startedAt }
    }

    public func discard(_ id: UUID) {
        try? FileManager.default.removeItem(at: pcmURL(for: id))
        manifest(for: id).clear()
    }

    /// Frames in the audio file.
    public func frameCount(_ id: UUID) -> Int {
        let attributes = try? FileManager.default.attributesOfItem(atPath: pcmURL(for: id).path)
        return (attributes?[.size] as? Int ?? 0) / 2
    }

    /// Rewrites the capture as a mono 16-bit CAF, the format the app records and transcribes.
    public func exportCAF(_ audio: SealedAudio, to destination: URL) throws {
        let data = try Data(contentsOf: pcmURL(for: audio.id))
        guard let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: Double(audio.sampleRate), channels: 1, interleaved: true)
        else { throw CocoaError(.fileWriteUnknown) }
        let file = try AVAudioFile(forWriting: destination, settings: format.settings, commonFormat: .pcmFormatInt16, interleaved: true)
        let chunkFrames = 16_384
        var offset = 0
        while offset < data.count / 2 {
            let frames = min(chunkFrames, data.count / 2 - offset)
            guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)),
                  let channel = buffer.int16ChannelData?[0]
            else { throw CocoaError(.fileWriteUnknown) }
            buffer.frameLength = AVAudioFrameCount(frames)
            data.withUnsafeBytes { raw in
                for i in 0..<frames {
                    channel[i] = Int16(littleEndian: raw.loadUnaligned(fromByteOffset: (offset + i) * 2, as: Int16.self))
                }
            }
            try file.write(from: buffer)
            offset += frames
        }
    }

    private func lastWrite(_ id: UUID) -> Date? {
        try? FileManager.default.attributesOfItem(atPath: pcmURL(for: id).path)[.modificationDate] as? Date
    }
}

/// Appends to one `SealedAudio` until it is sealed. Each append reaches the file before it returns.
public final class SealedAudioWriter {
    public private(set) var audio: SealedAudio
    private let handle: FileHandle
    private let manifest: SharedFile<SealedAudio>
    public private(set) var framesWritten = 0

    init(handle: FileHandle, audio: SealedAudio, manifest: SharedFile<SealedAudio>) {
        self.handle = handle
        self.audio = audio
        self.manifest = manifest
    }

    /// Appends mono 16-bit little-endian samples.
    public func append(_ pcm: Data) throws {
        guard audio.state == .recording, !pcm.isEmpty else { return }
        try handle.write(contentsOf: pcm)
        framesWritten += pcm.count / 2
    }

    /// Closes the file and marks it sealed, so a collector takes it at once.
    public func seal() throws {
        guard audio.state == .recording else { return }
        try handle.close()
        audio.state = .sealed
        try manifest.write(audio)
    }
}
