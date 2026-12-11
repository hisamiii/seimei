import Charts
import SeimeiKit
import SwiftUI
import UIKit

private final class MarkdownBlocksBox: NSObject {
    let blocks: [MarkdownBlock]
    init(_ blocks: [MarkdownBlock]) { self.blocks = blocks }
}

private enum MarkdownBlockCache {
    static let cache: NSCache<NSString, MarkdownBlocksBox> = {
        let c = NSCache<NSString, MarkdownBlocksBox>()
        c.countLimit = 256
        return c
    }()

    static func blocks(for text: String, live: Bool) -> [MarkdownBlock] {
        if live {
            return MarkdownParser.parse(text, live: true)
        }
        let key = text as NSString
        if let hit = cache.object(forKey: key) {
            return hit.blocks
        }
        let parsed = MarkdownParser.parse(text, live: false)
        cache.setObject(MarkdownBlocksBox(parsed), forKey: key)
        return parsed
    }
}

/// Native SwiftUI Markdown renderer matching Android's Markdown + Charts + Math rendering.
struct MarkdownView: View, Equatable {
    let text: String
    var live: Bool = false
    @Environment(\.tokens) private var t

    static func == (lhs: MarkdownView, rhs: MarkdownView) -> Bool {
        lhs.text == rhs.text && lhs.live == rhs.live
    }

    private var blocks: [MarkdownBlock] {
        MarkdownBlockCache.blocks(for: text, live: live)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                MarkdownBlockView(block: block)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .textSelection(.enabled)
    }
}

private struct MarkdownBlockView: View {
    let block: MarkdownBlock
    @Environment(\.tokens) private var t

    var body: some View {
        switch block {
        case .heading(let level, let text):
            headingView(level: level, text: text)
        case .paragraph(let text):
            inlineText(text)
                .font(.system(size: 16))
                .foregroundStyle(t.text)
                .lineSpacing(3)
                .lineLimit(nil)
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        case .code(let lang, let code):
            CodeBlockView(language: lang, code: code)
        case .chart(let spec):
            NativeChartView(spec: spec)
        case .pendingChart:
            pendingChartView
        case .math(let raw):
            mathBlockView(raw)
        case .quote(let text):
            quoteBlockView(text)
        case .list(let ordered, let items):
            listBlockView(ordered: ordered, items: items)
        case .table(let headers, let rows):
            TableBlockView(headers: headers, rows: rows)
        case .rule:
            Divider().overlay(t.containerHighest)
        }
    }

    private func headingView(level: Int, text: String) -> some View {
        let size: CGFloat = level == 1 ? 21 : (level == 2 ? 18 : 16)
        return inlineText(text)
            .font(.system(size: size, weight: .semibold))
            .foregroundStyle(t.text)
            .lineLimit(nil)
            .multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, level == 1 ? 4 : 2)
    }

    private var pendingChartView: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small).tint(t.primary)
            Text("Drawing chart\u{2026}")
                .font(.system(size: 13))
                .foregroundStyle(t.text3)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func mathBlockView(_ raw: String) -> some View {
        HorizontalScrollBox {
            Text(raw)
                .font(.system(size: 15, design: .serif))
                .foregroundStyle(t.text)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(t.container, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private func quoteBlockView(_ text: String) -> some View {
        HStack(alignment: .top, spacing: 10) {
            RoundedRectangle(cornerRadius: 2)
                .fill(t.primary.opacity(0.65))
                .frame(width: 3)
            inlineText(text)
                .font(.system(size: 15))
                .foregroundStyle(t.text2)
                .lineSpacing(3)
                .lineLimit(nil)
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 2)
    }

    private func listBlockView(ordered: Bool, items: [String]) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            ForEach(Array(items.enumerated()), id: \.offset) { idx, item in
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(ordered ? "\(idx + 1)." : "\u{2022}")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(t.text3)
                        .fixedSize()
                        .frame(minWidth: ordered ? 20 : 12, alignment: .trailing)
                    inlineText(item)
                        .font(.system(size: 16))
                        .foregroundStyle(t.text)
                        .lineSpacing(3)
                        .lineLimit(nil)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func inlineText(_ raw: String) -> Text {
        markdownInlineText(raw, tokens: t)
    }
}

private func markdownInlineText(_ raw: String, tokens t: Tokens) -> Text {
    let prepared = MarkdownParser.replaceInlineMath(raw)
    if var attr = try? AttributedString(
        markdown: prepared,
        options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
    ) {
        for run in attr.runs {
            if let intent = run.inlinePresentationIntent, intent.contains(.code) {
                attr[run.range].foregroundColor = t.primary
                attr[run.range].backgroundColor = t.containerHigh
                attr[run.range].font = .system(size: 14, design: .monospaced)
            } else if run.link != nil {
                attr[run.range].foregroundColor = t.primary
                attr[run.range].underlineStyle = .single
            }
        }
        return Text(attr)
    }
    return Text(prepared)
}

private struct CodeBlockView: View {
    let language: String
    let code: String
    @Environment(\.tokens) private var t
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language.isEmpty ? "code" : language)
                    .font(.caption.monospaced())
                    .foregroundStyle(t.text3)
                Spacer()
                Button {
                    UIPasteboard.general.string = code
                    withAnimation(Motion.snappy) { copied = true }
                    Task {
                        try? await Task.sleep(nanoseconds: 1_500_000_000)
                        withAnimation(Motion.snappy) { copied = false }
                    }
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        Text(copied ? "Copied" : "Copy")
                    }
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(copied ? t.ok : t.text2)
                    .padding(.horizontal, 8)
                    .frame(minHeight: 34)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            .padding(.leading, 12)
            .padding(.trailing, 4)
            .padding(.vertical, 2)
            .background(t.containerHigh)

            HorizontalScrollBox {
                Text(code)
                    .font(.system(size: 13, design: .monospaced))
                    .foregroundStyle(t.text)
                    .padding(12)
            }
        }
        .background(t.surfaceLowest)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(t.containerHighest, lineWidth: 1)
        )
    }
}

