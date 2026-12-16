import Foundation
import Testing
import YapCore

/// The level vectors every platform's level helper must reproduce.
struct LevelVectors: Decodable {
    struct Constants: Decodable {
        let floor_db: Double
        let attack_ms: Double
        let release_ms: Double
        let ui_sample_hz: Double
    }

    struct Normalize: Decodable {
        let amplitude: Double
        let level: Double
    }

    struct Envelope: Decodable {
        let name: String
        let frame_seconds: Double
        let rms: [Double]
        let levels: [Double]
    }

    struct Bins: Decodable {
        let name: String
        let samples: [Float]
        let count: Int
        let levels: [Double]
    }

    let constants: Constants
    let normalize: [Normalize]
    let envelope: [Envelope]
    let peak_bins: [Bins]

    static let shared: LevelVectors = {
        let url = URL(filePath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appending(path: "Fixtures/level-vectors.json")
        return try! JSONDecoder().decode(LevelVectors.self, from: Data(contentsOf: url))
    }()
}

private func close(_ actual: [Double], _ expected: [Double]) -> Bool {
    actual.count == expected.count && zip(actual, expected).allSatisfy { abs($0 - $1) < 1e-9 }
}

struct AudioLevelTests {
    let vectors = LevelVectors.shared

    @Test func constantsMatchTheSharedVectors() {
        #expect(AudioLevel.floorDecibels == vectors.constants.floor_db)
        #expect(LevelEnvelope.attack * 1000 == vectors.constants.attack_ms)
        #expect(LevelEnvelope.release * 1000 == vectors.constants.release_ms)
        #expect(abs(1 / AudioLevel.uiSampleInterval - vectors.constants.ui_sample_hz) < 1e-9)
    }

    @Test func amplitudeMapsToLevel() {
        let actual = vectors.normalize.map { AudioLevel.normalized(amplitude: $0.amplitude) }
        #expect(close(actual, vectors.normalize.map(\.level)))
    }

    @Test(arguments: LevelVectors.shared.envelope.map(\.name))
    func envelopeFollowsFrames(_ name: String) throws {
        let vector = try #require(vectors.envelope.first { $0.name == name })
        var envelope = LevelEnvelope()
        let actual = vector.rms.map { envelope.feed(rms: $0, seconds: vector.frame_seconds) }
        #expect(close(actual, vector.levels), "\(actual)")
    }

    @Test(arguments: LevelVectors.shared.peak_bins.map(\.name))
    func peakBinsSummarizeSamples(_ name: String) throws {
        let vector = try #require(vectors.peak_bins.first { $0.name == name })
        #expect(close(PeakBins.reduce(vector.samples, into: vector.count), vector.levels))
    }
}
