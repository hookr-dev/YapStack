import Foundation
import Testing
@testable import YapCore

struct DictationRequestTests {
    @Test func roundTripsThroughURL() {
        let request = DictationRequest(slotID: "casual")
        #expect(DictationRequest(url: request.url) == request)
    }

    @Test func roundTripsWithoutSlot() {
        let request = DictationRequest(slotID: nil)
        #expect(DictationRequest(url: request.url) == request)
    }

    @Test(arguments: [
        "https://dictate?id=8B0E1C2A-5F7D-4C11-9C3E-0A1B2C3D4E5F",
        "yapstack://record?id=8B0E1C2A-5F7D-4C11-9C3E-0A1B2C3D4E5F",
        "yapstack://dictate?id=not-a-uuid",
        "yapstack://dictate",
    ])
    func rejectsForeignOrMalformedURLs(_ string: String) {
        #expect(DictationRequest(url: URL(string: string)!) == nil)
    }
}
