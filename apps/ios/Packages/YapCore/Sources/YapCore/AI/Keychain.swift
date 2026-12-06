import Foundation
import Security

/// Where provider API keys live. Keys never go in the provider records or any file.
public protocol ProviderKeyStore: Sendable {
    func key(for providerID: String) throws(KeychainError) -> String?
    func setKey(_ key: String, for providerID: String) throws(KeychainError)
    func removeKey(for providerID: String) throws(KeychainError)
}

public struct KeychainError: Error, Equatable, Sendable {
    public let status: OSStatus
}

/// Provider keys in the Keychain, one generic password per provider, named by the provider's
/// device-local id.
///
/// - `ThisDeviceOnly`: a key never leaves this iPhone, in backups or iCloud Keychain.
/// - `AfterFirstUnlock`: readable while the iPhone is locked, so a dictation finishing on the
///   Lock Screen can still be rewritten.
/// - The access group is the App Group, which every target already holds
///   (`com.apple.security.application-groups`), so the keyboard can read the same items once it
///   calls providers itself, with no new entitlement.
public struct ProviderKeychain: ProviderKeyStore {
    public static let service = "dev.yapstack.ai-provider"

    public let accessGroup: String?

    public init(accessGroup: String? = AppGroup.identifier) {
        self.accessGroup = accessGroup
    }

    public func key(for providerID: String) throws(KeychainError) -> String? {
        var query = baseQuery(providerID)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data else { throw KeychainError(status: status) }
        return String(decoding: data, as: UTF8.self)
    }

    public func setKey(_ key: String, for providerID: String) throws(KeychainError) {
        let data = Data(key.utf8)
        let update = SecItemUpdate(
            baseQuery(providerID) as CFDictionary,
            [kSecValueData as String: data] as CFDictionary
        )
        if update == errSecSuccess { return }
        guard update == errSecItemNotFound else { throw KeychainError(status: update) }
        var item = addAttributes(providerID)
        item[kSecValueData as String] = data
        let add = SecItemAdd(item as CFDictionary, nil)
        guard add == errSecSuccess else { throw KeychainError(status: add) }
    }

    public func removeKey(for providerID: String) throws(KeychainError) {
        let status = SecItemDelete(baseQuery(providerID) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw KeychainError(status: status) }
    }

    /// The attributes that find one provider's item.
    func baseQuery(_ providerID: String) -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: providerID,
            kSecUseDataProtectionKeychain as String: true,
        ]
        if let accessGroup { query[kSecAttrAccessGroup as String] = accessGroup }
        return query
    }

    /// The attributes a new item is written with.
    func addAttributes(_ providerID: String) -> [String: Any] {
        var item = baseQuery(providerID)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        item[kSecAttrSynchronizable as String] = false
        return item
    }
}

/// Keys held in memory, for tests and screenshots.
public final class InMemoryKeyStore: ProviderKeyStore, @unchecked Sendable {
    private let lock = NSLock()
    private var keys: [String: String]

    public init(_ keys: [String: String] = [:]) {
        self.keys = keys
    }

    public func key(for providerID: String) throws(KeychainError) -> String? {
        lock.withLock { keys[providerID] }
    }

    public func setKey(_ key: String, for providerID: String) throws(KeychainError) {
        lock.withLock { keys[providerID] = key }
    }

    public func removeKey(for providerID: String) throws(KeychainError) {
        _ = lock.withLock { keys.removeValue(forKey: providerID) }
    }
}
