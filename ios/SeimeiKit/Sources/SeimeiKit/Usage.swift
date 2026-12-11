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
            guard let first = s.first else { return s }
            return first.uppercased() + s.dropFirst().lowercased()
        }
        return words.isEmpty ? key : words.joined(separator: " ")
    }
}

/// Server-derived burn projection for a quota window (`usage.rs`).
public struct UsageBurnProjection: Equatable, Sendable {
    public let text: String
    public let tone: String

    public init(text: String, tone: String) {
        self.text = text
        self.tone = tone
    }

    public init?(json: [String: Any]) {
        let text = jsonStr(json, "text")
        guard !text.isEmpty else { return nil }
        let tone = jsonStr(json, "tone")
        self.text = text
        self.tone = tone.isEmpty ? "ok" : tone
    }
}

/// One quota window inside a server-derived `UsagePool` (or fallback `windows` map).
public struct UsageWindow: Identifiable, Equatable, Sendable {
    public let key: String
    public let label: String
    public let utilization: Double
    public let resetsAt: Double
    public let stale: Bool
    public let tone: String
    public let spanSec: Int64
    public let projection: UsageBurnProjection?

    public var id: String { key }

    public init(
        key: String,
        label: String,
        utilization: Double,
        resetsAt: Double,
        stale: Bool = false,
        tone: String = "ok",
        spanSec: Int64 = 0,
        projection: UsageBurnProjection? = nil
    ) {
        self.key = key
        self.label = label
        self.utilization = min(max(utilization, 0), 1)
        self.resetsAt = resetsAt
        self.stale = stale
        self.tone = tone
        self.spanSec = spanSec
        self.projection = projection
    }

    public init?(json: [String: Any], keyOverride: String? = nil) {
        guard json["utilization"] as? NSNumber != nil else { return nil }
        let key = keyOverride ?? jsonStr(json, "key")
        let rawLabel = jsonStr(json, "label")
        let u = min(max(jsonDouble(json, "utilization"), 0), 1)
        let rawTone = jsonStr(json, "tone")
        let tone = !rawTone.isEmpty ? rawTone : (u >= 0.9 ? "bad" : (u >= 0.8 ? "warn" : "ok"))
        self.key = key
        self.label = rawLabel.isEmpty ? humanizeWindowKey(key) : rawLabel
        self.utilization = u
        self.resetsAt = jsonDouble(json, "resets_at")
        self.stale = (json["stale"] as? Bool) ?? false
        self.tone = tone
        self.spanSec = jsonInt64(json, "span_sec")
        self.projection = (json["projection"] as? [String: Any]).flatMap(UsageBurnProjection.init)
    }
}

/// Server-grouped quota pool (`pools` array on `/api/usage` per harness).
public struct UsagePool: Identifiable, Equatable, Sendable {
    public let name: String
    public let primary: Bool
    public let windows: [UsageWindow]

    public var id: String { "\(primary ? "p" : "s"):\(name):\(windows.first?.key ?? "")" }

    public init(name: String, primary: Bool, windows: [UsageWindow]) {
        self.name = name
        self.primary = primary
        self.windows = windows
    }

    public init?(json: [String: Any]) {
        let rawWins = (json["windows"] as? [[String: Any]]) ?? []
        let parsed = rawWins.compactMap { UsageWindow(json: $0) }
        guard !parsed.isEmpty else { return nil }
        self.name = jsonStr(json, "name")
        self.primary = (json["primary"] as? Bool) ?? false
        self.windows = parsed
    }
}

/// Quota snapshot for one harness from `/api/usage` (`by_harness[k]` or top-level).
public struct UsageHarnessSnapshot: Equatable, Sendable {
    public let key: String
    public let title: String
    public let source: String?
    public let status: String
    public let updated: Double
    public let weekLabel: String
    public let pools: [UsagePool]

    public var primaryPool: UsagePool? {
        pools.first(where: \.primary) ?? pools.first
    }

    public var secondaryPools: [UsagePool] {
        guard let p = primaryPool else { return [] }
        return pools.filter { $0.id != p.id }
    }

    public var fiveHourUtilization: Double? {
        for pool in pools {
            if let five = pool.windows.first(where: { $0.key == "five_hour" }) {
                return five.utilization
            }
        }
        return nil
    }