private struct TableBlockView: View {
    let headers: [String]
    let rows: [[String]]
    @Environment(\.tokens) private var t

    private var columnCount: Int {
        max(headers.count, rows.map(\.count).max() ?? 0)
    }

    var body: some View {
        let cols = columnCount
        HorizontalScrollBox {
            Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
                GridRow {
                    ForEach(0..<cols, id: \.self) { cIdx in
                        let text = cIdx < headers.count ? headers[cIdx] : ""
                        markdownInlineText(text, tokens: t)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(t.text)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .frame(minWidth: 80, alignment: .leading)
                    }
                }
                .background(t.containerHigh)

                ForEach(Array(rows.enumerated()), id: \.offset) { rIdx, row in
                    Divider()
                        .overlay(t.containerHighest)
                        .gridCellUnsizedAxes(.horizontal)
                    GridRow {
                        ForEach(0..<cols, id: \.self) { cIdx in
                            let cell = cIdx < row.count ? row[cIdx] : ""
                            markdownInlineText(cell, tokens: t)
                                .font(.system(size: 13))
                                .foregroundStyle(t.text2)
                                .padding(.horizontal, 12)
                                .padding(.vertical, 7)
                                .frame(minWidth: 80, alignment: .leading)
                        }
                    }
                    .background(rIdx.isMultiple(of: 2) ? t.container : t.surfaceLow)
                }
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(t.containerHighest, lineWidth: 1)
        )
    }
}

/// Horizontal ScrollView that reports its frame and active drag state so SwipeToReply ignores sideways table/code scrolling.
private struct HorizontalScrollBox<Content: View>: View {
    @ViewBuilder let content: () -> Content
    @State private var viewportWidth: CGFloat = 0
    @State private var contentWidth: CGFloat = 0
    @State private var activeScroll = false

    private var shouldExcludeSwipe: Bool {
        // Default to excluded until measured so a drag on the first layout pass cannot hijack scrolling.
        viewportWidth <= 0 || contentWidth <= 0 || contentWidth > viewportWidth + 1
    }

    var body: some View {
        scrollView
            .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
            .background {
                GeometryReader { outer in
                    Color.clear
                        .onAppear { viewportWidth = outer.size.width }
                        .onChange(of: outer.size.width) { _, w in viewportWidth = w }
                        .preference(
                            key: HorizontalScrollExclusionKey.self,
                            value: shouldExcludeSwipe ? [outer.frame(in: SwipeToReplySpace.space)] : []
                        )
                }
            }
            .preference(key: HorizontalScrollActiveKey.self, value: activeScroll)
    }

