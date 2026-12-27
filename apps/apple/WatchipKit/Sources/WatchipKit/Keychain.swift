// Sign-in tokens in the keychain, one per server.

#if canImport(Security)
import Foundation
import Security

public struct KeychainTokenStore: TokenStore {
    let service: String

    public init(service: String = "Watchip server token") {
        self.service = service
    }

    private func query(_ serverID: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: serverID,
        ]
    }

    public func token(for serverID: String) -> String? {
        var query = query(serverID)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: AnyObject?
        guard SecItemCopyMatching(query as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    public func setToken(_ token: String?, for serverID: String) {
        SecItemDelete(query(serverID) as CFDictionary)
        guard let token else { return }
        var item = query(serverID)
        item[kSecValueData as String] = Data(token.utf8)
        #if !os(macOS)
        // Readable after the first unlock, so playback can resume in the
        // background; never synced to other devices. (A Mac keeps it in
        // the login keychain, which has no such setting and doesn't sync.)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        #endif
        SecItemAdd(item as CFDictionary, nil)
    }
}
#endif
