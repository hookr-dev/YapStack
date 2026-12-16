import Foundation
import Security
import Testing
import YapCore

/// The real Keychain, inside the signed app, with the App Group as the access group: the same
/// items the keyboard will read once it calls providers itself.
@Suite(.serialized)
struct ProviderKeychainTests {
    let keychain = ProviderKeychain()

    @Test func storesReplacesAndRemovesAKeyByProviderID() throws {
        let id = "test-\(UUID().uuidString)"
        defer { try? keychain.removeKey(for: id) }

        #expect(try keychain.key(for: id) == nil)
        try keychain.setKey("sk-first", for: id)
        #expect(try keychain.key(for: id) == "sk-first")
        try keychain.setKey("sk-second", for: id)
        #expect(try keychain.key(for: id) == "sk-second")
        try keychain.removeKey(for: id)
        #expect(try keychain.key(for: id) == nil)
        try keychain.removeKey(for: id)
    }

    @Test func keysAreSeparatePerProvider() throws {
        let a = "test-a-\(UUID().uuidString)"
        let b = "test-b-\(UUID().uuidString)"
        defer {
            try? keychain.removeKey(for: a)
            try? keychain.removeKey(for: b)
        }
        try keychain.setKey("key-a", for: a)
        try keychain.setKey("key-b", for: b)
        try keychain.removeKey(for: a)
        #expect(try keychain.key(for: a) == nil)
        #expect(try keychain.key(for: b) == "key-b")
    }

    @Test func theStoredItemIsThisDeviceOnlyInTheAppGroup() throws {
        let id = "test-\(UUID().uuidString)"
        defer { try? keychain.removeKey(for: id) }
        try keychain.setKey("sk", for: id)

        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: ProviderKeychain.service,
            kSecAttrAccount as String: id,
            kSecReturnAttributes as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        #expect(SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess)
        let attributes = try #require(result as? [String: Any])
        #expect(attributes[kSecAttrAccessible as String] as? String == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        let group = try #require(attributes[kSecAttrAccessGroup as String] as? String)
        #expect(group.hasSuffix(AppGroup.identifier))
    }
}
