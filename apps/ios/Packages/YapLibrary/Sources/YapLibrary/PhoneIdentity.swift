import Foundation
import Security

/// An id for this iPhone, by which a synced library restored on another phone is told apart from
/// the original (docs/SYNC_SPEC.md §6.1).
///
/// - `ThisDeviceOnly`: a backup restored on another phone doesn't bring it.
/// - `AfterFirstUnlock`: readable whenever the library itself is, also while the iPhone is locked.
/// - No access group, so it goes in the app's own and the keyboard can't read it.
public struct PhoneIdentity: Sendable {
    let service: String
    let accessGroup: String?

    public init(service: String = "dev.yapstack.phone-id", accessGroup: String? = nil) {
        self.service = service
        self.accessGroup = accessGroup
    }

    /// The id, made the first time. Nil when the Keychain can't be read or written: never a new
    /// id then, or the library would take this iPhone for another one.
    public func id() -> String? {
        switch read() {
        case .found(let id): return id
        case .unreadable: return nil
        case .missing: break
        }
        var item = query
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        item[kSecAttrSynchronizable as String] = false
        item[kSecValueData as String] = Data(UUID().uuidString.utf8)
        let status = SecItemAdd(item as CFDictionary, nil)
        // Read back, so that two callers at once agree on the one that was saved.
        guard status == errSecSuccess || status == errSecDuplicateItem, case .found(let id) = read() else { return nil }
        return id
    }

    private enum Stored {
        case found(String), missing, unreadable
    }

    private var query: [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: "id",
        ]
        if let accessGroup { query[kSecAttrAccessGroup as String] = accessGroup }
        return query
    }

    private func read() -> Stored {
        var query = query
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return .missing }
        guard status == errSecSuccess, let data = result as? Data, let id = String(data: data, encoding: .utf8), !id.isEmpty
        else { return .unreadable }
        return .found(id)
    }
}