    @ViewBuilder
    private var scrollView: some View {
        let base = ScrollView(.horizontal, showsIndicators: false) {
            content()
                .background {
                    GeometryReader { inner in
                        Color.clear
                            .onAppear { contentWidth = inner.size.width }
                            .onChange(of: inner.size.width) { _, w in contentWidth = w }
                    }
                }
        }
        if #available(iOS 18.0, *) {
            base.onScrollPhaseChange { _, phase in
                activeScroll = phase == .tracking || phase == .interacting
            }
        } else {
            base
        }
    }
}

// MARK: - Native Charts (all 10 kinds)

private struct ChartPoint: Identifiable {
    let id: String
    let series: String
    let x: String
    let y: Double
}

struct NativeChartView: View {
    let spec: ChartSpec
    @Environment(\.tokens) private var t

    private var points: [ChartPoint] {
        var result: [ChartPoint] = []
        for (sIdx, s) in spec.series.enumerated() {
            for (xIdx, label) in spec.x.enumerated() where xIdx < s.values.count {
                if let val = s.values[xIdx] {
                    result.append(ChartPoint(id: "\(sIdx)-\(xIdx)", series: s.name, x: label, y: val))
                }
            }
        }
        return result
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title = spec.title, !title.isEmpty {
                HStack(alignment: .firstTextBaseline) {
                    Text(title)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(t.text)
                    Spacer()
                    if let unit = spec.unit, !unit.isEmpty {
                        Text(unit)
                            .font(.caption.monospaced())
                            .foregroundStyle(t.text3)
                    }
                }
            }

            if let err = spec.error {
                Text("This chart didn't draw: \(err)")
                    .font(.system(size: 13))
                    .foregroundStyle(t.text3)
            } else {
                chartBody
            }
        }
        .padding(14)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    @ViewBuilder
    private var chartBody: some View {
        switch spec.kind {
        case "meter" where !spec.meters.isEmpty:
            MeterChartBody(meters: spec.meters, unit: spec.unit)
        case "bar" where !points.isEmpty:
            BarChartBody(points: points, horizontal: spec.horizontal, stacked: spec.stacked, refs: spec.refs, palette: t.chartPalette)
        case "line" where !points.isEmpty:
            LineChartBody(points: points, refs: spec.refs, palette: t.chartPalette)
        case "scatter" where !spec.scatter.isEmpty:
            ScatterChartBody(series: spec.scatter, xName: spec.xName, yName: spec.yName, palette: t.chartPalette)
        case "range" where !spec.ranges.isEmpty:
            RangeChartBody(ranges: spec.ranges, unit: spec.unit, markName: spec.markName)
        case "matrix":
            if let m = spec.matrix {
                MatrixChartBody(data: m)
            } else {
                fallbackView
            }
        case "compare":
            if let c = spec.compare {
                CompareChartBody(data: c)
            } else {
                fallbackView
            }
        case "calendar" where !spec.calendar.isEmpty:
            CalendarChartBody(days: spec.calendar)
        case "timeline" where !spec.timeline.isEmpty:
            TimelineChartBody(events: spec.timeline)
        case "treemap" where !spec.treemap.isEmpty:
            TreemapChartBody(items: spec.treemap, unit: spec.unit)
        default:
            fallbackView
        }
    }

    private var fallbackView: some View {
        Text("Chart (\(spec.kind))")
            .font(.caption)
            .foregroundStyle(t.text3)
    }
}

private struct MeterChartBody: View {
    let meters: [ChartSpec.MeterItem]
    let unit: String?
    @Environment(\.tokens) private var t

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(meters.enumerated()), id: \.offset) { _, m in
                let pct = min(max(m.value / m.max, 0), 1)
                let unitSuffix = unit.map { " \($0)" } ?? ""
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(m.label)
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(t.text)
                        Spacer()
                        Text("\(formatNum(m.value)) / \(formatNum(m.max))\(unitSuffix)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(m.over ? t.error : t.text2)
                    }
                    GeometryReader { geo in
                        ZStack(alignment: .leading) {
                            Capsule().fill(t.containerHigh)
                            Capsule()
                                .fill(m.over ? t.error : t.primary)
                                .frame(width: max(4, geo.size.width * pct))
                        }
                    }
                    .frame(height: 8)
                }
            }
        }
    }
}

private struct BarChartBody: View {
    let points: [ChartPoint]
    let horizontal: Bool
    let stacked: Bool
    let refs: [ChartSpec.RefLine]
    let palette: [Color]
    @Environment(\.tokens) private var t

