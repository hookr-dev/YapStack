import AVFoundation

/// Converts a stream of buffers to another format, keeping the converter's filter state across
/// buffers. The converter holds back a few frames; `flush()` drains them at the end of input.
public final class StreamingAudioConverter {
    public let source: AVAudioFormat
    public let target: AVAudioFormat
    private let converter: AVAudioConverter
    public private(set) var framesIn = 0
    public private(set) var framesOut = 0
    /// How long the audio converted so far is.
    public var secondsOut: TimeInterval { Double(framesOut) / target.sampleRate }
    private var flushed = false

    public init?(from source: AVAudioFormat, to target: AVAudioFormat) {
        guard let converter = AVAudioConverter(from: source, to: target) else { return nil }
        self.source = source
        self.target = target
        self.converter = converter
    }

    /// The keyboard's working format: 16 kHz mono 16-bit, what the sealed audio holds.
    public static let speechFormat = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true)!

    public func convert(_ buffer: AVAudioPCMBuffer) throws -> AVAudioPCMBuffer {
        precondition(!flushed, "convert after flush")
        framesIn += Int(buffer.frameLength)
        return try run(buffer)
    }

    /// Ends the stream and returns the frames the converter still held.
    public func flush() throws -> AVAudioPCMBuffer {
        flushed = true
        return try run(nil)
    }

    private func run(_ buffer: AVAudioPCMBuffer?) throws -> AVAudioPCMBuffer {
        let ratio = target.sampleRate / source.sampleRate
        let capacity = AVAudioFrameCount((Double(buffer?.frameLength ?? 0) * ratio).rounded(.up)) + 1_024
        guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { throw CocoaError(.fileWriteUnknown) }
        final class Fed: @unchecked Sendable { var done = false }
        let fed = Fed()
        let endOfStream = buffer == nil
        var error: NSError?
        let status = converter.convert(to: out, error: &error) { _, outStatus in
            if let buffer, !fed.done {
                fed.done = true
                outStatus.pointee = .haveData
                return buffer
            }
            outStatus.pointee = endOfStream ? .endOfStream : .noDataNow
            return nil
        }
        if status == .error { throw error ?? CocoaError(.fileWriteUnknown) }
        framesOut += Int(out.frameLength)
        return out
    }
}

public enum PCMData {
    /// A mono float buffer from little-endian Float32 samples.
    public static func floatBuffer(float32 data: Data, sampleRate: Double) -> AVAudioPCMBuffer? {
        let frames = data.count / 4
        guard
            frames > 0,
            let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate, channels: 1, interleaved: false),
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)),
            let out = buffer.floatChannelData?[0]
        else { return nil }
        buffer.frameLength = AVAudioFrameCount(frames)
        data.withUnsafeBytes { raw in
            for i in 0..<frames {
                out[i] = Float(bitPattern: UInt32(littleEndian: raw.loadUnaligned(fromByteOffset: i * 4, as: UInt32.self)))
            }
        }
        return buffer
    }

    /// The samples of a mono 16-bit buffer as little-endian bytes.
    public static func int16Bytes(_ buffer: AVAudioPCMBuffer) -> Data {
        guard let channel = buffer.int16ChannelData?[0], buffer.frameLength > 0 else { return Data() }
        var data = Data(capacity: Int(buffer.frameLength) * 2)
        for i in 0..<Int(buffer.frameLength) {
            withUnsafeBytes(of: channel[i].littleEndian) { data.append(contentsOf: $0) }
        }
        return data
    }

    /// The loudest sample of a mono float buffer.
    public static func peak(_ buffer: AVAudioPCMBuffer) -> Float {
        guard let channel = buffer.floatChannelData?[0] else { return 0 }
        var peak: Float = 0
        for i in 0..<Int(buffer.frameLength) { peak = max(peak, abs(channel[i])) }
        return peak
    }

    /// Root mean square of a mono float buffer, for the level meter.
    public static func rms(_ buffer: AVAudioPCMBuffer) -> Double {
        guard let channel = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return 0 }
        var sum = 0.0
        for i in 0..<Int(buffer.frameLength) { sum += Double(channel[i] * channel[i]) }
        return (sum / Double(buffer.frameLength)).squareRoot()
    }
}
