import UserNotifications

/// The notice that tells the user a recording stopped when the app did.
@MainActor
protocol RecordingNotice {
    func arm()
    func withdraw()
}

/// A "recording interrupted" notification kept scheduled ahead of now while recording.
/// Every save tick pushes it back, so it only fires if the app stops ticking: killed or crashed.
struct InterruptionNotice: RecordingNotice {
    static let identifier = "recording-interrupted"
    /// Under the 60 s kill-test bar, with room for one late tick.
    static let lead: TimeInterval = 45

    private var center: UNUserNotificationCenter { .current() }

    /// Provisional authorization: no prompt, quiet delivery.
    func authorize() async {
        _ = try? await center.requestAuthorization(options: [.alert, .sound, .provisional])
    }

    func arm() {
        let content = UNMutableNotificationContent()
        content.title = "Recording interrupted"
        content.body = "Open YapStack to check for saved audio."
        let trigger = UNTimeIntervalNotificationTrigger(timeInterval: Self.lead, repeats: false)
        center.add(UNNotificationRequest(identifier: Self.identifier, content: content, trigger: trigger))
    }

    func withdraw() {
        center.removePendingNotificationRequests(withIdentifiers: [Self.identifier])
        center.removeDeliveredNotifications(withIdentifiers: [Self.identifier])
    }
}

/// Keeps the notice pending only while the recorder runs. A paused recorder lets iOS suspend
/// the app in the background, and the save ticks stop with it, so a notice left pending would
/// fire for a recording that is only paused.
@MainActor
final class InterruptionWatch {
    private let notice: any RecordingNotice
    private(set) var isWatching = false

    init(notice: any RecordingNotice) {
        self.notice = notice
    }

    /// Recording started or resumed.
    func recorderRunning() {
        isWatching = true
        notice.arm()
    }

    /// A save tick: pushes the notice back while the recorder runs.
    func tick() {
        guard isWatching else { return }
        notice.arm()
    }

    /// Paused, interrupted, stopped or discarded.
    func recorderStopped() {
        isWatching = false
        notice.withdraw()
    }
}