    var body: some View {
        if horizontal {
            let rowCount = stacked ? Set(points.map(\.x)).count : points.count
            Chart {
                ForEach(points) { pt in
                    if stacked {
                        BarMark(
                            x: .value("Value", pt.y),
                            y: .value("Category", pt.x)
                        )
                        .foregroundStyle(by: .value("Series", pt.series))
                        .cornerRadius(3)
                    } else {
                        BarMark(
                            x: .value("Value", pt.y),
                            y: .value("Category", pt.x)
                        )
                        .foregroundStyle(by: .value("Series", pt.series))
                        .position(by: .value("Series", pt.series))
                        .cornerRadius(4)
                    }
                }
                ForEach(Array(refs.enumerated()), id: \.offset) { _, ref in
                    RuleMark(x: .value(ref.label, ref.value))
                        .lineStyle(StrokeStyle(lineWidth: 1.2, dash: [4, 4]))
                        .foregroundStyle(t.warn)
                        .annotation(position: .top, alignment: .leading) {
                            if !ref.label.isEmpty {
                                Text(ref.label)
                                    .font(.system(size: 10, weight: .medium))
                                    .foregroundStyle(t.warn)
                            }
                        }
                }
            }
            .chartForegroundStyleScale(range: palette)
            .frame(height: CGFloat(max(140, min(320, rowCount * 34))))
        } else {
            Chart {
                ForEach(points) { pt in
                    if stacked {
                        BarMark(
                            x: .value("X", pt.x),
                            y: .value("Y", pt.y)
                        )
                        .foregroundStyle(by: .value("Series", pt.series))
                        .cornerRadius(3)
                    } else {
                        BarMark(
                            x: .value("X", pt.x),
                            y: .value("Y", pt.y)
                        )
                        .foregroundStyle(by: .value("Series", pt.series))
                        .position(by: .value("Series", pt.series))
                        .cornerRadius(4)
                    }
                }
                ForEach(Array(refs.enumerated()), id: \.offset) { _, ref in
                    RuleMark(y: .value(ref.label, ref.value))
                        .lineStyle(StrokeStyle(lineWidth: 1.2, dash: [4, 4]))
                        .foregroundStyle(t.warn)
                        .annotation(position: .top, alignment: .trailing) {
                            if !ref.label.isEmpty {
                                Text(ref.label)
                                    .font(.system(size: 10, weight: .medium))
                                    .foregroundStyle(t.warn)
                            }
                        }
                }
            }
            .chartForegroundStyleScale(range: palette)
            .frame(height: 190)
        }
    }
}

private struct LineChartBody: View {
    let points: [ChartPoint]
    let refs: [ChartSpec.RefLine]
    let palette: [Color]
    @Environment(\.tokens) private var t

    var body: some View {
        Chart {
            ForEach(points) { pt in
                LineMark(
                    x: .value("X", pt.x),
                    y: .value("Y", pt.y)
                )
                .foregroundStyle(by: .value("Series", pt.series))
                .interpolationMethod(.catmullRom)
                PointMark(
                    x: .value("X", pt.x),
                    y: .value("Y", pt.y)
                )
                .foregroundStyle(by: .value("Series", pt.series))
                .symbolSize(24)
            }
            ForEach(Array(refs.enumerated()), id: \.offset) { _, ref in
                RuleMark(y: .value(ref.label, ref.value))
                    .lineStyle(StrokeStyle(lineWidth: 1.2, dash: [5, 4]))
                    .foregroundStyle(t.warn)
                    .annotation(position: .top, alignment: .trailing) {
                        if !ref.label.isEmpty {
                            Text(ref.label)
                                .font(.system(size: 10, weight: .medium))
                                .foregroundStyle(t.warn)
                        }
                    }
            }
        }
        .chartForegroundStyleScale(range: palette)
        .frame(height: 190)
    }
}

private struct ScatterChartBody: View {
    let series: [ChartSpec.ScatterSeries]
    let xName: String?
    let yName: String?
    let palette: [Color]
    @Environment(\.tokens) private var t

    private struct FlatPoint: Identifiable {
        let id: String
        let series: String
        let x: Double
        let y: Double
        let label: String?
    }

