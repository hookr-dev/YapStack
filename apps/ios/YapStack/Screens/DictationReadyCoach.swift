import SwiftUI
import YapCore
import YapKeyboardUI

/// Shown when the keyboard opened YapStack to start the microphone: dictation is ready, how to get
/// back to the app you were in, and how long the keyboard now dictates without opening YapStack.
/// In full the first few times, then as one compact line. It never blocks: dictation has already
/// started underneath, and leaving the app dismisses it.
struct DictationReadyCoach: View {
    let detail: ShowingCounter.Detail
    let length: DictationSessionLength
    /// The keyboard's request is being dictated right now.
    let isListening: Bool
    let done: () -> Void

    static let counter = ShowingCounter(key: "dictationReadyCoachShowings", fullShowings: 3)

    /// The content's own height, measured, so the sheet fits it at every text size.
    @State private var contentHeight: CGFloat?
    @State private var bottomInset: CGFloat = 0

    /// Sized to its content so it sits low and leaves the app visible above it. At large text
    /// sizes the sheet stops at the system's limit and the content scrolls.
    var body: some View {
        ScrollView {
            Group {
                switch detail {
                case .full: full
                case .compact: compact
                }
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { contentHeight = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .onGeometryChange(for: CGFloat.self) { $0.safeAreaInsets.bottom } action: { bottomInset = $0 }
        .presentationDetents([.height(sheetHeight)])
    }

    private var sheetHeight: CGFloat {
        guard let contentHeight else { return detail == .full ? 470 : 112 }
        return contentHeight + bottomInset
    }

    private var full: some View {
        VStack(alignment: .leading, spacing: 0) {
            SwipeBackIllustration()
                .frame(height: 132)
                .frame(maxWidth: .infinity)
                .padding(.top, 28)
            Text("Swipe right along the bottom edge to go back")
                .font(.title3.weight(.semibold))
                .foregroundStyle(.ink)
                .padding(.top, 24)
            Text(statusLine)
                .font(.body)
                .foregroundStyle(.inkSecondary)
                .padding(.top, 8)
            Text(windowLine)
                .font(.body)
                .foregroundStyle(.inkSecondary)
                .padding(.top, 12)
            Spacer(minLength: 16)
            Button("Done", action: done)
                .buttonStyle(FillCapsuleStyle())
                .frame(maxWidth: .infinity)
        }
        .padding(.horizontal, 24)
        .padding(.bottom, 8)
    }

    private var compact: some View {
        HStack(alignment: .center, spacing: 16) {
            SwipeBackIllustration(scale: 0.5)
                .frame(width: 76, height: 66)
            VStack(alignment: .leading, spacing: 2) {
                Text("Swipe right along the bottom edge to go back")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.ink)
                Text(compactWindowLine)
                    .font(.subheadline)
                    .foregroundStyle(.inkSecondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: done) {
                Image(systemName: "xmark")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(.inkSecondary)
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel("Done")
        }
        .padding(.leading, 20)
        .padding(.trailing, 10)
        .padding(.vertical, 12)
    }

    private var statusLine: String {
        isListening
            ? "Listening. Back in your app, tap Stop on the keyboard to insert it."
            : "Back in your app, tap the mic on the keyboard."
    }

    private var windowLine: String {
        if let duration = length.duration {
            return "For the next \(Self.spoken(duration)), you can dictate in any app without opening YapStack."
        }
        return "Until you end it, you can dictate in any app without opening YapStack."
    }

    private var compactWindowLine: String {
        if let duration = length.duration {
            return "Dictate in any app for \(Self.spoken(duration)) without opening YapStack."
        }
        return "Dictate in any app until you end it."
    }

    /// "15 minutes", "1 hour".
    static func spoken(_ duration: TimeInterval) -> String {
        Duration.seconds(duration).formatted(.units(allowed: [.hours, .minutes], width: .wide))
    }
}

/// The bottom of an iPhone: a finger slides right along the home indicator and the app you were
/// in slides back in from the left, over YapStack. Under Reduce Motion it holds the halfway frame.
private struct SwipeBackIllustration: View {
    var scale: CGFloat = 1
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private let width: CGFloat = 152
    private let height: CGFloat = 132

    var body: some View {
        Group {
            if reduceMotion {
                frame(progress: 0.5)
            } else {
                TimelineView(.animation) { context in
                    frame(progress: Self.progress(at: context.date))
                }
            }
        }
        .frame(width: width, height: height)
        .scaleEffect(scale)
        .frame(width: width * scale, height: height * scale)
        .accessibilityHidden(true)
    }

    /// 0 → 1 over the swipe, then a pause on each end: 2.6 s in all.
    private static func progress(at date: Date) -> CGFloat {
        let t = date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 2.6)
        let swipe = min(max((t - 0.6) / 1.1, 0), 1)
        // Ease out, like the system's own transition.
        return 1 - pow(1 - swipe, 3)
    }

    private func frame(progress: CGFloat) -> some View {
        let screen = RoundedRectangle(cornerRadius: 30, style: .continuous)
        return ZStack(alignment: .bottom) {
            // YapStack, leaving to the right.
            YapStackPane()
                .offset(x: progress * width)
            // The app you were in, arriving from the left.
            PreviousAppPane()
                .offset(x: (progress - 1) * width)
            // The home indicator, and the finger travelling along it.
            Capsule()
                .fill(.ink)
                .frame(width: 56, height: 4)
                .padding(.bottom, 8)
            Circle()
                .fill(.ink.opacity(0.16))
                .overlay(Circle().strokeBorder(.ink.opacity(0.35), lineWidth: 1))
                .frame(width: 26, height: 26)
                .offset(x: -36 + 72 * progress)
                .padding(.bottom, -3)
                .opacity(progress < 1 ? 1 : 0)
        }
        .frame(width: width, height: height)
        .clipShape(screen)
        .overlay(screen.strokeBorder(.ink.opacity(0.2), lineWidth: 1.5))
        // Only the lower part of the phone shows: the top edge fades out.
        .mask(LinearGradient(stops: [.init(color: .clear, location: 0), .init(color: .black, location: 0.28)],
                             startPoint: .top, endPoint: .bottom))
    }
}

private struct YapStackPane: View {
    var body: some View {
        ZStack {
            Color(.secondarySystemBackground)
            Image.yapStackMark
                .resizable()
                .renderingMode(.template)
                .scaledToFit()
                .frame(height: 22)
                .foregroundStyle(.inkTertiary)
                .offset(y: 6)
        }
    }
}

/// A message thread, abstracted to bubbles.
private struct PreviousAppPane: View {
    var body: some View {
        ZStack(alignment: .top) {
            Color(.systemBackground)
            VStack(spacing: 6) {
                bubble(width: 78, leading: true)
                bubble(width: 64, leading: false)
                bubble(width: 92, leading: true)
            }
            .padding(.horizontal, 14)
            .padding(.top, 34)
        }
    }

    private func bubble(width: CGFloat, leading: Bool) -> some View {
        Capsule()
            .fill(leading ? Color(.systemGray5) : Color(.label).opacity(0.75))
            .frame(width: width, height: 14)
            .frame(maxWidth: .infinity, alignment: leading ? .leading : .trailing)
    }
}
