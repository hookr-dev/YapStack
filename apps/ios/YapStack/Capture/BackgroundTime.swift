import UIKit

/// The extra time iOS gives work that's still running when the user leaves the app. A grant
/// holds that time until it ends; when iOS runs out of time first, `expired` runs and the grant
/// ends itself once it returns, or after `expiryAllowance`, whichever is first.
@MainActor
protocol BackgroundTime {
    /// Seconds left before iOS suspends the app; very large while the app is on screen.
    var remaining: TimeInterval { get }
    func begin(_ name: String, expired: @escaping @MainActor () async -> Void) -> any BackgroundTimeGrant
}

@MainActor
protocol BackgroundTimeGrant: AnyObject {
    /// Ends the grant. Ending it again does nothing.
    func end()
}

struct SystemBackgroundTime: BackgroundTime {
    /// How long the expiry handler may wait for its work. iOS allows a few seconds.
    static let expiryAllowance: Duration = .seconds(1)

    var remaining: TimeInterval { UIApplication.shared.backgroundTimeRemaining }

    func begin(_ name: String, expired: @escaping @MainActor () async -> Void) -> any BackgroundTimeGrant {
        let grant = SystemGrant()
        grant.id = UIApplication.shared.beginBackgroundTask(withName: name) { [weak grant] in
            // iOS calls this on the main thread, shortly before it suspends the app.
            MainActor.assumeIsolated {
                // Ending is idempotent, so whichever finishes first ends the grant.
                Task { @MainActor in
                    await expired()
                    grant?.end()
                }
                Task { @MainActor in
                    try? await Task.sleep(for: Self.expiryAllowance)
                    grant?.end()
                }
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
