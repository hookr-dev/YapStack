import Foundation

/// The audio-to-level mapping every level graphic shares, on every platform: a linear amplitude
/// becomes dBFS, mapped linearly from a −60 dB floor (0) to 0 dBFS (1). No auto-gain, so a
/// steady voice looks steady.
public enum AudioLevel {
    public static let floorDecibels = -60.0
    /// How often a UI reads the level: 15 Hz.
    public static let uiSampleInterval = 1.0 / 15

    public static func normalized(amplitude: Double) -> Double {
        guard amplitude > 0 else { return 0 }
        let decibels = 20 * log10(amplitude)
        return min(max((decibels - floorDecibels) / -floorDecibels, 0), 1)
    }
}

/// Smooths per-frame RMS into a displayed level: rises with a 60 ms time constant and falls
/// with a 180 ms one, so syllables register and the graphic doesn't flicker.
public struct LevelEnvelope: Sendable, Equatable {
    public static let attack = 0.060
    public static let release = 0.180

    public private(set) var level = 0.0

    public init() {}

    /// Feeds one frame's RMS amplitude, lasting `seconds`, and returns the new level in 0...1.
    @discardableResult
    public mutating func feed(rms: Double, seconds: Double) -> Double {
        let target = AudioLevel.normalized(amplitude: rms)
        let timeConstant = target > level ? Self.attack : Self.release
        level += (target - level) * (1 - exp(-seconds / timeConstant))
        return level
    }
}

/// A waveform summary: `count` bins over a window of samples, each the normalized level of the
/// bin's loudest sample. Bin `i` holds samples `i * n / count ..< (i + 1) * n / count`, so
/// bins differ by at most one sample and an empty bin reads 0.
public enum PeakBins {
    public static func reduce(_ samples: [Float], into count: Int) -> [Double] {
        (0..<count).map { bin in
            let range = (bin * samples.count / count)..<((bin + 1) * samples.count / count)
            let peak = samples[range].reduce(Float(0)) { max($0, abs($1)) }
            return AudioLevel.normalized(amplitude: Double(peak))
        }
    }
}
