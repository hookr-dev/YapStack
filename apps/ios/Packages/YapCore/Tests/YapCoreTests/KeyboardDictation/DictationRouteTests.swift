import Testing
@testable import YapCore

struct DictationRouteTests {
    let ready = InKeyboardReadiness(
        isEnabled: true, hasFullAccess: true, microphoneGranted: true, recognizerAvailable: true,
        speechAssetInstalled: true, availableMemory: 48 * 1_048_576, isHeldOff: false
    )

    @Test func aWarmSessionWinsEvenWhenTheKeyboardCouldDictate() {
        #expect(DictationRoute.decide(warmSessionReady: true, inKeyboard: ready) == .warmSession)
        #expect(DictationRoute.decide(warmSessionReady: true, inKeyboard: .unknown) == .warmSession)
    }

    @Test func withNoSessionTheKeyboardDictatesWhenEveryGatePasses() {
        #expect(ready.blocker == nil)
        #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: ready) == .inKeyboard)
    }

    @Test func setupGatesOpenTheApp() {
        let gates: [(WritableKeyPath<InKeyboardReadiness, Bool>, InKeyboardReadiness.Blocker)] = [
            (\.isEnabled, .turnedOff),
            (\.hasFullAccess, .noFullAccess),
        ]
        for (gate, blocker) in gates {
            var readiness = ready
            readiness[keyPath: gate] = false
            #expect(readiness.blocker == blocker)
            #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: readiness) == .openApp)
        }
    }

    @Test func speechThatCantRunSaysWhyInsteadOfSwitchingEngines() {
        let gates: [(WritableKeyPath<InKeyboardReadiness, Bool>, InKeyboardReadiness.Blocker, String)] = [
            (\.microphoneGranted, .microphoneNotGranted, "Needs microphone"),
            (\.recognizerAvailable, .recognizerUnavailable, "Speech unavailable"),
            (\.speechAssetInstalled, .speechAssetNotInstalled, "Speech not installed"),
            (\.isHeldOff, .heldOffAfterFailures, "Dictation paused"),
        ]
        for (gate, blocker, reason) in gates {
            var readiness = ready
            readiness[keyPath: gate] = gate == \.isHeldOff
            #expect(readiness.blocker == blocker)
            #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: readiness) == .cannotDictateHere(blocker))
            #expect(blocker.handoffReason?.label == reason)
        }
    }

    @Test func lowMemorySaysWhy() {
        var readiness = ready
        readiness.availableMemory = InKeyboardReadiness.minimumAvailableMemory - 1
        #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: readiness) == .cannotDictateHere(.lowMemory))
        #expect(InKeyboardReadiness.Blocker.lowMemory.handoffReason?.label == "Low memory")
        readiness.availableMemory = InKeyboardReadiness.minimumAvailableMemory
        #expect(readiness.blocker == nil)
    }

    @Test func nothingKnownOpensTheApp() {
        #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: .unknown) == .openApp)
    }

    @Test func theHoldOffSaysItIsTemporary() {
        let reason = InKeyboardReadiness.Blocker.heldOffAfterFailures.handoffReason
        #expect(reason?.headline == "Dictation failed twice, so it's paused for an hour.")
        #expect(reason.map { $0.label.split(separator: " ").count <= 3 } == true)
    }
}
