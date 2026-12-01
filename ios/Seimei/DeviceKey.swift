import CryptoKit
import Foundation
import LocalAuthentication
import Security
import SeimeiKit

/// This iPhone's identity: a P-256 key in the Secure Enclave, which signs only after Face ID when the user chose it.
/// Where there is no Secure Enclave (the Simulator), a plain key stands in, without Face ID.
struct PhoneKey: DeviceKey {
    private enum Held {
        case enclave(SecureEnclave.P256.Signing.PrivateKey)
        case plain(P256.Signing.PrivateKey)
    }

    private let held: Held

    var publicKeyDER: Data {
        switch held {
        case .enclave(let key): return key.publicKey.derRepresentation
        case .plain(let key): return key.publicKey.derRepresentation
        }
    }

    func sign(_ message: Data) throws -> Data {
        switch held {
        case .enclave(let key): return try key.signature(for: message).derRepresentation
        case .plain(let key): return try key.signature(for: message).derRepresentation
        }
    }

    /// Makes a new key in place of any old one and keeps it in the Keychain.
    /// With Face ID, a change to the enrolled faces makes the key unusable, and the iPhone must pair again.
    static func create(faceID: Bool) throws -> PhoneKey {
        delete()
        guard SecureEnclave.isAvailable else {
            let key = P256.Signing.PrivateKey()
            try Keychain.save(key.rawRepresentation)
            return PhoneKey(held: .plain(key))
        }
        let flags: SecAccessControlCreateFlags = faceID ? [.privateKeyUsage, .biometryCurrentSet] : [.privateKeyUsage]
        let when = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        guard let access = SecAccessControlCreateWithFlags(nil, when, flags, nil) else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(errSecParam))
        }
        let key = try SecureEnclave.P256.Signing.PrivateKey(accessControl: access)
        try Keychain.save(key.dataRepresentation)
        return PhoneKey(held: .enclave(key))
    }

    /// The stored key; nil when there is none.
    static func load(brand: String = Brand.defaultName) -> PhoneKey? {
        guard let data = Keychain.load() else { return nil }
        guard SecureEnclave.isAvailable else {
            guard let key = try? P256.Signing.PrivateKey(rawRepresentation: data) else { return nil }
            return PhoneKey(held: .plain(key))
        }
        // A fresh context for each load, so each login asks for Face ID again.
        let context = LAContext()
        context.localizedReason = "Open \(brand)"
        let key = try? SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: data, authenticationContext: context)
        return key.map { PhoneKey(held: .enclave($0)) }
    }

    static func delete() {
        Keychain.delete()
    }
}

/// The key's one Keychain item: this device only, never in a backup.
/// For an enclave key it holds only the enclave's wrapped blob, which no other device can use.
private enum Keychain {
    static var item: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "seimei",
            kSecAttrAccount as String: "device-key",
        ]
    }

    static func save(_ data: Data) throws {
        delete()
        var query = item
        query[kSecValueData as String] = data
        query[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        let status = SecItemAdd(query as CFDictionary, nil)
        if status != errSecSuccess {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
    }

    static func load() -> Data? {
        var query = item
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var found: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess else { return nil }
        return found as? Data
    }

    static func delete() {
        SecItemDelete(item as CFDictionary)
    }
}