    private var flat: [FlatPoint] {
        var out: [FlatPoint] = []
        for (si, s) in series.enumerated() {
            for (pi, p) in s.points.enumerated() {
                out.append(FlatPoint(id: "\(si)-\(pi)", series: s.name, x: p.x, y: p.y, label: p.label))
            }
        }
        return out
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Chart(flat) { pt in
                PointMark(x: .value(xName ?? "X", pt.x), y: .value(yName ?? "Y", pt.y))
                    .foregroundStyle(by: .value("Series", pt.series))
                    .symbolSize(50)
                    .annotation(position: .top) {
                        if let lbl = pt.label {
                            Text(lbl).font(.system(size: 10)).foregroundStyle(t.text2)
                        }
                    }
            }
            .chartForegroundStyleScale(range: palette)
            .frame(height: 190)
            if xName != nil || yName != nil {
                Text([xName, yName].compactMap { $0 }.joined(separator: " vs "))
                    .font(.caption2)
                    .foregroundStyle(t.text3)
            }
        }
    }
}

private struct RangeChartBody: View {
    let ranges: [ChartSpec.RangeItem]
    let unit: String?
    let markName: String?
    @Environment(\.tokens) private var t

    var body: some View {
        let minVal = ranges.map(\.low).min() ?? 0
        let maxVal = ranges.map(\.high).max() ?? 1
        let span = max(0.001, maxVal - minVal)
        let u = unit ?? ""
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(ranges.enumerated()), id: \.offset) { _, r in
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(r.label).font(.system(size: 13, weight: .medium)).foregroundStyle(t.text)
                        Spacer()
                        let markStr = r.mark.map { " (\((markName ?? "mid")): \(u)\(formatNum($0)))" } ?? ""
                        Text("\(u)\(formatNum(r.low))-\(u)\(formatNum(r.high))\(markStr)")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(t.text2)
                    }
                    GeometryReader { geo in
                        let w = geo.size.width
                        let x0 = CGFloat((r.low - minVal) / span) * w
                        let x1 = CGFloat((r.high - minVal) / span) * w
                        ZStack(alignment: .leading) {
                            Capsule().fill(t.containerHigh).frame(height: 6)
                            Capsule()
                                .fill(t.primary.opacity(0.65))
                                .frame(width: max(8, x1 - x0), height: 8)
                                .offset(x: min(max(0, x0), max(0, w - 8)))
                            if let m = r.mark {
                                let xm = CGFloat((m - minVal) / span) * w
                                Circle()
                                    .fill(t.primary)
                                    .frame(width: 11, height: 11)
                                    .offset(x: min(max(0, xm - 5.5), max(0, w - 11)))
                            }
                        }
                    }
                    .frame(height: 12)
                }
            }
        }
    }
}

private struct MatrixChartBody: View {
    let data: ChartSpec.MatrixData
    @Environment(\.tokens) private var t

    var body: some View {
        let bestPerCol = data.columns.enumerated().map { cIdx, col in
            bestRow(col: cIdx, lower: col.lowerIsBetter)
        }
        HorizontalScrollBox {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text("").frame(width: 96, alignment: .leading)
                    ForEach(Array(data.columns.enumerated()), id: \.offset) { _, col in
                        Text(col.unit.map { "\(col.name) (\($0))" } ?? col.name)
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(t.text2)
                            .frame(width: 74, alignment: .trailing)
                    }
                }
                ForEach(Array(data.rows.enumerated()), id: \.offset) { rIdx, rowName in
                    HStack(spacing: 4) {
                        Text(rowName)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(t.text)
                            .lineLimit(1)
                            .frame(width: 96, alignment: .leading)
                        let vals = rIdx < data.values.count ? data.values[rIdx] : []
                        ForEach(Array(data.columns.enumerated()), id: \.offset) { cIdx, _ in
                            let val = cIdx < vals.count ? vals[cIdx] : nil
                            let isBest = bestPerCol[cIdx] == rIdx
                            Text(val.map(formatNum) ?? "-")
                                .font(.system(size: 12, weight: isBest ? .semibold : .regular).monospacedDigit())
                                .foregroundStyle(isBest ? t.onPrimaryContainer : t.text2)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 5)
                                .frame(width: 74, alignment: .trailing)
                                .background(
                                    isBest ? t.primaryContainer : t.containerHigh,
                                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                                )
                        }
                    }
                }
            }
        }
    }

    private func bestRow(col: Int, lower: Bool) -> Int? {
        var bestIdx: Int?
        var bestVal: Double?
        for r in 0..<data.values.count where col < data.values[r].count {
            guard let v = data.values[r][col] else { continue }
            if let bv = bestVal {
                if (lower && v < bv) || (!lower && v > bv) {
                    bestVal = v
                    bestIdx = r
                }
            } else {
                bestVal = v
                bestIdx = r
            }
        }
        return bestIdx
    }
}

