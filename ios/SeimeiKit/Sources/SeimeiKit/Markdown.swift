import Foundation

/// Block-level Markdown elements for seimei replies.
public enum MarkdownBlock: Equatable, Sendable {
    case heading(level: Int, text: String)
    case paragraph(text: String)
    case code(language: String, text: String)
    case math(text: String)
    case quote(text: String)
    case list(ordered: Bool, items: [String])
    case table(headers: [String], rows: [[String]])
    case rule
}

/// Parses seimei's reply Markdown into blocks (headings, code, math, tables, lists, quotes, paragraphs).
public enum MarkdownParser {
    public static func parse(_ input: String) -> [MarkdownBlock] {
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

            // Fenced code block
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                let fence = String(trimmed.prefix(3))
                let lang = trimmed.dropFirst(3).trimmingCharacters(in: .whitespaces).lowercased()
                i += 1
                var body: [String] = []
                while i < lines.count {
                    if lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                        i += 1
                        break
                    }
                    body.append(lines[i])
                    i += 1
                }
                let text = body.joined(separator: "\n")
                if lang == "math" {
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