    public init(key: String, json: [String: Any]) {
        self.key = key
        let rawTitle = jsonStr(json, "title")
        self.title = rawTitle.isEmpty ? key : rawTitle
        let src = jsonStr(json, "source")
        self.source = src.isEmpty ? nil : src
        self.status = jsonStr(json, "status")
        self.updated = jsonDouble(json, "updated")
        let wl = jsonStr(json, "week_label")
        self.weekLabel = wl.isEmpty ? "7 days" : wl

        if let rawPools = json["pools"] as? [[String: Any]], !rawPools.isEmpty {
            self.pools = rawPools.compactMap(UsagePool.init)
        } else if let rawWindows = json["windows"] as? [String: Any], !rawWindows.isEmpty {
            let order = ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"]
            let sortedKeys = rawWindows.keys.sorted { a, b in
                let ia = order.firstIndex(of: a) ?? 99
                let ib = order.firstIndex(of: b) ?? 99
                return ia != ib ? ia < ib : a < b
            }
            let wins = sortedKeys.compactMap { k -> UsageWindow? in
                guard let obj = rawWindows[k] as? [String: Any] else { return nil }
                return UsageWindow(json: obj, keyOverride: k)
            }
            self.pools = wins.isEmpty ? [] : [UsagePool(name: "", primary: true, windows: wins)]
        } else {
            self.pools = []
        }
    }
}

/// Parsed `/api/usage` (and SSE `usage`) snapshot.
public struct UsageSnapshot: Equatable, Sendable {
    public let harness: String
    public let byHarness: [String: UsageHarnessSnapshot]
    public let orderedKeys: [String]

    public var fiveHourUtilization: Double? {
        if !harness.isEmpty, let u = byHarness[harness]?.fiveHourUtilization {
            return u
        }
        for key in orderedKeys {
            if let u = byHarness[key]?.fiveHourUtilization {
                return u
            }
        }
        return nil
    }

    public init(json: [String: Any]) {
        let main = jsonStr(json, "harness")
        self.harness = main
        var map: [String: UsageHarnessSnapshot] = [:]
        var keys: [String] = []
        if let byH = json["by_harness"] as? [String: Any], !byH.isEmpty {
            let sorted = byH.keys.sorted { a, b in
                if a == main { return true }
                if b == main { return false }
                return a < b
            }
            for k in sorted {
                guard let obj = byH[k] as? [String: Any] else { continue }
                let snap = UsageHarnessSnapshot(key: k, json: obj)
                map[k] = snap
                keys.append(k)
            }
        } else if json["pools"] != nil || json["windows"] != nil {
            let key = main.isEmpty ? "default" : main
            let snap = UsageHarnessSnapshot(key: key, json: json)
            if !snap.pools.isEmpty {
                map[key] = snap
                keys.append(key)
            }
        }
        self.byHarness = map
        self.orderedKeys = keys
    }
}

/// One enriched session row from `/api/usage/today` (`by_harness[k].day` or `.week`).
public struct UsageSessionRow: Identifiable, Equatable, Sendable {
    public let id: String
    public let harness: String
    public let name: String
    public let who: String
    public let workerId: String
    public let threadId: String
    public let state: String
    public let model: String
    public let displayModel: String
    public let shortModel: String
    public let effort: String
    public let context: String
    public let cwd: String
    public let source: String
    public let timeText: String
    public let reopenedText: String
    public let shareText: String
    public let calls: Int64
    public let input: Int64
    public let cacheRead: Int64
    public let cacheWrite: Int64
    public let output: Int64
    public let usd: Double?
    public let cacheHitPct: Double?
    public let cachePct: String
    public let cacheTone: String
    public let roleLabel: String

    public var totalTokens: Int64 { input + cacheRead + cacheWrite + output }

