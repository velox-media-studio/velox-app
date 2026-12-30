#if canImport(Security)
import Foundation
import Security
@preconcurrency import VeloxCoreBindings

/// Source passwords in the keychain of this device. They are not synced and
/// can be read after the first unlock.
///
/// On a Mac the data protection keychain is used first. The system refuses it
/// to an unsigned build, which then uses the login keychain instead. Errors
/// never carry the password.
nonisolated final class KeychainSecretStore: FfiSecretStore, Sendable {
    private let service: String
    private let keychains: [Keychain]

    enum Keychain: Sendable {
        case dataProtection
        case login
    }

    static var defaultKeychains: [Keychain] {
        #if os(macOS)
        [.dataProtection, .login]
        #else
        [.dataProtection]
        #endif
    }

    init(
        service: String = (Bundle.main.bundleIdentifier ?? "velox") + ".sources",
        keychains: [Keychain] = KeychainSecretStore.defaultKeychains
    ) {
        self.service = service
        self.keychains = keychains
    }

    func load(reference: String) throws -> String? {
        for keychain in keychains {
            var query = query(keychain, account: reference)
            query[kSecReturnData] = true
            query[kSecMatchLimit] = kSecMatchLimitOne
            var result: CFTypeRef?
            let status = SecItemCopyMatching(query as CFDictionary, &result)
            switch status {
            case errSecSuccess:
                guard let data = result as? Data, let secret = String(data: data, encoding: .utf8) else {
                    throw FfiSecretStoreError.Failed
                }
                return secret
            case errSecItemNotFound:
                continue
            case errSecMissingEntitlement where keychain != keychains.last:
                continue
            default:
                throw Self.error(status)
            }
        }
        return nil
    }

    func save(reference: String, secret: String) throws {
        for keychain in keychains {
            let status = store(Data(secret.utf8), account: reference, in: keychain)
            if status == errSecSuccess { return }
            if status == errSecMissingEntitlement, keychain != keychains.last { continue }
            throw Self.error(status)
        }
    }

    func delete(reference: String) throws {
        for keychain in keychains {
            let status = SecItemDelete(query(keychain, account: reference) as CFDictionary)
            switch status {
            case errSecSuccess, errSecItemNotFound:
                continue
            case errSecMissingEntitlement where keychain != keychains.last:
                continue
            default:
                throw Self.error(status)
            }
        }
    }

    func list() throws -> [String] {
        var references: Set<String> = []
        for keychain in keychains {
            var query = query(keychain, account: nil)
            query[kSecReturnAttributes] = true
            query[kSecMatchLimit] = kSecMatchLimitAll
            var result: CFTypeRef?
            let status = SecItemCopyMatching(query as CFDictionary, &result)
            switch status {
            case errSecSuccess:
                let items = result as? [[String: Any]] ?? []
                references.formUnion(items.compactMap { $0[kSecAttrAccount as String] as? String })
            case errSecItemNotFound:
                continue
            case errSecMissingEntitlement where keychain != keychains.last:
                continue
            default:
                throw Self.error(status)
            }
        }
        return Array(references)
    }

    static func error(_ status: OSStatus) -> FfiSecretStoreError {
        switch status {
        case errSecInteractionNotAllowed:
            .Locked
        case errSecMissingEntitlement, errSecNotAvailable, errSecAuthFailed, errSecUserCanceled,
             errSecNoSuchKeychain, errSecInteractionRequired:
            .Unavailable
        default:
            .Failed
        }
    }

    private func store(_ data: Data, account: String, in keychain: Keychain) -> OSStatus {
        var attributes = query(keychain, account: account)
        attributes[kSecValueData] = data
        if keychain == .dataProtection {
            attributes[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        }
        let status = SecItemAdd(attributes as CFDictionary, nil)
        guard status == errSecDuplicateItem else { return status }
        var changes: [CFString: Any] = [kSecValueData: data]
        if keychain == .dataProtection {
            changes[kSecAttrAccessible] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        }
        return SecItemUpdate(query(keychain, account: account) as CFDictionary, changes as CFDictionary)
    }

    private func query(_ keychain: Keychain, account: String?) -> [CFString: Any] {
        var query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
        ]
        if let account {
            query[kSecAttrAccount] = account
        }
        if keychain == .dataProtection {
            query[kSecUseDataProtectionKeychain] = true
            query[kSecAttrSynchronizable] = false
        }
        return query
    }
}
#endif
