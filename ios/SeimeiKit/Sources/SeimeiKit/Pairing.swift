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

/// Canonical harness id: legacy `acp:<name>` values normalize to `<name>`.
public func canonicalHarnessId(_ raw: String) -> String {
    HarnessRegistry.canonicalId(raw)
}

/// Capabilities reported for one harness by the v1.0 HarnessRegistry.
public struct HarnessCapabilities: Equatable, Sendable {
    public let effort, steer, compact, usage, account, resume: Bool

    public init(
        effort: Bool = false, steer: Bool = true, compact: Bool = false,
        usage: Bool = true, account: Bool = false, resume: Bool = true
    ) {
        self.effort = effort
        self.steer = steer
        self.compact = compact
        self.usage = usage
        self.account = account
        self.resume = resume
    }
}

/// One harness entry from `harnesses.items` (preferred) or `harnesses.list`.
public struct HarnessItem: Identifiable, Equatable, Sendable {
    public let id, label, defaultModel, defaultEffort: String
    public let models: [String]?
    public let effort: Bool
    public let efforts: [String]
    public let capabilities: HarnessCapabilities

    public init(
        id: String = "", label: String? = nil, models: [String]? = nil, defaultModel: String = "",
        effort: Bool = false, efforts: [String]? = nil, defaultEffort: String = "",
        capabilities: HarnessCapabilities? = nil
    ) {
        self.id = id
        let trimmedLabel = (label ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        self.label = trimmedLabel.isEmpty ? id : trimmedLabel
        self.models = models
        self.defaultModel = defaultModel
        let caps = capabilities ?? HarnessCapabilities(effort: effort)
        self.effort = caps.effort
        self.efforts = efforts ?? (caps.effort ? defaultHarnessEfforts : [])
        self.defaultEffort = defaultEffort
        self.capabilities = caps
    }
}

public typealias HarnessCaps = HarnessItem

/// Parsed `harnesses` object from `/api/hello`, `/api/state`, or `/api/history`.
/// Prefers the ordered v1.0 `items` array and falls back to the legacy `list` array or map.
public struct HarnessRegistry: Equatable, Sendable {
    public let items: [HarnessItem]
    public let map: [String: HarnessItem]
    public let defaultHarness: String
    public let threadHarness: String

    public static let empty = HarnessRegistry(items: [], defaultHarness: "", threadHarness: "")

    public init(items: [HarnessItem], defaultHarness: String, threadHarness: String? = nil) {
        self.items = items
        var built: [String: HarnessItem] = [:]
        for item in items { built[item.id] = item }
        self.map = built
        let def = Self.canonicalId(defaultHarness)
        self.defaultHarness = def.isEmpty ? (items.first?.id ?? "") : def
        let thread = Self.canonicalId(threadHarness ?? "")
        self.threadHarness = thread.isEmpty ? self.defaultHarness : thread
    }

    public init(map: [String: HarnessCaps], defaultHarness: String, threadHarness: String? = nil) {
        let items = map.map { key, value -> HarnessItem in
            let id = Self.canonicalId(key)
            guard value.id != id else { return value }
            return HarnessItem(
                id: id, label: value.label, models: value.models, defaultModel: value.defaultModel,
                effort: value.effort, efforts: value.efforts, defaultEffort: value.defaultEffort,
                capabilities: value.capabilities
            )
        }.sorted { $0.id < $1.id }
        self.init(items: items, defaultHarness: defaultHarness, threadHarness: threadHarness)
    }