    public init(json: [String: Any], fallbackName: String = "", index: Int = 0) {
        let sid = jsonStr(json, "id")
        let harness = jsonStr(json, "harness")
        let rawName = jsonStr(json, "name")
        let name = rawName.isEmpty ? (fallbackName.isEmpty ? sid : fallbackName) : rawName
        self.id = sid.isEmpty ? "\(harness):\(name):\(index)" : "\(harness):\(sid)"
        self.harness = harness
        self.name = name
        self.who = jsonStr(json, "who")
        self.workerId = jsonStr(json, "worker_id")
        self.threadId = jsonStr(json, "thread_id")
        self.state = jsonStr(json, "state")
        let rawModel = jsonStr(json, "model")
        self.model = rawModel
        let disp = jsonStr(json, "display_model")
        self.displayModel = disp.isEmpty ? rawModel : disp
        let short = jsonStr(json, "short_model")
        self.shortModel = short.isEmpty ? self.displayModel : short
        self.effort = jsonStr(json, "effort")
        self.context = jsonStr(json, "context")
        self.cwd = jsonStr(json, "cwd")
        self.source = jsonStr(json, "source")
        self.timeText = jsonStr(json, "time_text")
        self.reopenedText = jsonStr(json, "reopened_text")
        self.shareText = jsonStr(json, "share_text")
        let rawCalls = jsonInt64(json, "calls")
        self.calls = rawCalls > 0 ? rawCalls : jsonInt64(json, "turns")
        let input = jsonInt64(json, "input")
        let cr = jsonInt64(json, "cache_read")
        let cw = jsonInt64(json, "cache_write")
        let out = jsonInt64(json, "output")
        self.input = input
        self.cacheRead = cr
        self.cacheWrite = cw
        self.output = out
        if let u = json["usd"] as? NSNumber {
            self.usd = u.doubleValue
        } else {
            self.usd = nil
        }
        let hitPct: Double?
        if let p = json["cache_hit_pct"] as? NSNumber {
            hitPct = p.doubleValue
        } else {
            let totalIn = input + cr + cw
            hitPct = totalIn > 0 ? (Double(cr) / Double(totalIn)) * 100.0 : nil
        }
        self.cacheHitPct = hitPct
        let rawPct = jsonStr(json, "cache_pct")
        self.cachePct = !rawPct.isEmpty ? rawPct : (hitPct.map(formatRatePercent) ?? "100%")
        let rawTone = jsonStr(json, "cache_tone")
        if !rawTone.isEmpty {
            self.cacheTone = rawTone
        } else if let p = hitPct {
            self.cacheTone = p < 55 ? "bad" : (p < 75 ? "warn" : "ok")
        } else {
            self.cacheTone = "ok"
        }
        self.roleLabel = jsonStr(json, "role_label")
    }
}

/// One harness's enriched day/week sessions and split from `/api/usage/today`.
public struct UsageTodayHarness: Equatable, Sendable {
    public let key: String
    public let title: String
    public let weekLabel: String
    public let hasWeeklyQuota: Bool
    public let day: [UsageSessionRow]
    public let week: [UsageSessionRow]
    public let dayYoursUsd: Double
    public let dayAgentsUsd: Double
    public let weekYoursUsd: Double
    public let weekAgentsUsd: Double

    public init(key: String, json: [String: Any]) {
        self.key = key
        let rawTitle = jsonStr(json, "title")
        self.title = rawTitle.isEmpty ? key : rawTitle
        let wl = jsonStr(json, "week_label")
        self.weekLabel = wl.isEmpty ? "7 days" : wl
        self.hasWeeklyQuota = (json["has_weekly_quota"] as? Bool) ?? false
        let rawDay = (json["day"] as? [[String: Any]]) ?? []
        let rawWeek = (json["week"] as? [[String: Any]]) ?? []
        self.day = rawDay.enumerated().map { UsageSessionRow(json: $1, fallbackName: key, index: $0) }
        self.week = rawWeek.enumerated().map { UsageSessionRow(json: $1, fallbackName: key, index: $0) }
        let dSplit = json["day_split"] as? [String: Any]
        self.dayYoursUsd = dSplit.map { jsonDouble($0, "yours_usd") }
            ?? self.day.filter { $0.who == "yours" }.reduce(0) { $0 + ($1.usd ?? 0) }
        self.dayAgentsUsd = dSplit.map { jsonDouble($0, "agents_usd") }
            ?? max(0, self.day.reduce(0) { $0 + ($1.usd ?? 0) } - self.dayYoursUsd)
        let wSplit = json["week_split"] as? [String: Any]
        self.weekYoursUsd = wSplit.map { jsonDouble($0, "yours_usd") }
            ?? self.week.filter { $0.who == "yours" }.reduce(0) { $0 + ($1.usd ?? 0) }
        self.weekAgentsUsd = wSplit.map { jsonDouble($0, "agents_usd") }
            ?? max(0, self.week.reduce(0) { $0 + ($1.usd ?? 0) } - self.weekYoursUsd)
    }
}

