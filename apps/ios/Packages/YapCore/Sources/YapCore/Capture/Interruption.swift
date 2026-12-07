import Foundation

public enum PauseReason: Sendable {
    case user
    case interruption
}

/// What an audio-session interruption does to a recording, given why it is paused now. Only a
/// pause the interruption made is undone when it ends; a pause the person chose stays.
public enum InterruptionStep: Equatable, Sendable {
    case pause
    case resume
    case ignore

    /// `began` is nil when the notification carried no type.
    public init(began: Bool?, shouldResume: Bool, pausedBy pause: PauseReason?) {
        switch began {
        case true? where pause == nil: self = .pause
        case false? where shouldResume && pause == .interruption: self = .resume
        default: self = .ignore
        }
    }
}
