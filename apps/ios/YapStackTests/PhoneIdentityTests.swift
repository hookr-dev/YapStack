import Foundation
import Security
import Testing
import YapCore
import YapLibrary

/// The real Keychain, inside the signed app.
struct PhoneIdentityTests {
    let service = "test-\(UUID().uuidString)"

    func remove() {
        SecItemDelete([kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service] as CFDictionary)
    }

    @Test func theIDIsMadeOnceAndStaysOnThisIPhoneInTheAppsOwnGroup() throws {
        defer { remove() }
        let id = try #require(PhoneIdentity(service: service).id())
        #expect(PhoneIdentity(service: service).id() == id)

        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecReturnAttributes as String: true,
        ]
        var result: AnyObject?
        #expect(SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess)
        let attributes = try #require(result as? [String: Any])
        #expect(attributes[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        let group = try #require(attributes[kSecAttrAccessGroup as String] as? String)
        #expect(!group.hasSuffix(AppGroup.identifier))
    }

    /// A group the app has no right to stands for any Keychain error.
    @Test func aKeychainThatCannotBeReadGivesNoID() {
        defer { remove() }
        #expect(PhoneIdentity(service: service, accessGroup: "not.this.app").id() == nil)
        #expect(PhoneIdentity(service: service).id() != nil)
    }
}
