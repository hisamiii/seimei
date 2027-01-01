import SeimeiKit
import SwiftUI

enum HarnessPickerChange: Equatable {
    case harness, model, effort, account
}

/// Harness selector plus only the cascade sections the calling surface can apply.
struct HarnessPickerView: View {
    @Bindable var model: Model
    @Binding var harness: String
    @Binding var modelId: String
    @Binding var effort: String
    @Binding var account: String
    var options: [HarnessOption] = []
    var cascade: HarnessCascadeOptions = .all
    var preserveExisting = false
    var allowHarnessChange = true
    var onChange: ((HarnessPickerChange) -> Void)? = nil
    @Environment(\.tokens) private var t
    @State private var accounts: [HarnessAccount] = []
    @State private var loadedHarness = ""

    private var state: HarnessPickerState {
        HarnessPickerState(
            registry: model.harnesses, options: options, selected: harness,
            model: modelId, effort: effort, account: account, preserveExisting: preserveExisting
        )
    }

    var body: some View {
        let st = state
        let showModels = cascade.contains(.models) && !st.models.isEmpty
        let showEfforts = cascade.contains(.efforts) && !st.efforts.isEmpty
        let showAccounts = cascade.contains(.accounts) && st.supportsAccount
        VStack(alignment: .leading, spacing: 10) {
            if !st.options.isEmpty {
                if st.usesSegmentedControl {
                    segmentedSelector(st)
                } else {
                    cardSelector(st)
                }
            }
            if showModels || showEfforts || showAccounts {
                VStack(alignment: .leading, spacing: 10) {
                    if showModels { modelChips(st) }
                    if showEfforts { effortChips(st) }
                    if showAccounts { accountPicker(st) }
                }
                .padding(12)
                .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
        }
        .onAppear { sync(st) }
        .onChange(of: harness) { _, _ in sync(state) }
        .onChange(of: modelId) { _, _ in sync(state) }
        .onChange(of: effort) { _, _ in sync(state) }
        .task(id: "\(st.selectedId)|\(st.supportsAccount)|\(cascade.rawValue)|\(preserveExisting)") {
            guard cascade.contains(.accounts), st.supportsAccount else {
                accounts = []; loadedHarness = ""; return
            }
            let target = st.selectedId
            if loadedHarness == target, !accounts.isEmpty { return }
            loadedHarness = target
            accounts = await model.harnessAccounts(for: target)
        }
    }

    private func segmentedSelector(_ st: HarnessPickerState) -> some View {
        HStack(spacing: 2) {
            ForEach(Array(st.options.enumerated()), id: \.element.id) { idx, opt in
                let on = opt.id == st.selectedId
                Button { select(opt.id, st) } label: {
                    Text(cleanLabel(opt.label))
                        .font(.subheadline.weight(on ? .semibold : .medium))
                        .foregroundStyle(on ? t.onPrimaryContainer : t.text2)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, minHeight: 40)
                        .background(on ? t.primaryContainer : t.containerHigh, in: segmentShape(index: idx, count: st.options.count, outer: 16, inner: 4))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(cleanLabel(opt.label))
                .accessibilityAddTraits(on ? .isSelected : [])
            }
        }
    }

    private func cardSelector(_ st: HarnessPickerState) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(st.options) { opt in
                    let on = opt.id == st.selectedId
                    let item = st.harnesses.first { $0.id == opt.id }
                    let subtitle = cardSubtitle(item)
                    Button { select(opt.id, st) } label: {
                        HStack(spacing: 8) {
                            Text(harnessMonogram(opt.label))
                                .font(.system(size: 11, weight: .bold))
                                .foregroundStyle(on ? t.onPrimary : t.text2)
                                .frame(width: 28, height: 28)
                                .background(on ? t.primary : t.containerHigh, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            VStack(alignment: .leading, spacing: 1) {
                                Text(cleanLabel(opt.label)).font(.subheadline.weight(.semibold))
                                    .foregroundStyle(on ? t.onPrimaryContainer : t.text).lineLimit(1)
                                Text(subtitle).font(.caption2)
                                    .foregroundStyle(on ? t.onPrimaryContainer.opacity(0.8) : t.text3).lineLimit(1)
                            }
                        }
                        .padding(.horizontal, 12).frame(minWidth: 108, minHeight: 56)
                        .background(
                            on ? t.primaryContainer : t.containerHigh,
                            in: RoundedRectangle(cornerRadius: on ? 24 : 16, style: .continuous)
                        )
                        .contentShape(RoundedRectangle(cornerRadius: on ? 24 : 16, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(cleanLabel(opt.label))
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
            .padding(.vertical, 2).padding(.horizontal, 2)
        }
    }

    private func modelChips(_ st: HarnessPickerState) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Model").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 78), spacing: 6, alignment: .leading)], alignment: .leading, spacing: 6) {
                ForEach(st.models, id: \.self) { m in
                    let on = m == st.model
                    Button {
                        var next = st
                        next.selectModel(m)
                        apply(next, .model)
                    } label: {
                        Text(m).font(.caption.weight(.semibold)).lineLimit(1)
                            .foregroundStyle(on ? t.onPrimary : t.text2)
                            .padding(.horizontal, 10).frame(minWidth: 72, minHeight: 40)
                            .background(on ? t.primary : t.container, in: Capsule())
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(on ? .isSelected : [])
                }
            }
        }
    }

    private func effortChips(_ st: HarnessPickerState) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Effort").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
            OptionPillGrid(
                options: st.efforts.map { ($0, harnessEffortLabel($0)) },
                selected: st.effort, maxCols: 5, height: 40
            ) { ef in
                var next = st
                next.selectEffort(ef)
                apply(next, .effort)
            }
        }
    }