private struct CompareChartBody: View {
    let data: ChartSpec.CompareData
    @Environment(\.tokens) private var t

    var body: some View {
        HorizontalScrollBox {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    Text("").frame(width: 96, alignment: .leading)
                    ForEach(Array(data.columns.enumerated()), id: \.offset) { _, c in
                        Text(c)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(t.text)
                            .frame(width: 110, alignment: .leading)
                    }
                }
                .padding(.bottom, 4)
                ForEach(Array(data.rows.enumerated()), id: \.offset) { _, row in
                    HStack(spacing: 4) {
                        Text(row.label)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(t.text3)
                            .frame(width: 96, alignment: .leading)
                        ForEach(Array(data.columns.enumerated()), id: \.offset) { cIdx, _ in
                            let val = cIdx < row.values.count ? (row.values[cIdx] ?? "-") : "-"
                            let best = row.best == cIdx
                            Text(val)
                                .font(.system(size: 12, weight: best ? .semibold : .regular))
                                .foregroundStyle(best ? t.onPrimaryContainer : t.text)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 6)
                                .frame(width: 110, alignment: .leading)
                                .background(
                                    best ? t.primaryContainer : t.containerHigh,
                                    in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                                )
                        }
                    }
                }
            }
        }
    }
}

private struct CalendarChartBody: View {
    let days: [ChartSpec.CalendarDay]
    @Environment(\.tokens) private var t

    var body: some View {
        let maxV = max(1, days.map(\.value).max() ?? 1)
        let recent = Array(days.prefix(84).reversed())
        let cols = Array(repeating: GridItem(.fixed(11), spacing: 3), count: 12)
        HorizontalScrollBox {
            LazyVGrid(columns: cols, spacing: 3) {
                ForEach(Array(recent.enumerated()), id: \.offset) { _, d in
                    let alpha = d.value <= 0 ? 0.12 : (0.25 + 0.75 * min(1, d.value / maxV))
                    RoundedRectangle(cornerRadius: 2.5)
                        .fill(d.value <= 0 ? t.containerHigh : t.primary.opacity(alpha))
                        .frame(width: 11, height: 11)
                }
            }
            .padding(.vertical, 2)
        }
    }
}

private struct TimelineChartBody: View {
    let events: [ChartSpec.TimelineEvent]
    @Environment(\.tokens) private var t

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(events.enumerated()), id: \.offset) { _, ev in
                HStack(spacing: 8) {
                    Circle()
                        .fill(t.projectTint(ev.lane.isEmpty ? ev.label : ev.lane))
                        .frame(width: 8, height: 8)
                    Text(ev.label)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(t.text)
                    if !ev.lane.isEmpty {
                        Text(ev.lane)
                            .font(.caption2)
                            .foregroundStyle(t.text3)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(t.containerHigh, in: Capsule())
                    }
                    Spacer()
                    Text(ev.end.map { "\(ev.date) -> \($0)" } ?? ev.date)
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(t.text3)
                }
            }
        }
    }
}

private struct TreemapChartBody: View {
    let items: [ChartSpec.TreemapItem]
    let unit: String?
    @Environment(\.tokens) private var t

    var body: some View {
        let sorted = items.sorted { $0.value > $1.value }
        let total = max(0.001, sorted.reduce(0) { $0 + $1.value })
        let u = unit.map { " \($0)" } ?? ""
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(sorted.enumerated()), id: \.offset) { idx, item in
                let pct = item.value / total
                HStack(spacing: 8) {
                    Text(item.label)
                        .font(.system(size: 12, design: .monospaced))
                        .foregroundStyle(t.text)
                        .lineLimit(1)
                        .frame(width: 120, alignment: .leading)
                    GeometryReader { geo in
                        ZStack(alignment: .leading) {
                            RoundedRectangle(cornerRadius: 5).fill(t.containerHigh)
                            RoundedRectangle(cornerRadius: 5)
                                .fill(t.chartPalette[idx % t.chartPalette.count])
                                .frame(width: max(6, geo.size.width * pct))
                        }
                    }
                    .frame(height: 14)
                    Text("\(formatNum(item.value))\(u)")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(t.text2)
                        .frame(width: 62, alignment: .trailing)
                }
            }
        }
    }
}

private func formatNum(_ value: Double) -> String {
    value == floor(value) ? "\(Int(value))" : String(format: "%.1f", value)
}
