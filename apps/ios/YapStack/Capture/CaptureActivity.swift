import ActivityKit
import Foundation
import YapCore

/// One Live Activity for one stretch of microphone use. Phases update when they change; the
/// level reaches the activity only as coarse bars, once per `levelWindow` at most and only when
/// they changed, because ActivityKit throttles frequent updates and caps each one at 4 KB.
@MainActor
final class CaptureActivity {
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

    private func content(_ phase: Phase) -> ActivityContent<CaptureActivityAttributes.ContentState> {
        ActivityContent(
            state: CaptureActivityAttributes.ContentState(phase: phase, bars: levels.bars),
            staleDate: Self.staleDate(phase)
        )
    }

    /// When the system should stop trusting the card. A ready session ends at `until`; if the app
    /// isn't alive to end it then, the card turns stale instead of saying "ready" forever. A session
    /// set to last until the user ends it has no stale date: iOS ends the activity at its eight-hour
    /// limit, and the next launch sweeps it (`endLeftovers`).
    static func staleDate(_ phase: Phase) -> Date? {
        if case let .ready(until) = phase { until } else { nil }
    }

    private func push() {
        guard let activityID, let phase else { return }
        let content = content(phase)
        Task { await Self.activity(activityID)?.update(content) }
    }

    private nonisolated static func activity(_ id: String) -> Activity<CaptureActivityAttributes>? {
        Activity<CaptureActivityAttributes>.activities.first { $0.id == id }
    }
}

#if DEBUG
extension CaptureActivity {
    /// Shows the expanded island, as an alerting update does, for simulator screenshots.
    func presentExpanded() {
        guard let activityID, let phase else { return }
        let content = content(phase)
        let alert = AlertConfiguration(title: "YapStack", body: "Recording", sound: .default)
        Task { await Self.activity(activityID)?.update(content, alertConfiguration: alert) }
    }
}
#endif
