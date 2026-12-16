import AVFoundation
import Foundation
import Testing
@testable import YapCore

struct SealedAudioInboxTests {
    let inbox = SealedAudioInbox(directory: FileManager.default.temporaryDirectory.appending(path: "inbox-\(UUID().uuidString)"))
    let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    private func samples(_ count: Int) -> Data {
        var data = Data()
        for i in 0..<count { withUnsafeBytes(of: Int16(truncatingIfNeeded: i * 7).littleEndian) { data.append(contentsOf: $0) } }
        return data
    }

    private func setLastWrite(_ id: UUID, _ date: Date) throws {
        try FileManager.default.setAttributes([.modificationDate: date], ofItemAtPath: inbox.pcmURL(for: id).path)
    }

    @Test func aSealedCaptureIsPendingAtOnce() throws {
        let writer = try inbox.begin(SealedAudio(startedAt: t0, sampleRate: 16_000))
        try writer.append(samples(1_600))
        try writer.seal()
        let pending = inbox.pending(now: t0)
        #expect(pending.map(\.id) == [writer.audio.id])
        #expect(pending.first?.state == .sealed)
        #expect(inbox.frameCount(writer.audio.id) == 1_600)
    }

    @Test func aCaptureStillBeingWrittenIsNotPending() throws {
        let writer = try inbox.begin(SealedAudio(startedAt: t0, sampleRate: 16_000))
        try writer.append(samples(160))
        try setLastWrite(writer.audio.id, t0)
        #expect(inbox.pending(now: t0 + SealedAudioInbox.abandonedAfter - 1).isEmpty)
    }

    @Test func aCaptureWhoseWriterDiedIsPendingOnceItGoesQuiet() throws {
        let writer = try inbox.begin(SealedAudio(startedAt: t0, sampleRate: 16_000))
        try writer.append(samples(160))
        try setLastWrite(writer.audio.id, t0)
        let pending = inbox.pending(now: t0 + SealedAudioInbox.abandonedAfter)
        #expect(pending.map(\.id) == [writer.audio.id])
        #expect(pending.first?.state == .recording)
    }

    @Test func pendingIsOldestFirstAndDiscardRemovesBothFiles() throws {
        let later = try inbox.begin(SealedAudio(startedAt: t0 + 60, sampleRate: 16_000))
        let earlier = try inbox.begin(SealedAudio(startedAt: t0, sampleRate: 16_000))
        try later.seal()
        try earlier.seal()
        #expect(inbox.pending(now: t0 + 61).map(\.id) == [earlier.audio.id, later.audio.id])
        inbox.discard(earlier.audio.id)
        #expect(inbox.pending(now: t0 + 61).map(\.id) == [later.audio.id])
        #expect(!FileManager.default.fileExists(atPath: inbox.pcmURL(for: earlier.audio.id).path))
    }

    @Test func appendsAfterSealAreIgnored() throws {
        let writer = try inbox.begin(SealedAudio(startedAt: t0, sampleRate: 16_000))
        try writer.append(samples(10))
        try writer.seal()
        try writer.append(samples(10))
        #expect(inbox.frameCount(writer.audio.id) == 10)
    }

    @Test func exportsEveryFrameToACAF() throws {
        let writer = try inbox.begin(SealedAudio(startedAt: t0, sampleRate: 16_000))
        let pcm = samples(40_000)
        try writer.append(pcm)
        try writer.seal()
        let destination = inbox.directory.appending(path: "out.caf")
        try inbox.exportCAF(writer.audio, to: destination)
        let file = try AVAudioFile(forReading: destination, commonFormat: .pcmFormatInt16, interleaved: true)
        #expect(file.length == 40_000)
        #expect(file.fileFormat.sampleRate == 16_000)
        var read = Data()
        while file.framePosition < file.length {
            let buffer = try #require(AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: 8_192))
            try file.read(into: buffer)
            read.append(PCMData.int16Bytes(buffer))
        }
        #expect(read == pcm)
    }

    /// A microphone-format recording: Float32 at 48 kHz, a 440 Hz tone.
    private func recording(frames: Int) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "recording-\(UUID().uuidString).caf")
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1))
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)))
        buffer.frameLength = AVAudioFrameCount(frames)
        for i in 0..<frames { buffer.floatChannelData![0][i] = 0.5 * sin(Float(i) * 2 * .pi * 440 / 48_000) }
        try file.write(from: buffer)
        return url
    }

    @Test func aSavedRecordingIsSealedWhole() throws {
        try inbox.save(recordingAt: recording(frames: 150_000), startedAt: t0)
        let saved = try #require(inbox.pending(now: t0).first)
        #expect(saved.state == .sealed)
        #expect(saved.startedAt == t0)
        #expect(saved.sampleRate == 16_000)
        #expect(abs(inbox.frameCount(saved.id) - 50_000) <= 1)
        let pcm = try Data(contentsOf: inbox.pcmURL(for: saved.id))
        let loudest = pcm.withUnsafeBytes { $0.bindMemory(to: Int16.self).map { abs(Int($0)) }.max() ?? 0 }
        #expect((15_000...17_500).contains(loudest))
    }

    @Test func aRecordingThatCantBeReadThrowsAndLeavesNothing() {
        #expect(throws: (any Error).self) {
            try inbox.save(recordingAt: inbox.directory.appending(path: "missing.caf"), startedAt: t0)
        }
        #expect(inbox.pending(now: t0 + 3_600).isEmpty)
    }
}
