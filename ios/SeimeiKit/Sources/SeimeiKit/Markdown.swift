import Foundation

/// A parsed chart block from a ```chart fence in a reply, supporting all 10 chart kinds.
public struct ChartSpec: Equatable, Sendable {
    public let kind: String
    public let title: String?
    public let unit: String?
    public let horizontal: Bool
    public let stacked: Bool
    public let xName: String?
    public let yName: String?
    public let markName: String?
    public let x: [String]
    public let series: [ChartSeries]
    public let refs: [RefLine]
    public let meters: [MeterItem]
    public let scatter: [ScatterSeries]
    public let ranges: [RangeItem]
    public let matrix: MatrixData?
    public let compare: CompareData?
    public let calendar: [CalendarDay]
    public let timeline: [TimelineEvent]
    public let treemap: [TreemapItem]
    public let error: String?
    public let rawJSON: String

    public struct ChartSeries: Equatable, Sendable {
        public let name: String
        public let values: [Double?]
    }

    public struct RefLine: Equatable, Sendable {
        public let value: Double
        public let label: String
    }

    public struct MeterItem: Equatable, Sendable {
        public let label: String
        public let value: Double
        public let max: Double
        public let warn: Double?
        public var over: Bool { value > max || (warn.map { value >= $0 } ?? false) }
    }

    public struct ScatterPoint: Equatable, Sendable {
        public let x: Double
        public let y: Double
        public let label: String?
    }

    public struct ScatterSeries: Equatable, Sendable {
        public let name: String
        public let points: [ScatterPoint]
    }

    public struct RangeItem: Equatable, Sendable {
        public let label: String
        public let low: Double
        public let high: Double
        public let mark: Double?
    }

    public struct MatrixColumn: Equatable, Sendable {
        public let name: String
        public let unit: String?
        public let lowerIsBetter: Bool
    }

    public struct MatrixData: Equatable, Sendable {
        public let rows: [String]
        public let columns: [MatrixColumn]
        public let values: [[Double?]]
    }

    public struct CompareRow: Equatable, Sendable {
        public let label: String
        public let values: [String?]
        public let best: Int?
    }

    public struct CompareData: Equatable, Sendable {
        public let columns: [String]
        public let rows: [CompareRow]
    }

    public struct CalendarDay: Equatable, Sendable {
        public let date: String
        public let value: Double
    }

    public struct TimelineEvent: Equatable, Sendable {
        public let date: String
        public let end: String?
        public let label: String
        public let lane: String
    }

    public struct TreemapItem: Equatable, Sendable {
        public let label: String
        public let value: Double
    }

