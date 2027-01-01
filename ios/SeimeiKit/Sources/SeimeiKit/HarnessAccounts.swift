import Foundation

/// One account option returned by `GET /api/harnesses/{id}/accounts`.
public struct HarnessAccount: Identifiable, Equatable, Sendable, Decodable {
    public let id, label: String

    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let rawId = c.str("id")
        id = rawId
        let rawLabel = c.str("label")
        label = rawLabel.isEmpty ? rawId : rawLabel
        guard !id.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "empty id")) }
    }

    public static func list(from raw: Any?) -> [HarnessAccount] {
        let rows = (raw as? [String: Any])?["accounts"] as? [[String: Any]] ?? (raw as? [[String: Any]]) ?? []
        return rows.compactMap { row in
            let id = jsonStr(row, "id").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !id.isEmpty else { return nil }
            let label = jsonStr(row, "label").trimmingCharacters(in: .whitespacesAndNewlines)
            return HarnessAccount(id: id, label: label.isEmpty ? id : label)
        }
    }
}

extension Api {
    /// Path of the v1.0 harness account cascade endpoint, keyed by canonical harness id.
    public static func harnessAccountsPath(_ harness: String) -> String {
        "api/harnesses/\(Api.escape(canonicalHarnessId(harness)))/accounts"
    }

    /// Fetches the account pool for a harness (`{"accounts": [{"id", "label"}]}`).
    public func harnessAccounts(id harness: String) async throws -> [HarnessAccount] {
        HarnessAccount.list(from: try await get(Api.harnessAccountsPath(harness)))
    }
}

/// Labels for a harness picker whose ids may come from usage snapshots rather than the registry.
public struct HarnessOption: Identifiable, Equatable, Sendable {
    public let id, label: String

    public init(id: String, label: String = "") {
        self.id = canonicalHarnessId(id)
        let cleaned = label.trimmingCharacters(in: .whitespacesAndNewlines)
        self.label = cleaned.isEmpty ? self.id : cleaned
    }
}

/// Controls which cascade sections a harness picker renders for its surface.
public struct HarnessCascadeOptions: OptionSet, Equatable, Sendable {
    public let rawValue: Int

    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let models = HarnessCascadeOptions(rawValue: 1 << 0)
    public static let efforts = HarnessCascadeOptions(rawValue: 1 << 1)
    public static let accounts = HarnessCascadeOptions(rawValue: 1 << 2)
    public static let all: HarnessCascadeOptions = [.models, .efforts, .accounts]
}

/// The clean spawn/tune selection produced by the harness picker cascade.
public struct HarnessSelection: Equatable, Sendable {
    public let harness, model, effort, account: String

    public init(harness: String, model: String = "", effort: String = "", account: String = "auto") {
        self.harness = canonicalHarnessId(harness)
        self.model = model
        self.effort = effort
        self.account = account
    }
}

/// Value model for the live `Harness -> Model -> Effort -> Account` cascade.
public struct HarnessPickerState: Equatable, Sendable {
    public let harnesses: [HarnessItem]
    public let options: [HarnessOption]
    public let defaultHarness: String
    public private(set) var selectedId: String
    public var model: String
    public var effort: String
    public var account: String

    public init(
        registry: HarnessRegistry,
        options rawOptions: [HarnessOption] = [],
        selected: String = "",
        model: String = "",
        effort: String = "",
        account: String = "auto",
        preserveExisting: Bool = false
    ) {
        var list: [HarnessItem] = []
        if rawOptions.isEmpty {
            list = registry.items
        } else {
            var seen = Set<String>()
            for opt in rawOptions {
                let id = canonicalHarnessId(opt.id)
                guard !id.isEmpty, seen.insert(id).inserted else { continue }
                if let base = registry.item(for: id) {
                    let label = opt.label == id ? base.label : opt.label
                    list.append(label == base.label ? base : HarnessItem(
                        id: base.id, label: label, models: base.models, defaultModel: base.defaultModel,
                        effort: base.effort, efforts: base.efforts, defaultEffort: base.defaultEffort,
                        capabilities: base.capabilities
                    ))
                } else {
                    list.append(HarnessItem(
                        id: id, label: opt.label, models: nil, defaultModel: "",
                        effort: false, efforts: [], defaultEffort: "",
                        capabilities: HarnessCapabilities(effort: false)
                    ))
                }
            }
        }
        if list.isEmpty {
            let id = canonicalHarnessId(selected)
            let registryDefault = canonicalHarnessId(registry.defaultHarness)
            let fallbackId = id.isEmpty ? (registryDefault.isEmpty ? (registry.items.first?.id ?? "") : registryDefault) : id
            if !fallbackId.isEmpty {
                list = [HarnessItem(
                    id: fallbackId, label: fallbackId, models: defaultHarnessModels, defaultModel: defaultHarnessModels.first ?? "",
                    effort: true, efforts: defaultHarnessEfforts, defaultEffort: "",
                    capabilities: HarnessCapabilities(effort: true)
                )]
            }
        }
        self.harnesses = list
        self.options = list.map { HarnessOption(id: $0.id, label: $0.label) }
        let registryDefault = canonicalHarnessId(registry.defaultHarness)
        let defaultId = list.contains { $0.id == registryDefault } ? registryDefault : (list.first?.id ?? "")
        self.defaultHarness = defaultId
        let wanted = canonicalHarnessId(selected)
        if list.contains(where: { $0.id == wanted }) {
            selectedId = wanted
        } else if list.contains(where: { $0.id == defaultId }) {
            selectedId = defaultId
        } else {
            selectedId = list.first?.id ?? ""
        }
        self.model = ""
        self.effort = ""
        self.account = "auto"
        normalize(seedModel: model, seedEffort: effort, seedAccount: account, preserveExisting: preserveExisting)
    }

