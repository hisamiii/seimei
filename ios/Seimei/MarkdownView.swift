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

    static func blocks(for text: String) -> [MarkdownBlock] {
        let key = text as NSString
        if let hit = cache.object(forKey: key) {
            return hit.blocks
        }
        let parsed = MarkdownParser.parse(text)
        cache.setObject(MarkdownBlocksBox(parsed), forKey: key)
        return parsed
    }
}

/// Native SwiftUI Markdown renderer matching Android's Markdown + Math rendering.
struct MarkdownView: View, Equatable {
    let text: String
    @Environment(\.tokens) private var t

    static func == (lhs: MarkdownView, rhs: MarkdownView) -> Bool {
        lhs.text == rhs.text
    }

    private var blocks: [MarkdownBlock] {
        MarkdownBlockCache.blocks(for: text)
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
