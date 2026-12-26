import Foundation

/// The phone's identity: an EC P-256 key whose private half never leaves it.
public protocol DeviceKey {
    /// The public key as SubjectPublicKeyInfo DER.
    var publicKeyDER: Data { get }
    /// An ECDSA SHA-256 signature of the message, in ASN.1 DER.
    func sign(_ message: Data) throws -> Data
}

public enum PairCode {
    /// The code as the server compares it: upper case, letters and digits only.
    public static func normalize(_ typed: String) -> String {
        typed.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }
    }
}

/// Default selectable models and efforts for the built-in harness when the server does not enumerate them.
public let defaultHarnessModels: [String] = ["opus", "sonnet", "haiku", "fable"]
public let defaultHarnessEfforts: [String] = ["low", "medium", "high", "xhigh", "max"]

/// Capabilities reported for one harness in `/api/hello` and `/api/history`.
public struct HarnessCaps: Equatable, Sendable {
    /// Nil when the server omitted `models` (use fallback); empty array means the harness has no selectable models.
    public let models: [String]?
    public let defaultModel: String
    public let effort: Bool
    public let efforts: [String]

    public init(models: [String]?, defaultModel: String = "", effort: Bool, efforts: [String]? = nil) {
        self.models = models
        self.defaultModel = defaultModel
        self.effort = effort
        self.efforts = efforts ?? (effort ? defaultHarnessEfforts : [])
    }
}

/// Parsed `harnesses` object from `/api/hello` or `/api/history` (`harnesses.{default,thread,list}`).
public struct ParsedHarnesses: Equatable, Sendable {
    public let map: [String: HarnessCaps]
    public let defaultHarness: String
    public let threadHarness: String

    public static let empty = ParsedHarnesses(map: [:], defaultHarness: "", threadHarness: "")

    public init(map: [String: HarnessCaps], defaultHarness: String, threadHarness: String? = nil) {
        self.map = map
        self.defaultHarness = defaultHarness
        self.threadHarness = (threadHarness?.isEmpty == false) ? threadHarness! : defaultHarness
    }

