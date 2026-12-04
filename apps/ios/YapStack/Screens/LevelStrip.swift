import SwiftUI

/// The live voice graphic: one bar per level sample, newest on the right. While capture is live
/// the newest bars are amber, fading to `rest` over about 1.2 s. Otherwise the strip lies flat.
struct LevelStrip: View {
    struct Metrics {
        var bars: Int
        var barWidth: CGFloat
        var gap: CGFloat
        var height: CGFloat

        static let recorder = Metrics(bars: 32, barWidth: 3, gap: 3, height: 44)
        static let capsule = Metrics(bars: 12, barWidth: 2.5, gap: 2, height: 22)
    }

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let levels: [Double]
    let isLive: Bool
    var metrics = Metrics.recorder
    var rest: Color = .inkTertiary

    /// 1.2 s of samples at the shared 15 Hz UI rate.
    private static let amberSamples = 18.0
    private static let flat: CGFloat = 2

    var body: some View {
        let bars = displayed
        Canvas { context, size in
            for (index, level) in bars.enumerated() {
                let height = isLive ? Self.flat + level * (size.height - Self.flat) : Self.flat
                let rect = CGRect(
                    x: CGFloat(index) * (metrics.barWidth + metrics.gap),
                    y: (size.height - height) / 2,
                    width: metrics.barWidth,
                    height: height
                )
                let age = Double(bars.count - 1 - index)
                let amber = isLive ? max(0, 1 - age / Self.amberSamples) : 0
                context.fill(
                    Path(roundedRect: rect, cornerRadius: metrics.barWidth / 2, style: .continuous),
                    with: .color(rest.mix(with: .capture, by: amber))
                )
            }
        }
        .frame(
            width: CGFloat(metrics.bars) * metrics.barWidth + CGFloat(metrics.bars - 1) * metrics.gap,
            height: metrics.height
        )
        .accessibilityHidden(true)
    }

    /// The newest samples. Under Reduce Motion the bars hold still and only their height follows
    /// the current level.
    private var displayed: [Double] {
        guard reduceMotion else { return Array(levels.suffix(metrics.bars)) }
        let current = levels.last ?? 0
        return (0..<metrics.bars).map { index in
            let position = Double(index) / Double(max(metrics.bars - 1, 1))
            return current * (0.55 + 0.45 * sin(position * .pi))
        }
    }
}
