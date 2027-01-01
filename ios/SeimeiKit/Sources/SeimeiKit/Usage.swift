import Foundation

/// Humanizes a raw quota window key when a server does not supply a preformatted `label`.
public func humanizeWindowKey(_ key: String) -> String {
    switch key {
    case "five_hour": return "5-hour"
    case "seven_day": return "Weekly"
    case "seven_day_opus": return "Weekly Opus"
    case "seven_day_sonnet": return "Weekly Sonnet"
    default:
        let words = key.split(separator: "_").map { part -> String in
            let s = String(part)
            return s.first.map { $0.uppercased() + s.dropFirst().lowercased() } ?? s
        }
        return words.isEmpty ? key : words.joined(separator: " ")
    }
}

/// Server-derived burn projection for a quota window (`usage.rs`).
public struct UsageBurnProjection: Equatable, Sendable, Decodable {
    public let text, tone: String
    public init(text: String, tone: String) { self.text = text; self.tone = tone }
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        text = c.str("text"); guard !text.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "empty")) }
        tone = c.str("tone", or: "ok")
    }
    public init?(json: [String: Any]) { guard let v = decodeDict(Self.self, from: json) else { return nil }; self = v }
}

/// One quota window inside a server-derived `UsagePool` (or fallback `windows` map).
public struct UsageWindow: Identifiable, Equatable, Sendable, Decodable {
    public let key, label, tone: String
    public let utilization, resetsAt: Double
    public let stale: Bool
    public let spanSec: Int64
    public let projection: UsageBurnProjection?
    public var id: String { key }

    public init(key: String, label: String, utilization: Double, resetsAt: Double, stale: Bool = false, tone: String = "ok", spanSec: Int64 = 0, projection: UsageBurnProjection? = nil) {
        self.key = key; self.label = label; self.utilization = min(max(utilization, 0), 1)
        self.resetsAt = resetsAt; self.stale = stale; self.tone = tone; self.spanSec = spanSec; self.projection = projection
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        guard let rawU = c.optDbl("utilization") else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "missing utilization")) }
        let u = min(max(rawU, 0), 1)
        key = c.str("key")
        label = c.str("label", or: humanizeWindowKey(key))
        utilization = u; resetsAt = c.dbl("resets_at"); stale = c.flag("stale")
        tone = c.str("tone", or: u >= 0.9 ? "bad" : (u >= 0.8 ? "warn" : "ok"))
        spanSec = c.i64("span_sec"); projection = c.opt(UsageBurnProjection.self, "projection")
    }

    public init?(json: [String: Any], keyOverride: String? = nil) {
        var copy = json
        if let keyOverride { copy["key"] = keyOverride }
        guard let v = decodeDict(Self.self, from: copy) else { return nil }
        self = v
    }
}

/// Server-grouped quota pool (`pools` array on `/api/usage` per harness).
public struct UsagePool: Identifiable, Equatable, Sendable, Decodable {
    public let name: String
    public let primary: Bool
    public let windows: [UsageWindow]
    public var id: String { "\(primary ? "p" : "s"):\(name):\(windows.first?.key ?? "")" }

    public init(name: String, primary: Bool, windows: [UsageWindow]) {
        self.name = name; self.primary = primary; self.windows = windows
    }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let wins = c.list(UsageWindow.self, "windows")
        guard !wins.isEmpty else { throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "empty")) }
        name = c.str("name"); primary = c.flag("primary"); windows = wins
    }

    public init?(json: [String: Any]) { guard let v = decodeDict(Self.self, from: json) else { return nil }; self = v }
}

/// Quota snapshot for one harness from `/api/usage` (`by_harness[k]` or top-level).
public struct UsageHarnessSnapshot: Equatable, Sendable {
    public let key, title, status, weekLabel: String
    public let source: String?
    public let updated: Double
    public let pools: [UsagePool]

    public var primaryPool: UsagePool? { pools.first(where: \.primary) ?? pools.first }
    public var secondaryPools: [UsagePool] { guard let p = primaryPool else { return [] }; return pools.filter { $0.id != p.id } }
    public var fiveHourUtilization: Double? { pools.lazy.flatMap(\.windows).first { $0.key == "five_hour" }?.utilization }