    public static func canonicalId(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.count >= 4 && trimmed.prefix(4).lowercased() == "acp:" {
            return String(trimmed.dropFirst(4)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return trimmed
    }

    private static func stringList(_ raw: Any?) -> [String]? {
        guard let arr = raw as? [Any] else { return nil }
        return arr.compactMap { ($0 as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
    }

    private static func parseItem(_ key: String, _ obj: [String: Any]) -> HarnessItem? {
        let rawId = jsonStr(obj, "id")
        let id = canonicalId(rawId.isEmpty ? key : rawId)
        guard !id.isEmpty else { return nil }
        let label = jsonStr(obj, "label")
        let models = stringList(obj["models"])
        let defaultModel = jsonStr(obj, "default_model").isEmpty ? jsonStr(obj, "model") : jsonStr(obj, "default_model")
        let efforts = stringList(obj["efforts"])
        let defaultEffort = jsonStr(obj, "default_effort")
        let cap = obj["capabilities"] as? [String: Any] ?? [:]
        let topEffort = obj["effort"] as? Bool
        let effort = (cap["effort"] as? Bool) ?? topEffort ?? !(efforts ?? []).isEmpty
        let capabilities = HarnessCapabilities(
            effort: effort,
            steer: (cap["steer"] as? Bool) ?? (obj["steer"] as? Bool) ?? true,
            compact: (cap["compact"] as? Bool) ?? (obj["compact"] as? Bool) ?? false,
            usage: (cap["usage"] as? Bool) ?? (obj["usage"] as? Bool) ?? true,
            account: (cap["account"] as? Bool) ?? (cap["accounts"] as? Bool) ?? (obj["account"] as? Bool) ?? false,
            resume: (cap["resume"] as? Bool) ?? (obj["resume"] as? Bool) ?? true
        )
        return HarnessItem(
            id: id, label: label, models: models, defaultModel: defaultModel,
            effort: effort, efforts: efforts, defaultEffort: defaultEffort, capabilities: capabilities
        )
    }

    public init(json: [String: Any]) {
        let raw = json["harnesses"] as? [String: Any] ?? [:]
        let defRaw = !jsonStr(raw, "default").isEmpty ? jsonStr(raw, "default") : jsonStr(json, "default_harness")
        let def = Self.canonicalId(defRaw.isEmpty ? jsonStr(json, "harness") : defRaw)
        let threadRaw = Self.canonicalId(jsonStr(raw, "thread"))
        var parsed: [HarnessItem] = []
        if let arr = raw["items"] as? [[String: Any]] {
            parsed = arr.compactMap { Self.parseItem("", $0) }
        } else if let rawList = raw["list"] {
            if let arr = rawList as? [[String: Any]] {
                parsed = arr.compactMap { Self.parseItem("", $0) }
            } else if let dict = rawList as? [String: Any] {
                parsed = dict.keys.sorted().compactMap { key in
                    (dict[key] as? [String: Any]).flatMap { Self.parseItem(key, $0) }
                }
            }
        }
        if parsed.isEmpty && json["harnesses"] == nil,
           let top = Self.stringList(json["models"]), !top.isEmpty {
            let id = def.isEmpty ? "claude" : def
            parsed = [HarnessItem(
                id: id, models: top, defaultModel: "", effort: true, efforts: defaultHarnessEfforts,
                defaultEffort: "", capabilities: HarnessCapabilities(effort: true)
            )]
        }
        var ordered: [HarnessItem] = []
        for item in parsed {
            ordered.removeAll { $0.id == item.id }
            ordered.append(item)
        }
        let resolvedDefault = def.isEmpty ? (ordered.first?.id ?? "") : def
        self.init(
            items: ordered, defaultHarness: resolvedDefault,
            threadHarness: threadRaw.isEmpty ? resolvedDefault : threadRaw
        )
    }

    private func lookup(_ raw: String) -> HarnessItem? {
        let id = Self.canonicalId(raw)
        guard !id.isEmpty else { return nil }
        if let hit = map[id] { return hit }
        if id == "builtin", let hit = map[defaultHarness] ?? items.first { return hit }
        if id == "default", let hit = map[defaultHarness] ?? items.first { return hit }
        return nil
    }

    /// Looks up one harness by canonical id (or the legacy default aliases).
    public func item(for raw: String) -> HarnessItem? {
        lookup(raw)
    }

    private func entry(harness: String, model: String, fallback: String) -> HarnessItem? {
        if let hit = lookup(harness) { return hit }
        let modelId = Self.canonicalId(model)
        if !modelId.isEmpty, let hit = map[modelId] { return hit }
        if !model.isEmpty, let byModel = items.first(where: { $0.models?.contains(model) == true }) {
            return byModel
        }
        if let hit = lookup(fallback) { return hit }
        if let hit = lookup(defaultHarness) { return hit }
        return items.first ?? map["default"]
    }

    /// Display label for a harness id, canonicalizing legacy `acp:` prefixes.
    public func label(for raw: String) -> String {
        if let hit = lookup(raw) { return hit.label }
        let id = Self.canonicalId(raw)
        return id.isEmpty ? defaultHarness : id
    }

    /// Selectable models for a worker or side thread, preserving its current model if unlisted.
    public func modelsFor(
        harness: String, model: String, inlineModels: [String] = [],
        thread: Bool = false, fallback: String = ""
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
        let id = Self.canonicalId(harness)
        if !model.isEmpty && model != id && !base.contains(model) {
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
        guard caps.capabilities.effort else { return [] }
        return caps.efforts.isEmpty ? defaultHarnessEfforts : caps.efforts
    }
}

/// Backwards-compatible name used by existing call sites.
public typealias ParsedHarnesses = HarnessRegistry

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
