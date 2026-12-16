import Foundation

/// A session file the app stopped answering for. A killed app leaves its last `.ready` behind, so
/// once a request goes unanswered the keyboard stops trusting that exact state. It doesn't delete
/// the file: a slow app may still be writing it. Any signal from the app trusts the file again.
public struct UnansweredSession: Equatable, Sendable {
    private var state: DictationSessionState?

    public init() {}

    public mutating func markUnanswered(_ state: DictationSessionState?) {
        self.state = state
    }

    /// The app posted a session change, so it is running.
    public mutating func appAnswered() {
        state = nil
    }

    /// The session as the keyboard should treat it: nil while it is the one the app left unanswered.
    public func live(_ read: DictationSessionState?) -> DictationSessionState? {
        guard let state, read == state else { return read }
        return nil
    }
}