/// Parsed `/api/usage/today` payload.
public struct UsageTodaySnapshot: Equatable, Sendable {
    public let byHarness: [String: UsageTodayHarness]
    public let fallbackSessions: [UsageSessionRow]

    public init(json: [String: Any]) {
        var map: [String: UsageTodayHarness] = [:]
        if let byH = json["by_harness"] as? [String: Any] {
            for (k, v) in byH {
                guard let obj = v as? [String: Any] else { continue }
                map[k] = UsageTodayHarness(key: k, json: obj)
            }
        }
        self.byHarness = map
        if let list = json["sessions"] as? [[String: Any]] {
            self.fallbackSessions = list.enumerated().map {
                UsageSessionRow(json: $1, fallbackName: "Session \($0 + 1)", index: $0)
            }
        } else {
            self.fallbackSessions = []
        }
    }
}

/// One model's cost & token breakdown inside a cost period (`model_list` from `d6efe44`).
public struct CostModelRow: Identifiable, Equatable, Sendable {
    public let id: String
    public let displayModel: String
    public let shortModel: String
    public let sharePct: Int
    public let usd: Double
    public let input: Int64
    public let cacheRead: Int64
    public let cacheWrite: Int64
    public let output: Int64
    public let totalTokens: Int64

    public init(json: [String: Any]) {
        let id = jsonStr(json, "id")
        self.id = id
        let disp = jsonStr(json, "display_model")
        self.displayModel = disp.isEmpty ? id : disp
        let short = jsonStr(json, "short_model")
        self.shortModel = short.isEmpty ? self.displayModel : short
        self.sharePct = Int(jsonInt64(json, "share_pct"))
        self.usd = jsonDouble(json, "usd")
        let inp = jsonInt64(json, "input")
        let cr = jsonInt64(json, "cache_read")
        let cw = jsonInt64(json, "cache_write")
        let out = jsonInt64(json, "output")
        self.input = inp
        self.cacheRead = cr
        self.cacheWrite = cw
        self.output = out
        let tot = jsonInt64(json, "total_tokens")
        self.totalTokens = tot > 0 ? tot : (inp + cr + cw + out)
    }
}

/// One period (`day`, `week`, or `all`) in `/api/cost`.
public struct CostPeriod: Equatable, Sendable {
    public let usd: Double
    public let messages: Int64
    public let totalTokens: Int64
    public let outputTokens: Int64
    public let inputTokens: Int64
    public let modelSplit: String
    public let modelList: [CostModelRow]
    public let unpriced: [String]

    public init(json: [String: Any]) {
        self.usd = jsonDouble(json, "usd")
        self.messages = jsonInt64(json, "messages")
        let rawList = (json["model_list"] as? [[String: Any]]) ?? []
        let models = rawList.map(CostModelRow.init)
        self.modelList = models
        let out = jsonInt64(json, "output_tokens")
        let inp = jsonInt64(json, "input_tokens")
        let tot = jsonInt64(json, "total_tokens")
        self.outputTokens = out > 0 ? out : models.reduce(0) { $0 + $1.output }
        self.inputTokens = inp > 0 ? inp : models.reduce(0) { $0 + $1.input + $1.cacheRead + $1.cacheWrite }
        self.totalTokens = tot > 0 ? tot : (self.outputTokens + self.inputTokens)
        self.modelSplit = jsonStr(json, "model_split")
        self.unpriced = (json["unpriced"] as? [String]) ?? []
    }
}

/// Weekly yield projection (`yield` object on `/api/cost`).
public struct CostYield: Equatable, Sendable {
    public let usdWeek: Double
    public let weeklyUtilization: Double?
    public let at100Pct: Double?
    public let perPct: Double?

