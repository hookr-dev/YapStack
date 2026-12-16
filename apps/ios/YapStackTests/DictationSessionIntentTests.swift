import Testing
@testable import YapStack

/// Records what the intent asked for and answers from a script, in place of the router.
@MainActor
private final class FakeCommands: CaptureCommandHandling {
    var answers: [DictationSessionHold]
    private(set) var requests: [(isHeld: Bool, canAskForPermission: Bool)] = []

    init(answers: [DictationSessionHold]) {
        self.answers = answers
    }

    func setDictationSessionHeld(_ isHeld: Bool, canAskForPermission: Bool) async -> DictationSessionHold {
        requests.append((isHeld, canAskForPermission))
        return answers.removeFirst()
    }

    func togglePause() {}
    func endDictationSession() {}
    func setMeetingRecording(_ isOn: Bool) async {}
    func startVoiceNote() async {}
}

@MainActor
@Suite(.serialized)
struct DictationSessionIntentTests {
    private func run(_ value: Bool, answers: [DictationSessionHold]) async throws -> FakeCommands {
        let fake = FakeCommands(answers: answers)
        let previous = CaptureCommands.handler
        CaptureCommands.handler = fake
        defer { CaptureCommands.handler = previous }
        _ = try await SetDictationSessionIntent(value: value).perform()
        return fake
    }

    @Test func turningOnArmsTheSessionFromTheBackground() async throws {
        let fake = try await run(true, answers: [.held])
        #expect(fake.requests.count == 1)
        #expect(fake.requests.first?.isHeld == true)
        #expect(fake.requests.first?.canAskForPermission == false)
    }

    @Test func turningOffEndsTheSession() async throws {
        let fake = try await run(false, answers: [.released])
        #expect(fake.requests.map(\.isHeld) == [false])
    }

    @Test func aRecordingInProgressIsRefusedWithAReason() async throws {
        await #expect(throws: DictationSessionIntentError.recording) {
            _ = try await run(true, answers: [.recording])
        }
    }

    @Test func anUnavailableMicrophoneIsReported() async throws {
        await #expect(throws: DictationSessionIntentError.microphoneUnavailable) {
            _ = try await run(true, answers: [.microphoneUnavailable])
        }
    }
}
