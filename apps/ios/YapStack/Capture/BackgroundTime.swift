import UIKit

/// The extra time iOS gives work that's still running when the user leaves the app. A grant
/// holds that time until it ends; when iOS runs out of time first, `expired` runs and the grant
/// ends itself.
@MainActor
protocol BackgroundTime {
    func begin(_ name: String, expired: @escaping @MainActor () -> Void) -> any BackgroundTimeGrant
}

@MainActor
protocol BackgroundTimeGrant: AnyObject {
    /// Ends the grant. Ending it again does nothing.
    func end()
}

struct SystemBackgroundTime: BackgroundTime {
    func begin(_ name: String, expired: @escaping @MainActor () -> Void) -> any BackgroundTimeGrant {
        let grant = SystemGrant()
        grant.id = UIApplication.shared.beginBackgroundTask(withName: name) { [weak grant] in
            // iOS calls this on the main thread, shortly before it suspends the app.
            MainActor.assumeIsolated {
                expired()
                grant?.end()
            }
        }
        return grant
    }

    private final class SystemGrant: BackgroundTimeGrant {
        var id = UIBackgroundTaskIdentifier.invalid

        func end() {
            guard id != .invalid else { return }
            UIApplication.shared.endBackgroundTask(id)
            id = .invalid
        }
    }
}
