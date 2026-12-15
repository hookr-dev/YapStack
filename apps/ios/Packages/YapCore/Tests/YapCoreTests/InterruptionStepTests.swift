import Testing
@testable import YapCore

struct InterruptionStepTests {
    @Test func anInterruptionPausesOnlyARunningRecording() {
        #expect(InterruptionStep(began: true, shouldResume: false, pausedBy: nil) == .pause)
        #expect(InterruptionStep(began: true, shouldResume: false, pausedBy: .user) == .ignore)
        #expect(InterruptionStep(began: true, shouldResume: false, pausedBy: .interruption) == .ignore)
    }

    @Test func itsEndResumesOnlyThePauseItMadeWhenAskedTo() {
        #expect(InterruptionStep(began: false, shouldResume: true, pausedBy: .interruption) == .resume)
        #expect(InterruptionStep(began: false, shouldResume: false, pausedBy: .interruption) == .ignore)
        #expect(InterruptionStep(began: false, shouldResume: true, pausedBy: .user) == .ignore)
        #expect(InterruptionStep(began: false, shouldResume: true, pausedBy: nil) == .ignore)
    }

    @Test func aNotificationWithoutATypeChangesNothing() {
        #expect(InterruptionStep(began: nil, shouldResume: true, pausedBy: .interruption) == .ignore)
    }
}
