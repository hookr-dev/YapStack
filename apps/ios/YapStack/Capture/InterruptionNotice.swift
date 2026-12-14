import UserNotifications

/// A "recording interrupted" notification kept scheduled ahead of now while recording.
/// Every save tick pushes it back, so it only fires if the app stops ticking: killed or crashed.
struct InterruptionNotice {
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
