import ActivityKit
import SeimeiKit
import SwiftUI
import WidgetKit

/// Dynamic Island and Lock Screen Live Activity for active turns, agents, and waiting approvals.
struct SeimeiLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: SeimeiActivityAttributes.self) { context in
            LockScreenActivityView(state: context.state)
                .widgetURL(context.state.route.url)
                .activityBackgroundTint(ActivityPalette.lockScreenSurface)
                .activitySystemActionForegroundColor(.white)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) { ExpandedLeadingView(state: context.state) }
                DynamicIslandExpandedRegion(.trailing) { ExpandedTrailingView(state: context.state) }
                DynamicIslandExpandedRegion(.bottom) { ExpandedBottomView(state: context.state) }
            } compactLeading: {
                CompactLeadingView(state: context.state)
            } compactTrailing: {
                CompactTrailingView(state: context.state)
            } minimal: {
                MinimalActivityView(state: context.state)
            }
            .widgetURL(context.state.route.url)
            .keylineTint(ActivityPalette.accent(for: context.state.phase))
        }
    }
}

private enum ActivityPalette {
    static let running = Color(red: 0.796, green: 0.651, blue: 0.969)
    static let waiting = Color(red: 0.980, green: 0.702, blue: 0.340)
    static let done = Color(red: 0.651, green: 0.890, blue: 0.631)
    static let failed = Color(red: 0.953, green: 0.545, blue: 0.659)
    static let lockScreenSurface = Color(red: 0.118, green: 0.118, blue: 0.180).opacity(0.90)

    static func accent(for phase: LiveActivityPhase) -> Color {
        switch phase { case .running: running; case .waiting: waiting; case .done: done; case .failed: failed }
    }
    static func iconName(for phase: LiveActivityPhase) -> String {
        switch phase { case .running: "bolt.fill"; case .waiting: "exclamationmark.circle.fill"; case .done: "checkmark.circle.fill"; case .failed: "exclamationmark.triangle.fill" }
    }
    static func terminalLabel(for phase: LiveActivityPhase) -> String { phase == .failed ? "Failed" : "Done" }
}

// MARK: - Shared Live Activity Subviews

private struct CompactProgressRing: View {
    let fraction: Double
    let color: Color
    var size: CGFloat = 16
    var lineWidth: CGFloat = 2.2
    var label: String? = nil

    var body: some View {
        ZStack {
            Circle().stroke(color.opacity(0.24), lineWidth: lineWidth)
            Circle().trim(from: 0, to: min(1.0, max(0.08, fraction)))
                .stroke(color, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round)).rotationEffect(.degrees(-90))
            if let label, !label.isEmpty {
                Text(label).font(.system(size: 8, weight: .bold).monospacedDigit()).foregroundStyle(color).lineLimit(1).minimumScaleFactor(0.7)
            } else {
                Circle().fill(color).frame(width: 4, height: 4)
            }
        }
        .frame(width: size, height: size)
    }
}

private struct ActivityProgressBar: View {
    let state: SeimeiActivityAttributes.ContentState
    let color: Color
    let labelColor: Color

    var body: some View {
        if let fraction = state.progressFraction {
            HStack(spacing: 8) {
                ProgressView(value: min(1.0, max(0.0, state.phase == .running ? max(0.06, fraction) : fraction)), total: 1.0)
                    .progressViewStyle(.linear).tint(color)
                if let label = state.progressLabel, !label.isEmpty {
                    Text(label).font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(labelColor).lineLimit(1).fixedSize()
                }
            }
        }
    }
}

private struct ActivityPill: View {
    let text: String
    let fg: Color
    let bg: Color
    var fontSize: CGFloat = 11
    var hPad: CGFloat = 7
    var vPad: CGFloat = 2
    var icon: String? = nil

    var body: some View {
        HStack(spacing: 4) {
            if let icon { Image(systemName: icon).font(.system(size: fontSize, weight: .semibold)) }
            Text(text).font(.system(size: fontSize, weight: .semibold).monospacedDigit()).lineLimit(1)
        }
        .foregroundStyle(fg).fixedSize().padding(.horizontal, hPad).padding(.vertical, vPad).background(bg, in: Capsule())
    }
}

private struct ActivityTimer: View {
    let state: SeimeiActivityAttributes.ContentState
    let defaultColor: Color
    var font: Font = .caption.weight(.semibold).monospacedDigit()
    var minWidth: CGFloat = 34
    var maxWidth: CGFloat = 52

    var body: some View {
        Text(state.startedAt, style: .timer)
            .font(font).foregroundStyle(state.needsApproval ? ActivityPalette.accent(for: state.phase) : defaultColor)
            .lineLimit(1).minimumScaleFactor(0.8).multilineTextAlignment(.trailing)
            .frame(minWidth: minWidth, maxWidth: maxWidth, alignment: .trailing)
    }
}