    /// True when every window has a known passed reset and the reading is over 24h old (`usage.rs`).
    public func isStale(at now: Double) -> Bool {
        let allWins = pools.flatMap(\.windows)
        guard !allWins.isEmpty else { return false }
        let allExpired = allWins.allSatisfy { $0.resetsAt > 0 && $0.resetsAt <= now }
        return allExpired && updated <= now - 86400.0
    }

    public init(key: String, json: [String: Any]) {
        self.key = key
        title = jsonStr(json, "title").isEmpty ? key : jsonStr(json, "title")
        let src = jsonStr(json, "source"); source = src.isEmpty ? nil : src
        status = jsonStr(json, "status"); updated = jsonDouble(json, "updated")
        weekLabel = jsonStr(json, "week_label").isEmpty ? "7 days" : jsonStr(json, "week_label")
        if let rawPools = json["pools"] as? [[String: Any]], !rawPools.isEmpty {
            pools = rawPools.compactMap(UsagePool.init)
        } else if let rawWindows = json["windows"] as? [String: Any], !rawWindows.isEmpty {
            let order = ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"]
            let sorted = rawWindows.keys.sorted {
                let (ia, ib) = (order.firstIndex(of: $0) ?? 99, order.firstIndex(of: $1) ?? 99)
                return ia != ib ? ia < ib : $0 < $1
            }
            let wins = sorted.compactMap { k in (rawWindows[k] as? [String: Any]).flatMap { UsageWindow(json: $0, keyOverride: k) } }
            pools = wins.isEmpty ? [] : [UsagePool(name: "", primary: true, windows: wins)]
        } else {
            pools = []
        }
    }
}

/// Parsed `/api/usage` (and SSE `usage`) snapshot.
public struct UsageSnapshot: Equatable, Sendable {
    public let harness: String
    public let byHarness: [String: UsageHarnessSnapshot]
    public let orderedKeys: [String]

    public var fiveHourUtilization: Double? {
        if !harness.isEmpty, let u = byHarness[harness]?.fiveHourUtilization { return u }
        return orderedKeys.compactMap { byHarness[$0]?.fiveHourUtilization }.first
    }

    public init(json: [String: Any], now: Double = Date().timeIntervalSince1970) {
        let main = jsonStr(json, "harness")
        harness = main
        var map: [String: UsageHarnessSnapshot] = [:], keys: [String] = []
        if let byH = json["by_harness"] as? [String: Any], !byH.isEmpty {
            let sorted = byH.keys.sorted { $0 == main ? true : ($1 == main ? false : $0 < $1) }
            for k in sorted {
                guard let obj = byH[k] as? [String: Any] else { continue }
                let snap = UsageHarnessSnapshot(key: k, json: obj)
                if k != main && snap.isStale(at: now) { continue }
                map[k] = snap; keys.append(k)
            }
        } else if json["pools"] != nil || json["windows"] != nil {
            let key = main.isEmpty ? "default" : main
            let snap = UsageHarnessSnapshot(key: key, json: json)
            if !snap.pools.isEmpty { map[key] = snap; keys.append(key) }
        }
        byHarness = map; orderedKeys = keys
    }
}