    public static func parse(_ src: String) -> ChartSpec? {
        guard let data = src.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let kind = obj["type"] as? String ?? obj["kind"] as? String else {
            return nil
        }
        let title = obj["title"] as? String
        let unit = obj["unit"] as? String
        let horizontal = (obj["horizontal"] as? Bool) ?? false
        let stacked = (obj["stacked"] as? Bool) ?? false
        let xName = obj["xName"] as? String
        let yName = obj["yName"] as? String
        let markName = obj["markName"] as? String
        let x = (obj["x"] as? [Any])?.map { "\($0)" } ?? []

        var series: [ChartSeries] = []
        var scatter: [ScatterSeries] = []
        var err: String?
        if let rawSeries = obj["series"] as? [[String: Any]] {
            for (idx, s) in rawSeries.prefix(6).enumerated() {
                let name = (s["name"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? "Series \(idx + 1)"
                if let pts = s["points"] as? [[String: Any]] {
                    let parsed = pts.compactMap { p -> ScatterPoint? in
                        guard let px = (p["x"] as? NSNumber)?.doubleValue,
                              let py = (p["y"] as? NSNumber)?.doubleValue else { return nil }
                        return ScatterPoint(x: px, y: py, label: p["label"] as? String)
                    }
                    scatter.append(ScatterSeries(name: name, points: parsed))
                } else {
                    let vals = ((s["data"] as? [Any]) ?? []).map { ($0 as? NSNumber)?.doubleValue }
                    if (kind == "bar" || kind == "line") && !x.isEmpty && vals.count != x.count {
                        err = "\(name) has \(vals.count) values for \(x.count) labels"
                    }
                    series.append(ChartSeries(name: name, values: vals))
                }
            }
        }

        let refs: [RefLine] = ((obj["refs"] as? [[String: Any]]) ?? []).compactMap { r in
            guard let v = (r["value"] as? NSNumber)?.doubleValue else { return nil }
            return RefLine(value: v, label: (r["label"] as? String) ?? "")
        }

        var meters: [MeterItem] = []
        var ranges: [RangeItem] = []
        var compareRows: [CompareRow] = []
        if let rows = obj["rows"] as? [[String: Any]] {
            for r in rows {
                guard let label = r["label"] as? String else { continue }
                if let val = (r["value"] as? NSNumber)?.doubleValue,
                   let maxV = (r["max"] as? NSNumber)?.doubleValue, maxV > 0 {
                    meters.append(MeterItem(label: label, value: val, max: maxV, warn: (r["warn"] as? NSNumber)?.doubleValue))
                } else if let low = (r["low"] as? NSNumber)?.doubleValue,
                          let high = (r["high"] as? NSNumber)?.doubleValue {
                    ranges.append(RangeItem(label: label, low: low, high: high, mark: (r["mark"] as? NSNumber)?.doubleValue))
                } else if let rawVals = r["values"] as? [Any] {
                    let vals = rawVals.map { v -> String? in
                        if v is NSNull { return nil }
                        return "\(v)"
                    }
                    compareRows.append(CompareRow(label: label, values: vals, best: (r["best"] as? NSNumber)?.intValue))
                }
            }
        }

        var matrixData: MatrixData?
        if kind == "matrix",
           let rowNames = obj["rows"] as? [String],
           let rawCols = obj["columns"] as? [[String: Any]],
           let rawVals = obj["values"] as? [[Any]] {
            let cols = rawCols.map { c in
                MatrixColumn(
                    name: (c["name"] as? String) ?? "",
                    unit: c["unit"] as? String,
                    lowerIsBetter: (c["better"] as? String) == "low"
                )
            }
            let vals = rawVals.map { row in row.map { ($0 as? NSNumber)?.doubleValue } }
            matrixData = MatrixData(rows: rowNames, columns: cols, values: vals)
        }

        var compareData: CompareData?
        if kind == "compare", let cols = obj["columns"] as? [String], !compareRows.isEmpty {
            compareData = CompareData(columns: cols, rows: compareRows)
        }

        let calendarDays: [CalendarDay] = ((obj["days"] as? [[String: Any]]) ?? []).compactMap { d in
            guard let date = d["date"] as? String,
                  let val = (d["value"] as? NSNumber)?.doubleValue else { return nil }
            return CalendarDay(date: date, value: val)
        }

        let timelineEvents: [TimelineEvent] = ((obj["events"] as? [[String: Any]]) ?? []).compactMap { e in
            guard let date = e["date"] as? String, let label = e["label"] as? String else { return nil }
            return TimelineEvent(date: date, end: e["end"] as? String, label: label, lane: (e["lane"] as? String) ?? "")
        }

        let treemapItems: [TreemapItem] = ((obj["items"] as? [[String: Any]]) ?? []).compactMap { it in
            guard let label = it["label"] as? String,
                  let val = (it["value"] as? NSNumber)?.doubleValue, val > 0 else { return nil }
            return TreemapItem(label: label, value: val)
        }

        return ChartSpec(
            kind: kind, title: title, unit: unit, horizontal: horizontal, stacked: stacked,
            xName: xName, yName: yName, markName: markName, x: x, series: series, refs: refs,
            meters: meters, scatter: scatter, ranges: ranges, matrix: matrixData, compare: compareData,
            calendar: calendarDays, timeline: timelineEvents, treemap: treemapItems, error: err, rawJSON: src
        )
    }
}

/// Block-level Markdown elements for seimei replies.
public enum MarkdownBlock: Equatable, Sendable {
    case heading(level: Int, text: String)
    case paragraph(text: String)
    case code(language: String, text: String)
    case chart(ChartSpec)
    case pendingChart
    case math(text: String)
    case quote(text: String)
    case list(ordered: Bool, items: [String])
    case table(headers: [String], rows: [[String]])
    case rule
}

/// Parses seimei's reply Markdown into blocks (headings, code, charts, math, tables, lists, quotes, paragraphs).
public enum MarkdownParser {
    public static func parse(_ input: String, live: Bool = false) -> [MarkdownBlock] {
        let normalized = input.contains("\r") ? input.replacingOccurrences(of: "\r\n", with: "\n") : input
        let lines = normalized.components(separatedBy: "\n")
        var blocks: [MarkdownBlock] = []
        var i = 0

        while i < lines.count {
            let line = lines[i]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if trimmed.isEmpty {
                i += 1
                continue
            }

            // Fenced code / chart block
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                let fence = String(trimmed.prefix(3))
                let lang = trimmed.dropFirst(3).trimmingCharacters(in: .whitespaces).lowercased()
                i += 1
                var body: [String] = []
                var closed = false
                while i < lines.count {
                    if lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                        closed = true
                        i += 1
                        break
                    }
                    body.append(lines[i])
                    i += 1
                }
                let text = body.joined(separator: "\n")
                if lang == "chart" {
                    if !closed && live {
                        blocks.append(.pendingChart)
                    } else if let spec = ChartSpec.parse(text) {
                        blocks.append(.chart(spec))
                    } else {
                        blocks.append(.code(language: "json", text: text))
                    }
                } else if lang == "math" {
                    blocks.append(.math(text: prettifyTex(text)))
                } else {
                    blocks.append(.code(language: lang, text: text))
                }
                continue
            }

            // Display math ($$ ... $$ or \[ ... \])
            if trimmed.hasPrefix("$$") || trimmed.hasPrefix("\\[") {
                let open = trimmed.hasPrefix("$$") ? "$$" : "\\["
                let close = open == "$$" ? "$$" : "\\]"
                let after = String(trimmed.dropFirst(2))
                if let endRange = after.range(of: close), !after.isEmpty {
                    let expr = String(after[..<endRange.lowerBound]).trimmingCharacters(in: .whitespaces)
                    blocks.append(.math(text: prettifyTex(expr)))
                    i += 1
                    continue
                }
                var body: [String] = after.isEmpty ? [] : [after]
                i += 1
                while i < lines.count {
                    let cur = lines[i]
                    if let r = cur.range(of: close) {
                        let before = String(cur[..<r.lowerBound]).trimmingCharacters(in: .whitespaces)
                        if !before.isEmpty { body.append(before) }
                        i += 1
                        break
                    }
                    body.append(cur)
                    i += 1
                }
                blocks.append(.math(text: prettifyTex(body.joined(separator: "\n"))))
                continue
            }

            // Horizontal rule
            if trimmed.count >= 3 && (trimmed.allSatisfy({ $0 == "-" || $0 == " " })
                || trimmed.allSatisfy({ $0 == "*" || $0 == " " })
                || trimmed.allSatisfy({ $0 == "_" || $0 == " " }))
                && trimmed.filter({ $0 != " " }).count >= 3 {
                blocks.append(.rule)
                i += 1
                continue
            }

            // Heading
            if let heading = parseHeading(trimmed) {
                blocks.append(heading)
                i += 1
                continue
            }

            // Table
            if line.contains("|") && i + 1 < lines.count && isTableSeparator(lines[i + 1]) {
                let headers = splitTableRow(line)
                i += 2
                var rows: [[String]] = []
                while i < lines.count && lines[i].contains("|") && !lines[i].trimmingCharacters(in: .whitespaces).isEmpty {
                    rows.append(splitTableRow(lines[i]))
                    i += 1
                }
                blocks.append(.table(headers: headers, rows: rows))
                continue
            }

            // Blockquote
            if trimmed.hasPrefix(">") {
                var quoteLines: [String] = []
                while i < lines.count && lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(">") {
                    var q = lines[i].trimmingCharacters(in: .whitespaces)
                    q.removeFirst()
                    if q.hasPrefix(" ") { q.removeFirst() }
                    quoteLines.append(q)
                    i += 1
                }
                blocks.append(.quote(text: quoteLines.joined(separator: "\n")))
                continue
            }

            // List
            if let (ordered, firstItem) = parseListItem(line) {
                var items = [firstItem]
                i += 1
                while i < lines.count, let (o, item) = parseListItem(lines[i]), o == ordered {
                    items.append(item)
                    i += 1
                }
                blocks.append(.list(ordered: ordered, items: items))
                continue
            }

            // Paragraph
            var para: [String] = [line]
            i += 1
            while i < lines.count {
                let next = lines[i]
                let nt = next.trimmingCharacters(in: .whitespaces)
                if nt.isEmpty || nt.hasPrefix("```") || nt.hasPrefix("~~~") || nt.hasPrefix("$$")
                    || nt.hasPrefix("\\[") || nt.hasPrefix(">") || parseHeading(nt) != nil
                    || parseListItem(next) != nil
                    || (next.contains("|") && i + 1 < lines.count && isTableSeparator(lines[i + 1])) {
                    break
                }
                para.append(next)
                i += 1
            }
            blocks.append(.paragraph(text: para.joined(separator: "\n")))
        }

        return blocks
    }