private struct TerminalStatusText: View {
    let state: SeimeiActivityAttributes.ContentState
    let durationColor: Color
    var body: some View {
        HStack(spacing: 4) {
            if let dur = state.finishedDurationText {
                Text(dur).font(.caption.weight(.medium).monospacedDigit()).foregroundStyle(durationColor).lineLimit(1).fixedSize()
            }
            Text(ActivityPalette.terminalLabel(for: state.phase))
                .font(.caption.weight(.semibold)).foregroundStyle(ActivityPalette.accent(for: state.phase)).lineLimit(1).fixedSize()
        }
    }
}

private struct TaskRowView: View {
    let item: LiveActivityTaskItem
    let primaryColor: Color
    let secondaryColor: Color

    var body: some View {
        let itemColor = ActivityPalette.accent(for: item.phase)
        HStack(spacing: 6) {
            Image(systemName: ActivityPalette.iconName(for: item.phase)).font(.system(size: 9, weight: .semibold))
                .foregroundStyle(itemColor).frame(width: 10)
            Text(item.name).font(.caption.weight(.semibold)).foregroundStyle(primaryColor).lineLimit(1).truncationMode(.tail)
            if !item.detail.isEmpty {
                Spacer(minLength: 6)
                Text(item.detail).font(.caption2).foregroundStyle(item.phase == .waiting ? ActivityPalette.waiting : secondaryColor)
                    .lineLimit(1).truncationMode(.tail)
            }
            if let badge = item.stepBadge {
                if item.detail.isEmpty { Spacer(minLength: 6) }
                Text(badge).font(.system(size: 10, weight: .semibold).monospacedDigit()).foregroundStyle(itemColor).lineLimit(1).fixedSize()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

// MARK: - Dynamic Island Regions

private struct CompactLeadingView: View {
    let state: SeimeiActivityAttributes.ContentState
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        Group {
            if state.phase == .running, let f = state.progressFraction { CompactProgressRing(fraction: f, color: color) }
            else { Image(systemName: ActivityPalette.iconName(for: state.phase)).font(.system(size: 13, weight: .semibold)).foregroundStyle(color) }
        }
        .padding(.leading, 2)
    }
}

private struct CompactTrailingView: View {
    let state: SeimeiActivityAttributes.ContentState
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        HStack(spacing: 4) {
            if state.phase.isTerminal {
                Text(ActivityPalette.terminalLabel(for: state.phase)).font(.caption2.weight(.semibold)).foregroundStyle(color).lineLimit(1).fixedSize()
            } else {
                ActivityTimer(state: state, defaultColor: .primary, font: .caption2.weight(.semibold).monospacedDigit(), minWidth: 28, maxWidth: 44)
                if let badge = state.compactProgressBadge ?? (state.totalItemCount > 1 ? "\(state.totalItemCount)" : nil) {
                    ActivityPill(text: badge, fg: .black, bg: color, fontSize: 10, hPad: 5, vPad: 1)
                }
            }
        }
        .padding(.trailing, 2)
    }
}

private struct MinimalActivityView: View {
    let state: SeimeiActivityAttributes.ContentState
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase), count = state.totalItemCount
        if state.phase == .running, let f = state.progressFraction {
            CompactProgressRing(fraction: f, color: color, size: 17, lineWidth: 2.0, label: count > 1 ? "\(count)" : nil)
        } else if state.phase == .running && count > 1 {
            Text("\(count)").font(.caption2.weight(.bold).monospacedDigit()).foregroundStyle(color).lineLimit(1).minimumScaleFactor(0.8)
        } else {
            Image(systemName: ActivityPalette.iconName(for: state.phase)).font(.system(size: 13, weight: .semibold)).foregroundStyle(color)
        }
    }
}

private struct ExpandedLeadingView: View {
    let state: SeimeiActivityAttributes.ContentState
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        Group {
            if state.needsApproval {
                ActivityPill(text: state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs OK", fg: .black, bg: color, hPad: 8, vPad: 3, icon: ActivityPalette.iconName(for: .waiting))
            } else {
                HStack(spacing: 6) {
                    ZStack {
                        Circle().fill(color.opacity(0.20)).frame(width: 22, height: 22)
                        Image(systemName: ActivityPalette.iconName(for: state.phase)).font(.system(size: 11, weight: .semibold)).foregroundStyle(color)
                    }
                    Text("seimei").font(.caption.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                }
            }
        }
        .padding(.leading, 4)
    }
}

private struct ExpandedTrailingView: View {
    let state: SeimeiActivityAttributes.ContentState
    private var activePillText: String? {
        if let ratio = state.compactProgressBadge { return ratio }
        let total = state.totalItemCount
        if total > 2 || (state.runningCount > 1 && state.items.count <= 1) { return "\(total)" }
        return state.completedSteps > 0 ? "\(state.completedSteps) step\(state.completedSteps == 1 ? "" : "s")" : nil
    }
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        HStack(spacing: 5) {
            if state.phase.isTerminal {
                TerminalStatusText(state: state, durationColor: .secondary)
            } else {
                if let pill = activePillText { ActivityPill(text: pill, fg: color, bg: color.opacity(0.18), hPad: 6, vPad: 2) }
                ActivityTimer(state: state, defaultColor: .primary)
            }
        }
        .padding(.trailing, 4)
    }
}