    public init(json: [String: Any]) {
        self.usdWeek = jsonDouble(json, "usd_week")
        self.weeklyUtilization = (json["weekly_utilization"] as? NSNumber)?.doubleValue
        self.at100Pct = (json["at_100_pct"] as? NSNumber)?.doubleValue
        self.perPct = (json["per_pct"] as? NSNumber)?.doubleValue
    }
}

/// Server-derived prompt cache TTL display (`ttl_display` from `d6efe44`).
public struct CacheTtlDisplay: Equatable, Sendable {
    public let label: String
    public let val: String
    public let note: String

    public init(json: [String: Any]) {
        let lbl = jsonStr(json, "label")
        let val = jsonStr(json, "val")
        self.label = lbl.isEmpty ? "TTL" : lbl
        self.val = val.isEmpty ? "None" : val
        self.note = jsonStr(json, "note")
    }
}

/// One invalidation cause row (`cause_list` from `d6efe44`).
public struct CacheCause: Identifiable, Equatable, Sendable {
    public let key: String
    public let label: String
    public let count: Int64
    public let tone: String

    public var id: String { key }

    public init(json: [String: Any]) {
        self.key = jsonStr(json, "key")
        self.label = jsonStr(json, "label")
        self.count = jsonInt64(json, "count")
        self.tone = jsonStr(json, "tone")
    }
}

/// One low-cache-hit session flagged in `/api/cost` cache telemetry.
public struct CacheFlaggedSession: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let displayModel: String
    public let cachePct: String
    public let cacheTone: String
    public let totalIn: Int64

    public init(json: [String: Any]) {
        let id = jsonStr(json, "id")
        self.id = id
        let rawName = jsonStr(json, "name")
        self.name = rawName.isEmpty ? id : rawName
        let disp = jsonStr(json, "display_model")
        self.displayModel = disp.isEmpty ? jsonStr(json, "model") : disp
        let rawPct = jsonStr(json, "cache_pct")
        self.cachePct = !rawPct.isEmpty ? rawPct : formatRatePercent(jsonDouble(json, "hit_rate") * 100.0)
        let rawTone = jsonStr(json, "cache_tone")
        self.cacheTone = rawTone.isEmpty ? "bad" : rawTone
        self.totalIn = jsonInt64(json, "total_in")
    }
}

/// Enriched prompt cache telemetry for one period (`cache.day` or `cache.week` on `/api/cost`).
public struct CachePeriod: Equatable, Sendable {
    public let hitRate: Double
    public let hitPct: String
    public let cacheTone: String
    public let invalidationRate: Double
    public let invalidationPct: String
    public let invalidationTone: String
    public let savedUsd: Double
    public let continuingTurns: Int64
    public let rebuilds: Int64
    public let ttlDisplay: CacheTtlDisplay?
    public let causeList: [CacheCause]
    public let invalidationSummaryText: String
    public let invalidationSummaryHot: Bool
    public let flaggedSessions: [CacheFlaggedSession]

    public var hasData: Bool {
        continuingTurns > 0 || hitRate > 0 || savedUsd > 0 || rebuilds > 0
    }

    public init(json: [String: Any]) {
        let hr = jsonDouble(json, "hit_rate")
        let ir = jsonDouble(json, "invalidation_rate")
        self.hitRate = hr
        let rawHitPct = jsonStr(json, "hit_pct")
        self.hitPct = !rawHitPct.isEmpty ? rawHitPct : formatRatePercent(hr * 100.0)
        let rawTone = jsonStr(json, "cache_tone")
        self.cacheTone = rawTone.isEmpty ? "ok" : rawTone
        self.invalidationRate = ir
        let rawInvPct = jsonStr(json, "invalidation_pct")
        self.invalidationPct = !rawInvPct.isEmpty ? rawInvPct : formatRatePercent(ir * 100.0)
        let rawInvTone = jsonStr(json, "invalidation_tone")
        self.invalidationTone = rawInvTone.isEmpty ? "ok" : rawInvTone
        self.savedUsd = jsonDouble(json, "saved_usd")
        self.continuingTurns = jsonInt64(json, "continuing_turns")
        let reb = jsonInt64(json, "rebuilds")
        self.rebuilds = reb
        self.ttlDisplay = (json["ttl_display"] as? [String: Any]).map(CacheTtlDisplay.init)
        self.causeList = ((json["cause_list"] as? [[String: Any]]) ?? []).map(CacheCause.init)
        let invSum = json["invalidation_summary"] as? [String: Any]
        let sumText = invSum.map { jsonStr($0, "text") } ?? ""
        self.invalidationSummaryText = !sumText.isEmpty ? sumText : "\(reb) \(reb == 1 ? "rebuild" : "rebuilds")"
        self.invalidationSummaryHot = (invSum?["hot"] as? Bool) ?? false
        self.flaggedSessions = ((json["flagged_sessions"] as? [[String: Any]]) ?? []).map(CacheFlaggedSession.init)
    }
}

