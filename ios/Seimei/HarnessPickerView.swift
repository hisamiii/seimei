import SeimeiKit
import SwiftUI

enum HarnessPickerChange: Equatable {
    case harness, model, effort, account
}

/// Opaque-sheet harness picker with the live Harness -> Model -> Effort -> Account cascade.
struct HarnessPickerView: View {
    @Bindable var model: Model
    @Binding var harness: String
    @Binding var modelId: String
    @Binding var effort: String
    @Binding var account: String
    var options: [HarnessOption] = []
    var showCascade = true
    var allowHarnessChange = true
    var onChange: ((HarnessPickerChange) -> Void)? = nil
    @Environment(\.tokens) private var t
    @State private var accounts: [HarnessAccount] = []
    @State private var loadedHarness = ""

    private var state: HarnessPickerState {
        HarnessPickerState(
            registry: model.harnesses, options: options, selected: harness,
            model: modelId, effort: effort, account: account
        )
    }

    var body: some View {
        let st = state
        VStack(alignment: .leading, spacing: 10) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(st.options) { opt in
                        let on = opt.id == st.selectedId
                        Button {
                            guard allowHarnessChange, !on else { return }
                            var next = st
                            next.select(harness: opt.id)
                            apply(next, .harness)
                        } label: {
                            Text(cleanLabel(opt.label))
                                .font(.subheadline.weight(on ? .semibold : .medium))
                                .foregroundStyle(on ? t.onPrimary : t.text2)
                                .lineLimit(1)
                                .padding(.horizontal, 14).frame(minHeight: 44)
                                .background(on ? t.primary : t.containerHigh, in: Capsule())
                                .contentShape(Capsule())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(cleanLabel(opt.label))
                        .accessibilityAddTraits(on ? .isSelected : [])
                    }
                }
                .padding(.vertical, 2)
            }
            if showCascade && (!st.models.isEmpty || !st.efforts.isEmpty || st.supportsAccount) {
                VStack(alignment: .leading, spacing: 10) {
                    if !st.models.isEmpty {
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
                    if !st.efforts.isEmpty {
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
                    if st.supportsAccount {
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
                .padding(12)
                .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
        }
        .onAppear { sync(st) }
        .onChange(of: harness) { _, _ in sync(state) }
        .onChange(of: modelId) { _, _ in sync(state) }
        .onChange(of: effort) { _, _ in sync(state) }
        .task(id: "\(st.selectedId)|\(st.supportsAccount)") {
            guard st.supportsAccount else {
                accounts = []; loadedHarness = ""; return
            }
            let target = st.selectedId
            if loadedHarness == target, !accounts.isEmpty { return }
            loadedHarness = target
            accounts = await model.harnessAccounts(for: target)
        }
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
        if modelId != st.model { modelId = st.model }
        if effort != st.effort { effort = st.effort }
        if account != st.account { account = st.account }
    }

    private func accountLabel(_ id: String) -> String {
        if id.isEmpty || id == "auto" { return "Auto (best quota)" }
        return accounts.first { $0.id == id }?.label ?? id
    }

    private func cleanLabel(_ raw: String) -> String {
        let clean = canonicalHarnessId(raw)
        return clean.isEmpty ? raw : clean
    }
}
