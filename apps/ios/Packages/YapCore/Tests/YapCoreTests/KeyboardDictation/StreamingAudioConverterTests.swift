import AVFoundation
import Foundation
import Testing
@testable import YapCore

struct StreamingAudioConverterTests {
    private func sine(frames: Int, sampleRate: Double, block: Int) -> [AVAudioPCMBuffer] {
        var data = Data()
        for i in 0..<frames {
            let value = Float(0.5 * sin(2 * Double.pi * 440 * Double(i) / sampleRate))
            withUnsafeBytes(of: value.bitPattern.littleEndian) { data.append(contentsOf: $0) }
        }
        return stride(from: 0, to: frames, by: block).compactMap { start in
            PCMData.floatBuffer(float32: data.subdata(in: start * 4..<min(start + block, frames) * 4), sampleRate: sampleRate)
        }
    }

    @Test(arguments: [48_000.0, 44_100.0])
    func oneSecondInPageBlocksBecomesOneSecondAt16kHz(sampleRate: Double) throws {
        let blocks = sine(frames: Int(sampleRate), sampleRate: sampleRate, block: 4_096)
        let converter = try #require(StreamingAudioConverter(from: blocks[0].format, to: StreamingAudioConverter.speechFormat))
        var out = 0
        for block in blocks { out += Int(try converter.convert(block).frameLength) }
        let beforeFlush = out
        out += Int(try converter.flush().frameLength)
        #expect(converter.framesIn == Int(sampleRate))
        #expect(converter.framesOut == out)
        // The flush drains what the resampler held back; without it the tail is lost.
        #expect(out > beforeFlush)
        #expect(abs(out - 16_000) <= 1)
        #expect(abs(converter.secondsOut - 1) < 0.001)
    }

    @Test func outputIsInt16Mono16kHzAndKeepsTheSignal() throws {
        let blocks = sine(frames: 48_000, sampleRate: 48_000, block: 4_096)
        let converter = try #require(StreamingAudioConverter(from: blocks[0].format, to: StreamingAudioConverter.speechFormat))
        var bytes = Data()
        for block in blocks { bytes.append(PCMData.int16Bytes(try converter.convert(block))) }
        bytes.append(PCMData.int16Bytes(try converter.flush()))
        let peak = bytes.withUnsafeBytes { raw in
            stride(from: 0, to: raw.count, by: 2).map { abs(Int(raw.loadUnaligned(fromByteOffset: $0, as: Int16.self))) }.max() ?? 0
        }
        // A 0.5 sine survives as about half of full scale.
        #expect(peak > 15_000 && peak < 17_500)
    }

    @Test func floatBufferReadsLittleEndianFloat32() throws {
        var data = Data()
        for value: Float in [0, 0.25, -1] { withUnsafeBytes(of: value.bitPattern.littleEndian) { data.append(contentsOf: $0) } }
        let buffer = try #require(PCMData.floatBuffer(float32: data, sampleRate: 48_000))
        #expect(buffer.frameLength == 3)
        #expect(Array(UnsafeBufferPointer(start: buffer.floatChannelData![0], count: 3)) == [0, 0.25, -1])
        #expect(PCMData.floatBuffer(float32: Data(), sampleRate: 48_000) == nil)
    }

    @Test func rmsOfASquareWaveIsItsAmplitude() throws {
        var data = Data()
        for i in 0..<100 { withUnsafeBytes(of: Float(i % 2 == 0 ? 0.5 : -0.5).bitPattern.littleEndian) { data.append(contentsOf: $0) } }
        let buffer = try #require(PCMData.floatBuffer(float32: data, sampleRate: 48_000))
        #expect(abs(PCMData.rms(buffer) - 0.5) < 1e-9)
        #expect(PCMData.peak(buffer) == 0.5)
    }
}
