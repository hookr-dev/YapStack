#if DEBUG
import SwiftUI
import YapCore

/// Renders the Lock Screen card on a Lock Screen-like backdrop for design review screenshots,
/// since the simulator can't be locked from the command line: launch with
/// `-activityGallery recording|paused|dictating|ready|readyOpenEnded|saved`.
struct LiveActivityGallery: View {
    let presentation: ActivityPresentation

    init(name: String) {
        let now = Date()
        let bars: [UInt8] = [1, 2, 1, 3, 4, 2, 3, 5, 4, 3, 2, 1, 1, 2, 3, 4, 5, 6, 4, 3, 4, 5, 3, 4]
        presentation = switch name {
        case "paused":
            ActivityPresentation(kind: .meeting, startedAt: now.addingTimeInterval(-2_562), phase: .paused(elapsed: 2_562), bars: bars)
        case "dictating":
            ActivityPresentation(kind: .dictation, startedAt: now.addingTimeInterval(-15), phase: .live(since: now.addingTimeInterval(-15)), bars: bars)
        case "ready":
            ActivityPresentation(kind: .dictation, startedAt: now, phase: .ready(until: now.addingTimeInterval(552)), bars: [])
        case "readyOpenEnded":
            ActivityPresentation(kind: .dictation, startedAt: now, phase: .ready(until: nil), bars: [])
        case "saved":
            ActivityPresentation(kind: .meeting, startedAt: now.addingTimeInterval(-2_562), phase: .saved(duration: 2_562, transcript: .transcribing), bars: [])
        default:
            ActivityPresentation(kind: .meeting, startedAt: now.addingTimeInterval(-2_562), phase: .live(since: now.addingTimeInterval(-2_562)), bars: bars)
        }
    }

    var body: some View {
        VStack(spacing: 4) {
            Text(Date(), format: .dateTime.weekday(.wide).month(.wide).day())
                .font(.title3.weight(.semibold))
            Text(Date(), format: .dateTime.hour().minute())
                .font(.system(size: 96, weight: .bold, design: .rounded))
            Spacer()
            LockScreenCard(presentation: presentation)
                .background(.black)
                .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                .padding(.horizontal, 14)
                .padding(.bottom, 120)
        }
        .padding(.top, 60)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(LinearGradient(colors: [Color(white: 0.92), Color(white: 0.72)], startPoint: .top, endPoint: .bottom))
        .ignoresSafeArea()
        .environment(\.colorScheme, .dark)
    }
}
#endif
