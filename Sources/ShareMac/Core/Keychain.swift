import Foundation
import Security

/// Secrets in the login keychain, stored as generic passwords of this app.
enum Keychain {
    private static let service = "app.sharemac.ShareMac"

    static func string(for account: String) -> String? {
        let query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: account,
            kSecReturnData: true, kSecMatchLimit: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// Stores `value`, or removes the entry when `value` is empty. False when the keychain refused.
    @discardableResult
    static func set(_ value: String, for account: String) -> Bool {
        let entry: [CFString: Any] = [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: account]
        if value.isEmpty {
            let status = SecItemDelete(entry as CFDictionary)
            return status == errSecSuccess || status == errSecItemNotFound
        }
        let data = Data(value.utf8)
        var status = SecItemUpdate(entry as CFDictionary, [kSecValueData: data] as CFDictionary)
        if status == errSecItemNotFound {
            status = SecItemAdd(entry.merging([kSecValueData: data]) { $1 } as CFDictionary, nil)
        }
        if status != errSecSuccess { NSLog("ShareMac: keychain write failed (\(status))") }
        return status == errSecSuccess
    }
}
