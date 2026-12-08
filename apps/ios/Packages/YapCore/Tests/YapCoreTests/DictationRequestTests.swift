import Foundation
import Testing
@testable import YapCore

struct DictationRequestTests {
    @Test func roundTripsThroughURL() {
        let request = DictationRequest()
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

struct KeyboardLinkTests {
    @Test func aDictationRequestAndReadyRoundTrip() {
        let request = DictationRequest()
        #expect(KeyboardLink(url: KeyboardLink.dictate(request).url) == .dictate(request))
        #expect(KeyboardLink(url: KeyboardLink.ready(request).url) == .ready(request))
        #expect(KeyboardLink.ready(request).url.absoluteString == "yapstack://ready?id=\(request.id.uuidString)")
    }

    @Test func otherURLsAreNotKeyboardLinks() {
        #expect(KeyboardLink(url: URL(string: "yapstack://")!) == nil)
        #expect(KeyboardLink(url: URL(string: "https://ready")!) == nil)
        #expect(KeyboardLink(url: URL(string: "yapstack://dictate")!) == nil)
        #expect(KeyboardLink(url: URL(string: "yapstack://ready")!) == nil)
    }
}