    private static func parseHeading(_ line: String) -> MarkdownBlock? {
        var level = 0
        for ch in line {
            if ch == "#" { level += 1 } else { break }
        }
        guard (1...6).contains(level) else { return nil }
        let rest = line.dropFirst(level)
        guard rest.hasPrefix(" ") else { return nil }
        return .heading(level: level, text: String(rest.dropFirst()).trimmingCharacters(in: .whitespaces))
    }

    private static func parseListItem(_ line: String) -> (Bool, String)? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        if trimmed.hasPrefix("- ") || trimmed.hasPrefix("* ") || trimmed.hasPrefix("+ ") {
            return (false, String(trimmed.dropFirst(2)))
        }
        var digits = 0
        for ch in trimmed {
            if ch.isNumber { digits += 1 } else { break }
        }
        if digits > 0 {
            let after = trimmed.dropFirst(digits)
            if after.hasPrefix(". ") || after.hasPrefix(") ") {
                return (true, String(after.dropFirst(2)))
            }
        }
        return nil
    }

    private static func isTableSeparator(_ line: String) -> Bool {
        let t = line.trimmingCharacters(in: .whitespaces)
        guard t.contains("-") else { return false }
        return t.allSatisfy { "|-: ".contains($0) }
    }

    private static func splitTableRow(_ line: String) -> [String] {
        var t = line.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("|") { t.removeFirst() }
        if t.hasSuffix("|") { t.removeLast() }
        return t.components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) }
    }

    private static let texReplacements: [(String, String)] = [
        ("\\alpha", "\u{03B1}"), ("\\beta", "\u{03B2}"), ("\\gamma", "\u{03B3}"),
        ("\\delta", "\u{03B4}"), ("\\epsilon", "\u{03B5}"), ("\\theta", "\u{03B8}"),
        ("\\lambda", "\u{03BB}"), ("\\mu", "\u{03BC}"), ("\\pi", "\u{03C0}"),
        ("\\sigma", "\u{03C3}"), ("\\omega", "\u{03C9}"), ("\\Delta", "\u{0394}"),
        ("\\Sigma", "\u{03A3}"), ("\\Omega", "\u{03A9}"), ("\\times", "\u{00D7}"),
        ("\\cdot", "\u{00B7}"), ("\\pm", "\u{00B1}"), ("\\neq", "\u{2260}"),
        ("\\leq", "\u{2264}"), ("\\geq", "\u{2265}"), ("\\approx", "\u{2248}"),
        ("\\infty", "\u{221E}"), ("\\to", "\u{2192}"), ("\\rightarrow", "\u{2192}"),
        ("\\leftarrow", "\u{2190}"), ("\\sum", "\u{2211}"), ("\\int", "\u{222B}"),
        ("\\sqrt", "\u{221A}"),
    ]

    /// Replaces common LaTeX symbols with readable Unicode for native SwiftUI display.
    public static func prettifyTex(_ src: String) -> String {
        guard src.contains("\\") else { return src }
        var out = src
        for (k, v) in texReplacements {
            out = out.replacingOccurrences(of: k, with: v)
        }
        return out
    }

    private static let parenMathRegex = try? NSRegularExpression(pattern: #"\\\((.+?)\\\)"#)
    private static let dollarMathRegex = try? NSRegularExpression(
        pattern: #"(?<![\\$])\$([^\s$][^$\n]*?[^\s$]|[^\s$\d])\$(?!\d)"#
    )

    /// Applies inline math substitution outside backtick code spans so shell variables like `$HOME` stay intact.
    public static func replaceInlineMath(_ src: String) -> String {
        guard src.contains("$") || src.contains("\\(") else { return src }
        guard src.contains("`") else { return replaceMathInPlainSegment(src) }

        var result = ""
        var segmentStart = src.startIndex
        var idx = src.startIndex

        while idx < src.endIndex {
            if src[idx] == "`" {
                var tickEnd = idx
                var ticks = 0
                while tickEnd < src.endIndex && src[tickEnd] == "`" {
                    ticks += 1
                    tickEnd = src.index(after: tickEnd)
                }
                if let closeRange = findClosingBackticks(in: src, from: tickEnd, count: ticks) {
                    if segmentStart < idx {
                        result += replaceMathInPlainSegment(String(src[segmentStart..<idx]))
                    }
                    result += String(src[idx..<closeRange.upperBound])
                    idx = closeRange.upperBound
                    segmentStart = idx
                    continue
                } else {
                    idx = tickEnd
                    continue
                }
            }
            idx = src.index(after: idx)
        }

        if segmentStart < src.endIndex {
            result += replaceMathInPlainSegment(String(src[segmentStart..<src.endIndex]))
        }
        return result
    }

    private static func findClosingBackticks(in src: String, from start: String.Index, count: Int) -> Range<String.Index>? {
        var idx = start
        while idx < src.endIndex {
            if src[idx] == "`" {
                var end = idx
                var n = 0
                while end < src.endIndex && src[end] == "`" {
                    n += 1
                    end = src.index(after: end)
                }
                if n == count {
                    return idx..<end
                }
                idx = end
            } else {
                idx = src.index(after: idx)
            }
        }
        return nil
    }

    private static func replaceMathInPlainSegment(_ src: String) -> String {
        guard src.contains("$") || src.contains("\\(") else { return src }
        var out = src
        if let regex = parenMathRegex {
            let ns = out as NSString
            let matches = regex.matches(in: out, range: NSRange(location: 0, length: ns.length))
            for m in matches.reversed() {
                let inner = ns.substring(with: m.range(at: 1))
                out = (out as NSString).replacingCharacters(in: m.range, with: prettifyTex(inner))
            }
        }
        if let regex = dollarMathRegex {
            let ns = out as NSString
            let matches = regex.matches(in: out, range: NSRange(location: 0, length: ns.length))
            for m in matches.reversed() {
                let inner = ns.substring(with: m.range(at: 1))
                out = (out as NSString).replacingCharacters(in: m.range, with: prettifyTex(inner))
            }
        }
        return out
    }
}