    private func accountPicker(_ st: HarnessPickerState) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Account").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
            Menu {
                Button("Auto (best quota)") { chooseAccount("auto", st) }
                ForEach(accounts) { a in
                    Button(a.label) { chooseAccount(a.id, st) }
                }
            } label: {
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(accountLabel(st.account)).font(.subheadline.weight(.medium)).foregroundStyle(t.text).lineLimit(1)
                        Text(accounts.isEmpty ? "Server default" : "\(accounts.count) \(accounts.count == 1 ? "account" : "accounts")")
                            .font(.caption2).foregroundStyle(t.text3).lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.down").font(.caption.weight(.semibold)).foregroundStyle(t.text3)
                }
                .padding(.horizontal, 12).frame(maxWidth: .infinity, minHeight: 48)
                .background(t.container, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(.plain)
        }
    }

    private func select(_ id: String, _ st: HarnessPickerState) {
        guard allowHarnessChange, id != st.selectedId else { return }
        var next = st
        next.select(harness: id)
        apply(next, .harness)
    }

    private func apply(_ next: HarnessPickerState, _ change: HarnessPickerChange) {
        sync(next)
        onChange?(change)
    }

    private func chooseAccount(_ id: String, _ st: HarnessPickerState) {
        var next = st
        next.selectAccount(id)
        apply(next, .account)
    }

    private func sync(_ st: HarnessPickerState) {
        if harness != st.selectedId { harness = st.selectedId }
        if cascade.contains(.models), modelId != st.model { modelId = st.model }
        if cascade.contains(.efforts), effort != st.effort { effort = st.effort }
        if cascade.contains(.accounts), account != st.account { account = st.account }
    }

    private func accountLabel(_ id: String) -> String {
        if id.isEmpty || id == "auto" { return "Auto (best quota)" }
        return accounts.first { $0.id == id }?.label ?? id
    }

    private func cardSubtitle(_ item: HarnessItem?) -> String {
        guard let item else { return "default" }
        if !item.defaultModel.isEmpty { return item.defaultModel }
        if let first = item.models?.first, !first.isEmpty { return first }
        return "default"
    }

    private func cleanLabel(_ raw: String) -> String {
        let clean = canonicalHarnessId(raw)
        return clean.isEmpty ? raw : clean
    }
}