/// One enriched session row from `/api/usage/today` (`by_harness[k].day` or `.week`).
public struct UsageSessionRow: Identifiable, Equatable, Sendable, Decodable {
    public let id, harness, name, who, workerId, threadId, state, model, displayModel, shortModel, effort, context, cwd, source, timeText, reopenedText, shareText, cachePct, cacheTone, roleLabel: String
    public let calls, input, cacheRead, cacheWrite, output: Int64
    public let usd, cacheHitPct: Double?
    public var totalTokens: Int64 { input + cacheRead + cacheWrite + output }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let sid = c.str("id"), fb = c.str("_fallback"), idx = Int(c.i64("_index"))
        harness = c.str("harness")
        name = c.str("name", or: fb.isEmpty ? sid : fb)
        id = sid.isEmpty ? "\(harness):\(name):\(idx)" : "\(harness):\(sid)"
        who = c.str("who"); workerId = c.str("worker_id"); threadId = c.str("thread_id"); state = c.str("state")
        model = c.str("model"); displayModel = c.str("display_model", or: model); shortModel = c.str("short_model", or: displayModel)
        effort = c.str("effort"); context = c.str("context"); cwd = c.str("cwd"); source = c.str("source")
        timeText = c.str("time_text"); reopenedText = c.str("reopened_text"); shareText = c.str("share_text")
        calls = c.i64("calls") > 0 ? c.i64("calls") : c.i64("turns")
        input = c.i64("input"); cacheRead = c.i64("cache_read"); cacheWrite = c.i64("cache_write"); output = c.i64("output")
        usd = c.optDbl("usd")
        let totalIn = input + cacheRead + cacheWrite
        let hitPct = c.optDbl("cache_hit_pct") ?? (totalIn > 0 ? (Double(cacheRead) / Double(totalIn)) * 100.0 : nil)
        cacheHitPct = hitPct
        cachePct = c.str("cache_pct", or: hitPct.map(formatRatePercent) ?? "100%")
        cacheTone = c.str("cache_tone", or: hitPct.map { $0 < 55 ? "bad" : ($0 < 75 ? "warn" : "ok") } ?? "ok")
        roleLabel = c.str("role_label")
    }

    public init(json: [String: Any], fallbackName: String = "", index: Int = 0) {
        var copy = json; copy["_fallback"] = fallbackName; copy["_index"] = index
        self = decodeDict(Self.self, from: copy) ?? decodeDict(Self.self, from: ["_fallback": fallbackName, "_index": index])!
    }
}

/// One harness's enriched day/week sessions and split from `/api/usage/today`.
public struct UsageTodayHarness: Equatable, Sendable {
    public let key, title, weekLabel: String
    public let hasWeeklyQuota: Bool
    public let day, week: [UsageSessionRow]
    public let dayYoursUsd, dayAgentsUsd, weekYoursUsd, weekAgentsUsd: Double

    public init(key: String, json: [String: Any]) {
        self.key = key
        title = jsonStr(json, "title").isEmpty ? key : jsonStr(json, "title")
        weekLabel = jsonStr(json, "week_label").isEmpty ? "7 days" : jsonStr(json, "week_label")
        hasWeeklyQuota = (json["has_weekly_quota"] as? Bool) ?? false
        day = ((json["day"] as? [[String: Any]]) ?? []).enumerated().map { UsageSessionRow(json: $1, fallbackName: key, index: $0) }
        week = ((json["week"] as? [[String: Any]]) ?? []).enumerated().map { UsageSessionRow(json: $1, fallbackName: key, index: $0) }
        func split(_ k: String, _ rows: [UsageSessionRow]) -> (Double, Double) {
            if let s = json[k] as? [String: Any] { return (jsonDouble(s, "yours_usd"), jsonDouble(s, "agents_usd")) }
            let yours = rows.filter { $0.who == "yours" }.reduce(0) { $0 + ($1.usd ?? 0) }
            return (yours, max(0, rows.reduce(0) { $0 + ($1.usd ?? 0) } - yours))
        }
        (dayYoursUsd, dayAgentsUsd) = split("day_split", day)
        (weekYoursUsd, weekAgentsUsd) = split("week_split", week)
    }
}

/// Parsed `/api/usage/today` payload.
public struct UsageTodaySnapshot: Equatable, Sendable {
    public let byHarness: [String: UsageTodayHarness]
    public let fallbackSessions: [UsageSessionRow]

    public init(json: [String: Any]) {
        byHarness = ((json["by_harness"] as? [String: Any]) ?? [:]).reduce(into: [:]) { acc, pair in
            if let obj = pair.value as? [String: Any] { acc[pair.key] = UsageTodayHarness(key: pair.key, json: obj) }
        }
        fallbackSessions = ((json["sessions"] as? [[String: Any]]) ?? []).enumerated().map {
            UsageSessionRow(json: $1, fallbackName: "Session \($0 + 1)", index: $0)
        }
    }
}

