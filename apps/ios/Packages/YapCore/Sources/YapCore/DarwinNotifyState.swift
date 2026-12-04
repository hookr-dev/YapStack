import Foundation
import notify

/// A 64-bit value shared between processes through a Darwin notification's state, with no file
/// and no wake-up: the writer sets it, readers poll it at their own frame rate.
public final class DarwinNotifyState: @unchecked Sendable {
    private let token: Int32

    public init?(name: String) {
        var token: Int32 = 0
        guard notify_register_check(name, &token) == UInt32(NOTIFY_STATUS_OK) else { return nil }
        self.token = token
    }

    deinit {
        notify_cancel(token)
    }

    public var value: UInt64 {
        get {
            var state: UInt64 = 0
            notify_get_state(token, &state)
            return state
        }
        set {
            notify_set_state(token, newValue)
        }
    }

    /// The value as a fraction in 0...1, stored in thousandths.
    public var unitValue: Double {
        get { Double(min(value, 1_000)) / 1_000 }
        set { value = UInt64((min(max(newValue, 0), 1) * 1_000).rounded()) }
    }
}
