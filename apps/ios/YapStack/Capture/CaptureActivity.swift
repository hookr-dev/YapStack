import ActivityKit
import Foundation
import YapCore

/// The card a stopped recording keeps while its transcript is on the way.
@MainActor
protocol TranscriptCard: AnyObject {
    /// Tells iOS to treat the card as stale from `date`, and returns once iOS has the update.
    func markStale(at date: Date) async
    /// Pushes the current phase again with its usual stale date.
    func refresh()
    func end(_ phase: CaptureActivityAttributes.Phase?, dismissal: ActivityUIDismissalPolicy)
}

/// One Live Activity for one stretch of microphone use. Phases update when they change; the
/// level reaches the activity only as coarse bars, once per `levelWindow` at most and only when
/// they changed, because ActivityKit throttles frequent updates and caps each one at 4 KB.
@MainActor
final class CaptureActivity: TranscriptCard {
    typealias Phase = CaptureActivityAttributes.Phase

    /// One bar per window: 24 bars show the last 48 s.
    static let levelWindow: TimeInterval = 2
    /// The ended card stays this long after the transcript lands.
    static let savedCardLifetime: TimeInterval = 15 * 60

    /// Held by id: `Activity` isn't Sendable, so each update looks it up off the main actor.
    private var activityID: String?
    private var phase: Phase?
    private var levels = CoarseLevels(window: levelWindow)

    /// Starting fails quietly when the user turned Live Activities off for YapStack: that's their
    /// setting, and recording doesn't depend on it.
    func start(kind: CaptureActivityAttributes.Kind, startedAt: Date, phase: Phase) {
        guard activityID == nil, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        self.phase = phase
        activityID = try? Activity.request(
            attributes: CaptureActivityAttributes(kind: kind, startedAt: startedAt),
            content: content(phase)
        ).id
    }

    func update(_ phase: Phase) {
        guard phase != self.phase else { return }
        self.phase = phase
        push()
    }

    /// Marks the card stale from `date`: the app may be suspended by then and can't finish what
    /// the card says it's doing. `refresh()` takes it back when the app returns.
    func markStale(at date: Date) async {
        guard let activityID, let phase else { return }
        await Self.activity(activityID)?.update(content(phase, staleDate: date))
    }

    func refresh() {
        push()
    }

    func feed(_ level: Double, at now: Date) {
        guard levels.feed(level, at: now) != nil else { return }
        push()
    }

    /// Ends with a final card, or with none when `phase` is nil.
    func end(_ phase: Phase?, dismissal: ActivityUIDismissalPolicy) {
        guard let activityID else { return }
        self.activityID = nil
        let final = phase.map { content($0) }
        Task { await Self.activity(activityID)?.end(final, dismissalPolicy: dismissal) }
    }

    /// Ends every activity a previous process left behind. A fresh process holds no microphone,
    /// so anything still showing describes a capture that is over: the app was closed, crashed or
    /// was killed before it could end its activity. The ids are read now, so an activity this
    /// process starts afterwards is never swept.
    static func endLeftovers() {
        let ids = Activity<CaptureActivityAttributes>.activities.map(\.id)
        guard !ids.isEmpty else { return }
        Task {
            for id in ids {
                await activity(id)?.end(nil, dismissalPolicy: .immediate)
            }
        }
    }

    private func content(_ phase: Phase, staleDate: Date? = nil) -> ActivityContent<CaptureActivityAttributes.ContentState> {
        ActivityContent(
            state: CaptureActivityAttributes.ContentState(phase: phase, bars: levels.bars),
            staleDate: staleDate ?? Self.staleDate(phase, now: Date())
        )
    }

    /// When the system should stop trusting the card. A ready session ends at `until`; if the app
    /// isn't alive to end it then, the card turns stale instead of saying "ready" forever. A session
    /// set to last until the user ends it has no stale date: iOS ends the activity at its eight-hour
    /// limit, and the next launch sweeps it (`endLeftovers`). A transcript in progress turns stale
    /// well after it should have landed, in case iOS ended the app without warning.
    static func staleDate(_ phase: Phase, now: Date) -> Date? {
        switch phase {
        case let .ready(until): until
        case let .saved(duration, .transcribing): now.addingTimeInterval(max(transcribingFloor, duration))
        case .live, .paused, .saved: nil
        }
    }

    /// The shortest wait before a transcript in progress turns stale.
    static let transcribingFloor: TimeInterval = 10 * 60

    private func push(staleDate: Date? = nil) {
        guard let activityID, let phase else { return }
        let content = content(phase, staleDate: staleDate)
        Task { await Self.activity(activityID)?.update(content) }
    }

    private nonisolated static func activity(_ id: String) -> Activity<CaptureActivityAttributes>? {
        Activity<CaptureActivityAttributes>.activities.first { $0.id == id }
    }
}