    public init(json: [String: Any]) {
        func stringList(_ raw: Any?) -> [String]? {
            guard let arr = raw as? [Any] else { return nil }
            return arr.compactMap { ($0 as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        }
        if let raw = json["harnesses"] as? [String: Any] {
            let listObj = (raw["list"] as? [String: Any]) ?? raw
            let defRaw = jsonStr(raw, "default")
            let def = !defRaw.isEmpty ? defRaw : (!jsonStr(json, "default_harness").isEmpty ? jsonStr(json, "default_harness") : jsonStr(json, "harness"))
            let threadRaw = jsonStr(raw, "thread")
            let thread = threadRaw.isEmpty ? def : threadRaw
            var parsed: [String: HarnessCaps] = [:]
            for (k, val) in listObj {
                guard let obj = val as? [String: Any] else { continue }
                let models = stringList(obj["models"])
                let defaultModel = jsonStr(obj, "default_model")
                let effortsArr = stringList(obj["efforts"])
                let effort: Bool
                if let e = obj["effort"] as? Bool {
                    effort = e
                } else if let effortsArr {
                    effort = !effortsArr.isEmpty
                } else {
                    effort = !k.hasPrefix("acp:")
                }
                parsed[k] = HarnessCaps(
                    models: models,
                    defaultModel: defaultModel,
                    effort: effort,
                    efforts: effortsArr ?? (effort ? defaultHarnessEfforts : [])
                )
            }
            self.map = parsed
            self.defaultHarness = def
            self.threadHarness = thread
            return
        }
        let def = !jsonStr(json, "default_harness").isEmpty ? jsonStr(json, "default_harness") : jsonStr(json, "harness")
        if let top = stringList(json["models"]), !top.isEmpty {
            self.map = ["default": HarnessCaps(models: top, effort: true, efforts: defaultHarnessEfforts)]
        } else {
            self.map = [:]
        }
        self.defaultHarness = def
        self.threadHarness = def
    }

    private func lookup(_ raw: String) -> HarnessCaps? {
        guard !raw.isEmpty else { return nil }
        if let exact = map[raw] { return exact }
        if let prefixed = map["acp:\(raw)"] { return prefixed }
        if raw.hasPrefix("acp:"), let stripped = map[String(raw.dropFirst(4))] { return stripped }
        return nil
    }

    private func entry(harness: String, model: String, fallback: String) -> HarnessCaps? {
        let explicit = !harness.isEmpty ? harness : (model.hasPrefix("acp:") ? model : "")
        if let hit = lookup(explicit) { return hit }
        if !model.isEmpty, let byModel = map.values.first(where: { $0.models?.contains(model) == true }) {
            return byModel
        }
        return lookup(fallback) ?? map["default"] ?? map.values.first
    }

    /// Selectable models for a worker or side thread, preserving its current model if unlisted.
    public func modelsFor(
        harness: String,
        model: String,
        inlineModels: [String] = [],
        thread: Bool = false,
        fallback: String = ""
    ) -> [String] {
        if !inlineModels.isEmpty { return inlineModels }
        let fb = (thread && !threadHarness.isEmpty) ? threadHarness : (!defaultHarness.isEmpty ? defaultHarness : fallback)
        let caps = entry(harness: harness, model: model, fallback: fb)
        var base: [String]
        if let declared = caps?.models {
            if declared.isEmpty { return [] }
            base = declared
        } else {
            base = defaultHarnessModels
        }
        if !model.isEmpty && !model.hasPrefix("acp:") && !base.contains(model) {
            base.insert(model, at: 0)
        }
        return base
    }

    /// Selectable effort levels for a worker or side thread; empty when the harness has no effort control.
    public func effortsFor(harness: String, model: String, thread: Bool = false, fallback: String = "") -> [String] {
        let fb = (thread && !threadHarness.isEmpty) ? threadHarness : (!defaultHarness.isEmpty ? defaultHarness : fallback)
        guard let caps = entry(harness: harness, model: model, fallback: fb) else {
            return defaultHarnessEfforts
        }
        guard caps.effort else { return [] }
        return caps.efforts.isEmpty ? defaultHarnessEfforts : caps.efforts
    }
}

/// One dark or light palette side returned under `theme.custom` by `/api/hello` and `/api/history`.
public struct ServerThemeSide: Equatable, Sendable {
    public let label: String
    public let tokens: [String: String]
    public let tints: [String]

    public init(label: String, tokens: [String: String], tints: [String]) {
        self.label = label
        self.tokens = tokens
        self.tints = tints
    }

    public init?(json: [String: Any]) {
        var tokens: [String: String] = [:]
        for (k, v) in json where k != "label" && k != "tints" {
            if let s = v as? String, !s.isEmpty {
                tokens[k] = s
            }
        }
        guard !tokens.isEmpty else { return nil }
        self.label = jsonStr(json, "label")
        self.tokens = tokens
        self.tints = (json["tints"] as? [String]) ?? []
    }
}

/// Custom theme resolved by the server from `[theme]` in `config.toml`.
public struct ServerCustomTheme: Equatable, Sendable {
    public let name: String
    public let dark: ServerThemeSide
    public let light: ServerThemeSide

    public init(name: String, dark: ServerThemeSide, light: ServerThemeSide) {
        self.name = name
        self.dark = dark
        self.light = light
    }

    public init?(json: [String: Any]) {
        guard let darkObj = json["dark"] as? [String: Any],
              let lightObj = json["light"] as? [String: Any],
              let dark = ServerThemeSide(json: darkObj),
              let light = ServerThemeSide(json: lightObj) else {
            return nil
        }
        let rawName = jsonStr(json, "name")
        self.name = rawName.isEmpty ? "Custom" : rawName
        self.dark = dark
        self.light = light
    }
}

/// Optional `[theme]` defaults and custom palette exposed in `/api/hello`, `/api/auth/me`, and `/api/history`.
public struct ServerThemeConfig: Equatable, Sendable {
    public let preset: String?
    public let mode: String?
    public let accent: String?
    public let seed: String?
    public let custom: ServerCustomTheme?

    public init(
        preset: String? = nil,
        mode: String? = nil,
        accent: String? = nil,
        seed: String? = nil,
        custom: ServerCustomTheme? = nil
    ) {
        self.preset = preset
        self.mode = mode
        self.accent = accent
        self.seed = seed
        self.custom = custom
    }

    public init?(json: [String: Any]) {
        let p = jsonStr(json, "preset")
        let m = jsonStr(json, "mode")
        let a = jsonStr(json, "accent")
        let s = jsonStr(json, "seed")
        let c = (json["custom"] as? [String: Any]).flatMap(ServerCustomTheme.init)
        if p.isEmpty && m.isEmpty && a.isEmpty && s.isEmpty && c == nil { return nil }
        self.preset = p.isEmpty ? nil : p
        self.mode = m.isEmpty ? nil : m
        self.accent = a.isEmpty ? nil : a
        self.seed = s.isEmpty ? nil : s
        self.custom = c
    }
}

/// Public server metadata from `/api/hello` (and echoed on `/api/history`).
public struct HelloInfo: Equatable, Sendable {
    public let brand: String
    public let harnesses: ParsedHarnesses
    public let theme: ServerThemeConfig?

    public init(brand: String = "seimei", harnesses: ParsedHarnesses = .empty, theme: ServerThemeConfig? = nil) {
        self.brand = brand.isEmpty ? "seimei" : brand
        self.harnesses = harnesses
        self.theme = theme
    }

    public init(json: [String: Any]) {
        let rawName = jsonStr(json, "name").trimmingCharacters(in: .whitespacesAndNewlines)
        self.brand = rawName.isEmpty ? "seimei" : rawName
        self.harnesses = ParsedHarnesses(json: json)
        self.theme = (json["theme"] as? [String: Any]).flatMap(ServerThemeConfig.init)
    }
}

/// Pairing and login with the device key, through the server's public device routes.
public struct Pairing {
    public let api: Api

    public init(api: Api) {
        self.api = api
    }

    /// Checks that the address is a seimei server and returns its branding, harnesses, and optional theme config.
    /// Throws ApiError.wrongHost when its config names another origin.
    @discardableResult
    public func hello() async throws -> HelloInfo {
        let answer = try await api.get("api/hello")
        if answer["seimei"] == nil {
            throw ApiError.badAnswer
        }
        return HelloInfo(json: answer)
    }

    /// Trades a pairing code and the key's public half for this device's id.
    public func claim(code: String, name: String, key: any DeviceKey) async throws -> String {
        let body: [String: Any] = [
            "code": PairCode.normalize(code),
            "name": name.trimmingCharacters(in: .whitespacesAndNewlines),
            "public_key": Base64URL.encode(key.publicKeyDER),
        ]
        let answer = try await api.post("api/devices/claim", body)
        guard let device = answer["device"] as? String, !device.isEmpty else { throw ApiError.badAnswer }
        return device
    }

    /// Signs the server's challenge (with Face ID on, the signature asks for it) and returns a 12-hour session token.
    /// It throws ApiError.unpaired once the server forgot the device.
    public func login(device: String, key: any DeviceKey) async throws -> String {
        let nonce: String
        do {
            let answer = try await api.post("api/devices/challenge", ["device": device])
            guard let n = answer["nonce"] as? String else { throw ApiError.badAnswer }
            nonce = n
        } catch ApiError.unauthorized {
            throw ApiError.unpaired
        }
        let signature = try key.sign(Pairing.loginMessage(nonce: nonce))
        let body = ["device": device, "nonce": nonce, "signature": Base64URL.encode(signature)]
        let answer = try await api.post("api/devices/login", body)
        guard let token = answer["token"] as? String, !token.isEmpty else { throw ApiError.badAnswer }
        return token
    }

    /// The bytes the key signs: a fixed line, then the nonce as the server sent it.
    public static func loginMessage(nonce: String) -> Data {
        Data(("seimei device login\n" + nonce).utf8)
    }
}