/// One harness's API-equivalent cost and prompt cache snapshot from `/api/cost`.
public struct CostHarnessSnapshot: Equatable, Sendable {
    public let key: String
    public let title: String
    public let dayStart: Double
    public let weekStart: Double
    public let hasWeeklyQuota: Bool
    public let weekLabel: String
    public let firstTs: Double
    public let pricesChecked: String
    public let estimated: Bool
    public let yield: CostYield?
    public let day: CostPeriod
    public let week: CostPeriod
    public let all: CostPeriod
    public let cacheTtlKind: String
    public let cacheDay: CachePeriod?
    public let cacheWeek: CachePeriod?

    public init(key: String, json: [String: Any]) {
        self.key = key
        let rawTitle = jsonStr(json, "title")
        self.title = rawTitle.isEmpty ? key : rawTitle
        self.dayStart = jsonDouble(json, "day_start")
        self.weekStart = jsonDouble(json, "week_start")
        self.hasWeeklyQuota = (json["has_weekly_quota"] as? Bool) ?? false
        let wl = jsonStr(json, "week_label")
        self.weekLabel = wl.isEmpty ? "7 days" : wl
        self.firstTs = jsonDouble(json, "first_ts")
        self.pricesChecked = jsonStr(json, "prices_checked")
        self.estimated = (json["estimated"] as? Bool) ?? false
        self.yield = (json["yield"] as? [String: Any]).map(CostYield.init)
        self.day = CostPeriod(json: (json["day"] as? [String: Any]) ?? [:])
        self.week = CostPeriod(json: (json["week"] as? [String: Any]) ?? [:])
        self.all = CostPeriod(json: (json["all"] as? [String: Any]) ?? [:])
        if let cacheRoot = json["cache"] as? [String: Any] {
            self.cacheTtlKind = jsonStr(cacheRoot, "ttl_kind")
            if let dayObj = cacheRoot["day"] as? [String: Any] {
                self.cacheDay = CachePeriod(json: dayObj)
            } else if cacheRoot["hit_rate"] != nil || cacheRoot["hit_pct"] != nil {
                // Backward compatibility if a flat cache object is ever supplied.
                self.cacheDay = CachePeriod(json: cacheRoot)
            } else {
                self.cacheDay = nil
            }
            self.cacheWeek = (cacheRoot["week"] as? [String: Any]).map(CachePeriod.init)
        } else {
            self.cacheTtlKind = ""
            self.cacheDay = nil
            self.cacheWeek = nil
        }
    }
}

/// Parsed `/api/cost` payload.
public struct CostSnapshot: Equatable, Sendable {
    public let byHarness: [String: CostHarnessSnapshot]
    public let fallback: CostHarnessSnapshot?

    public init(json: [String: Any]) {
        var map: [String: CostHarnessSnapshot] = [:]
        if let byH = json["by_harness"] as? [String: Any] {
            for (k, v) in byH {
                guard let obj = v as? [String: Any] else { continue }
                map[k] = CostHarnessSnapshot(key: k, json: obj)
            }
        }
        self.byHarness = map
        if json["day"] != nil || json["week"] != nil || json["all"] != nil {
            let h = jsonStr(json, "harness")
            self.fallback = CostHarnessSnapshot(key: h.isEmpty ? "default" : h, json: json)
        } else {
            self.fallback = nil
        }
    }
}
