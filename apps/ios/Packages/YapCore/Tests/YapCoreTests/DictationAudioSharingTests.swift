import Foundation
import Testing
@testable import YapCore

struct DictationAudioSharingTests {
    let id = UUID()
    let now = Date(timeIntervalSince1970: 1_800_000_000)

    @Test func otherAudioStopsOnlyWhileADictationIsKept() {
        let session: [DictationSessionState] = [
            .ready(until: nil),
            .dictating(requestID: id, startedAt: now),
            .paused(requestID: id, elapsed: 3),
            .dictating(requestID: id, startedAt: now),
            .finishing(requestID: id),
            .ready(until: now),
        ]
        #expect(session.map(\.audioSharing) == [
            .mixWithOthers,
            .interruptOthers,
            .interruptOthers,
            .interruptOthers,
            .mixWithOthers,
            .mixWithOthers,
        ])
    }
}
