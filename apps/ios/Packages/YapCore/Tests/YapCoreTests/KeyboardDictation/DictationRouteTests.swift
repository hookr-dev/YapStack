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

    @Test func eachClosedGateOpensTheApp() {
        let gates: [(WritableKeyPath<InKeyboardReadiness, Bool>, InKeyboardReadiness.Blocker)] = [
            (\.isEnabled, .turnedOff),
            (\.hasFullAccess, .noFullAccess),
            (\.microphoneGranted, .microphoneNotGranted),
            (\.recognizerAvailable, .recognizerUnavailable),
            (\.speechAssetInstalled, .speechAssetNotInstalled),
        ]
        for (gate, blocker) in gates {
            var readiness = ready
            readiness[keyPath: gate] = false
            #expect(readiness.blocker == blocker)
            #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: readiness) == .openApp)
        }
    }

    @Test func lowMemoryOpensTheApp() {
        var readiness = ready
        readiness.availableMemory = InKeyboardReadiness.minimumAvailableMemory - 1
        #expect(readiness.blocker == .lowMemory)
        #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: readiness) == .openApp)
        readiness.availableMemory = InKeyboardReadiness.minimumAvailableMemory
        #expect(readiness.blocker == nil)
    }

    @Test func aHoldOffOpensTheApp() {
        var readiness = ready
        readiness.isHeldOff = true
        #expect(readiness.blocker == .heldOffAfterFailures)
        #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: readiness) == .openApp)
    }

    @Test func nothingKnownOpensTheApp() {
        #expect(DictationRoute.decide(warmSessionReady: false, inKeyboard: .unknown) == .openApp)
    }
}