/// One model's cost & token breakdown inside a cost period (`model_list`).
public struct CostModelRow: Identifiable, Equatable, Sendable, Decodable {
    public let id, displayModel, shortModel: String
    public let sharePct: Int
    public let usd: Double
    public let input, cacheRead, cacheWrite, output, totalTokens: Int64

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        id = c.str("id"); displayModel = c.str("display_model", or: id); shortModel = c.str("short_model", or: displayModel)
        sharePct = Int(c.i64("share_pct")); usd = c.dbl("usd")
        input = c.i64("input"); cacheRead = c.i64("cache_read"); cacheWrite = c.i64("cache_write"); output = c.i64("output")
        let tot = c.i64("total_tokens"); totalTokens = tot > 0 ? tot : (input + cacheRead + cacheWrite + output)
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// One period (`day`, `week`, or `all`) in `/api/cost`.
public struct CostPeriod: Equatable, Sendable, Decodable {
    public let usd: Double
    public let messages, totalTokens, outputTokens, inputTokens: Int64
    public let modelSplit: String
    public let modelList: [CostModelRow]
    public let unpriced: [String]

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        usd = c.dbl("usd"); messages = c.i64("messages")
        let models = c.list(CostModelRow.self, "model_list"); modelList = models
        let out = c.i64("output_tokens"), inp = c.i64("input_tokens"), tot = c.i64("total_tokens")
        outputTokens = out > 0 ? out : models.reduce(0) { $0 + $1.output }
        inputTokens = inp > 0 ? inp : models.reduce(0) { $0 + $1.input + $1.cacheRead + $1.cacheWrite }
        totalTokens = tot > 0 ? tot : (outputTokens + inputTokens)
        modelSplit = c.str("model_split"); unpriced = c.strs("unpriced")
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// Weekly yield projection (`yield` object on `/api/cost`).
public struct CostYield: Equatable, Sendable, Decodable {
    public let usdWeek: Double
    public let weeklyUtilization, at100Pct, perPct: Double?
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        usdWeek = c.dbl("usd_week"); weeklyUtilization = c.optDbl("weekly_utilization")
        at100Pct = c.optDbl("at_100_pct"); perPct = c.optDbl("per_pct")
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// Server-derived prompt cache TTL display (`ttl_display`).
public struct CacheTtlDisplay: Equatable, Sendable, Decodable {
    public let label, val, note: String
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        label = c.str("label", or: "TTL"); val = c.str("val", or: "None"); note = c.str("note")
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// One invalidation cause row (`cause_list`).
public struct CacheCause: Identifiable, Equatable, Sendable, Decodable {
    public let key, label, tone: String
    public let count: Int64
    public var id: String { key }
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        key = c.str("key"); label = c.str("label"); count = c.i64("count"); tone = c.str("tone")
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// One low-cache-hit session flagged in `/api/cost` cache telemetry.
public struct CacheFlaggedSession: Identifiable, Equatable, Sendable, Decodable {
    public let id, name, displayModel, cachePct, cacheTone: String
    public let totalIn: Int64
    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        id = c.str("id"); name = c.str("name", or: id)
        displayModel = c.str("display_model", or: c.str("model"))
        cachePct = c.str("cache_pct", or: formatRatePercent(c.dbl("hit_rate") * 100.0))
        cacheTone = c.str("cache_tone", or: "bad"); totalIn = c.i64("total_in")
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// Enriched prompt cache telemetry for one period (`cache.day` or `cache.week` on `/api/cost`).
public struct CachePeriod: Equatable, Sendable, Decodable {
    public let hitRate, invalidationRate, savedUsd: Double
    public let hitPct, cacheTone, invalidationPct, invalidationTone, invalidationSummaryText: String
    public let continuingTurns, rebuilds: Int64
    public let ttlDisplay: CacheTtlDisplay?
    public let causeList: [CacheCause]
    public let invalidationSummaryHot: Bool
    public let flaggedSessions: [CacheFlaggedSession]
    public var hasData: Bool { continuingTurns > 0 || hitRate > 0 || savedUsd > 0 || rebuilds > 0 }