    public var item: HarnessItem? {
        harnesses.first { $0.id == selectedId }
    }

    public var selectedLabel: String { item?.label ?? selectedId }

    /// Selectable models from `harnesses.items`; empty means the Model section is omitted.
    public var models: [String] { item?.models ?? [] }

    /// Selectable efforts; empty when `capabilities.effort` is false so Effort is omitted.
    public var efforts: [String] {
        guard let item, item.capabilities.effort else { return [] }
        return item.efforts.isEmpty ? defaultHarnessEfforts : item.efforts
    }

    public var supportsAccount: Bool { item?.capabilities.account == true }

    public var accountPath: String? { supportsAccount ? Api.harnessAccountsPath(selectedId) : nil }

    public var usesSegmentedControl: Bool { harnesses.count <= 3 }

    public var selection: HarnessSelection {
        HarnessSelection(harness: selectedId, model: model, effort: effort, account: supportsAccount ? account : "")
    }

    public mutating func select(harness raw: String) {
        let id = canonicalHarnessId(raw)
        guard let hit = harnesses.first(where: { $0.id == id }) else { return }
        selectedId = hit.id
        model = ""
        effort = ""
        account = "auto"
        normalize(seedModel: "", seedEffort: "", seedAccount: "auto", preserveExisting: false)
    }

    public mutating func selectModel(_ next: String) {
        guard models.contains(next) else { return }
        model = next
    }

    public mutating func selectEffort(_ next: String) {
        guard efforts.contains(next) else { return }
        effort = next
    }

    public mutating func selectAccount(_ next: String) {
        guard supportsAccount else { return }
        account = next.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "auto" : next
    }

    /// Spawn payload for `POST /api/threads/{id}/shikigami` with a canonical harness id.
    public func spawnBody(
        name: String, cwd: String, task: String,
        parentId: String = "", threadId: String = "", project: String = "", role: String = ""
    ) -> [String: Any] {
        var body: [String: Any] = ["name": name, "cwd": cwd, "task": task]
        if !selectedId.isEmpty { body["harness"] = selectedId }
        if !model.isEmpty { body["model"] = model }
        if !effort.isEmpty { body["effort"] = effort }
        if supportsAccount { body["account"] = account.isEmpty ? "auto" : account }
        if !parentId.isEmpty { body["parent_id"] = parentId }
        if !threadId.isEmpty { body["thread_id"] = threadId }
        if !project.isEmpty { body["project"] = project }
        if !role.isEmpty { body["role"] = role }
        return body
    }

    private mutating func normalize(seedModel: String, seedEffort: String, seedAccount: String, preserveExisting: Bool) {
        let modelList = models
        if preserveExisting && !seedModel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            model = seedModel
        } else if modelList.contains(seedModel) {
            model = seedModel
        } else {
            let defModel = item?.defaultModel ?? ""
            model = modelList.contains(defModel) ? defModel : (modelList.first ?? "")
        }
        let effortList = efforts
        if preserveExisting {
            effort = seedEffort
        } else if effortList.contains(seedEffort) {
            effort = seedEffort
        } else {
            let defEffort = item?.defaultEffort ?? ""
            effort = effortList.contains(defEffort) ? defEffort : (effortList.first ?? "")
        }
        if supportsAccount {
            let trimmed = seedAccount.trimmingCharacters(in: .whitespacesAndNewlines)
            account = trimmed.isEmpty ? "auto" : trimmed
        } else {
            account = "auto"
        }
    }
}

/// Two-letter monogram for harness cards.
public func harnessMonogram(_ label: String) -> String {
    let clean = canonicalHarnessId(label).filter { $0.isLetter || $0.isNumber || $0 == " " || $0 == "." || $0 == "_" || $0 == "-" }
    let words = clean.split(whereSeparator: { $0 == " " || $0 == "." || $0 == "_" || $0 == "-" }).map(String.init)
    if words.count > 1 {
        return String(words.prefix(2).compactMap { $0.first }).uppercased()
    }
    let short = String(clean.prefix(2)).uppercased()
    return short.isEmpty ? "?" : short
}

/// Short label for effort chips.
public func harnessEffortLabel(_ value: String) -> String {
    switch value {
    case "medium": return "Med"
    case "xhigh": return "XHigh"
    default: return value.isEmpty ? "" : String(value.prefix(1)).uppercased() + value.dropFirst()
    }
}