private struct ExpandedBottomView: View {
    let state: SeimeiActivityAttributes.ContentState
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        Group {
            if state.phase.isTerminal || state.items.count <= 1 {
                VStack(alignment: .leading, spacing: 4) {
                    Text(state.title).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                    if !state.detail.isEmpty {
                        Text(state.detail).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    ActivityProgressBar(state: state, color: color, labelColor: state.phase.isTerminal ? color : .secondary).padding(.top, 2)
                }
            } else {
                let visible = Array(state.items.prefix(2))
                let hidden = max(0, state.items.count - visible.count) + state.extraCount
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(visible) { TaskRowView(item: $0, primaryColor: .primary, secondaryColor: .secondary) }
                    if hidden > 0 {
                        Text("+\(hidden) more").font(.caption2.weight(.medium)).foregroundStyle(.secondary).lineLimit(1).padding(.leading, 12)
                    }
                    ActivityProgressBar(state: state, color: color, labelColor: .secondary).padding(.top, 2)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 8).padding(.vertical, 4)
    }
}

// MARK: - Lock Screen Banner

private struct LockScreenActivityView: View {
    let state: SeimeiActivityAttributes.ContentState
    var body: some View {
        let color = ActivityPalette.accent(for: state.phase)
        let approvalText = state.approvalCount > 1 ? "\(state.approvalCount) waiting" : "Needs OK"
        if state.phase.isTerminal || state.items.count <= 1 {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 12) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 11, style: .continuous).fill(color.opacity(0.20)).frame(width: 38, height: 38)
                        Image(systemName: ActivityPalette.iconName(for: state.phase)).font(.system(size: 17, weight: .semibold)).foregroundStyle(color)
                    }
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 6) {
                            Text(state.title).font(.subheadline.weight(.semibold)).foregroundStyle(.white).lineLimit(1).truncationMode(.tail)
                            if state.needsApproval {
                                ActivityPill(text: approvalText, fg: .black, bg: color)
                            } else if !state.phase.isTerminal && state.progressFraction == nil && state.completedSteps > 0 {
                                ActivityPill(text: "\(state.completedSteps) step\(state.completedSteps == 1 ? "" : "s")", fg: color, bg: color.opacity(0.20))
                            }
                        }
                        if !state.detail.isEmpty {
                            Text(state.detail).font(.caption).foregroundStyle(.white.opacity(0.75)).lineLimit(1).truncationMode(.tail)
                        }
                    }
                    Spacer(minLength: 6)
                    VStack(alignment: .trailing, spacing: 2) {
                        if state.phase.isTerminal { TerminalStatusText(state: state, durationColor: .white.opacity(0.75)) }
                        else { ActivityTimer(state: state, defaultColor: .white, maxWidth: 54) }
                        Text("seimei").font(.caption2).foregroundStyle(.white.opacity(0.55)).lineLimit(1)
                    }
                }
                ActivityProgressBar(state: state, color: color, labelColor: state.phase.isTerminal ? color : .white.opacity(0.75))
            }
            .padding(.horizontal, 16).padding(.vertical, 14)
        } else {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 8) {
                    ZStack {
                        RoundedRectangle(cornerRadius: 8, style: .continuous).fill(color.opacity(0.20)).frame(width: 26, height: 26)
                        Image(systemName: ActivityPalette.iconName(for: state.phase)).font(.system(size: 13, weight: .semibold)).foregroundStyle(color)
                    }
                    Text("seimei").font(.subheadline.weight(.semibold)).foregroundStyle(.white).lineLimit(1)
                    if state.needsApproval { ActivityPill(text: approvalText, fg: .black, bg: color) }
                    else { ActivityPill(text: "\(state.totalItemCount) active", fg: color, bg: color.opacity(0.20)) }
                    Spacer(minLength: 4)
                    ActivityTimer(state: state, defaultColor: .white, maxWidth: 54)
                }
                ActivityProgressBar(state: state, color: color, labelColor: .white.opacity(0.75))
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(Array(state.items.prefix(3))) { TaskRowView(item: $0, primaryColor: .white, secondaryColor: .white.opacity(0.72)) }
                    if state.extraCount > 0 {
                        Text("+\(state.extraCount) more").font(.caption2.weight(.medium)).foregroundStyle(.white.opacity(0.55)).lineLimit(1).padding(.leading, 12)
                    }
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 13)
        }
    }
}