    public init(from d: Decoder) throws {
        let c = try d.container(keyedBy: AnyKey.self)
        let hr = c.dbl("hit_rate"), ir = c.dbl("invalidation_rate"), reb = c.i64("rebuilds")
        hitRate = hr; invalidationRate = ir; savedUsd = c.dbl("saved_usd")
        continuingTurns = c.i64("continuing_turns"); rebuilds = reb
        hitPct = c.str("hit_pct", or: formatRatePercent(hr * 100.0)); cacheTone = c.str("cache_tone", or: "ok")
        invalidationPct = c.str("invalidation_pct", or: formatRatePercent(ir * 100.0))
        invalidationTone = c.str("invalidation_tone", or: "ok")
        ttlDisplay = c.opt(CacheTtlDisplay.self, "ttl_display")
        causeList = c.list(CacheCause.self, "cause_list")
        flaggedSessions = c.list(CacheFlaggedSession.self, "flagged_sessions")
        if let inv = try? c.nestedContainer(keyedBy: AnyKey.self, forKey: AnyKey("invalidation_summary")) {
            invalidationSummaryText = inv.str("text", or: "\(reb) \(reb == 1 ? "rebuild" : "rebuilds")")
            invalidationSummaryHot = inv.flag("hot")
        } else {
            invalidationSummaryText = "\(reb) \(reb == 1 ? "rebuild" : "rebuilds")"; invalidationSummaryHot = false
        }
    }
    public init(json: [String: Any]) { self = decodeDict(Self.self, from: json) ?? decodeDict(Self.self, from: [:])! }
}

/// One harness's API-equivalent cost and prompt cache snapshot from `/api/cost`.
public struct CostHarnessSnapshot: Equatable, Sendable {
    public let key, title, weekLabel, pricesChecked, cacheTtlKind: String
    public let dayStart, weekStart, firstTs: Double
    public let hasWeeklyQuota, estimated: Bool
    public let yield: CostYield?
    public let day, week, all: CostPeriod
    public let cacheDay, cacheWeek: CachePeriod?

    public init(key: String, json: [String: Any]) {
        self.key = key
        title = jsonStr(json, "title").isEmpty ? key : jsonStr(json, "title")
        dayStart = jsonDouble(json, "day_start"); weekStart = jsonDouble(json, "week_start")
        hasWeeklyQuota = (json["has_weekly_quota"] as? Bool) ?? false
        weekLabel = jsonStr(json, "week_label").isEmpty ? "7 days" : jsonStr(json, "week_label")
        firstTs = jsonDouble(json, "first_ts"); pricesChecked = jsonStr(json, "prices_checked")
        estimated = (json["estimated"] as? Bool) ?? false
        yield = (json["yield"] as? [String: Any]).map(CostYield.init)
        day = CostPeriod(json: (json["day"] as? [String: Any]) ?? [:])
        week = CostPeriod(json: (json["week"] as? [String: Any]) ?? [:])
        all = CostPeriod(json: (json["all"] as? [String: Any]) ?? [:])
        if let cr = json["cache"] as? [String: Any] {
            cacheTtlKind = jsonStr(cr, "ttl_kind")
            if let d = cr["day"] as? [String: Any] { cacheDay = CachePeriod(json: d) }
            else if cr["hit_rate"] != nil || cr["hit_pct"] != nil { cacheDay = CachePeriod(json: cr) }
            else { cacheDay = nil }
            cacheWeek = (cr["week"] as? [String: Any]).map(CachePeriod.init)
        } else {
            cacheTtlKind = ""; cacheDay = nil; cacheWeek = nil
        }
    }
}

/// Parsed `/api/cost` payload.
public struct CostSnapshot: Equatable, Sendable {
    public let byHarness: [String: CostHarnessSnapshot]
    public let fallback: CostHarnessSnapshot?

    public init(json: [String: Any]) {
        byHarness = ((json["by_harness"] as? [String: Any]) ?? [:]).reduce(into: [:]) { acc, pair in
            if let obj = pair.value as? [String: Any] { acc[pair.key] = CostHarnessSnapshot(key: pair.key, json: obj) }
        }
        if json["day"] != nil || json["week"] != nil || json["all"] != nil {
            let h = jsonStr(json, "harness")
            fallback = CostHarnessSnapshot(key: h.isEmpty ? "default" : h, json: json)
        } else {
            fallback = nil
        }
    }
}
