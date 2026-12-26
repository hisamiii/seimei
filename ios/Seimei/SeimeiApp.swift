import SwiftUI

@main
struct SeimeiApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup {
            RootView(model: Model.shared)
        }
    }
}

/// Injects the active seimei `Tokens` into the environment and switches between pairing, lock, and the native app.
struct RootView: View {
    @Bindable var model: Model
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var systemScheme

    var body: some View {
        let t = model.resolvedTokens(for: systemScheme)
        ZStack(alignment: .bottom) {
            t.surface.ignoresSafeArea()
            phaseContent
            if let toast = model.toast {
                ToastBanner(item: toast, tokens: t) {
                    model.dismissToast()
                }
                .padding(.horizontal, 16)
                .padding(.bottom, max(76, model.composerHeight + 16))
                .transition(.move(edge: .bottom).combined(with: .opacity))
                .zIndex(20)
            }
        }
        .environment(\.tokens, t)
        .tint(t.primary)
        .preferredColorScheme(model.themeMode.preferredColorScheme)
        .animation(Motion.spring, value: model.phase)
        .animation(.easeInOut(duration: 0.22), value: model.themeId)
        .animation(.easeInOut(duration: 0.22), value: model.catppuccinAccent)
        .animation(Motion.snappy, value: model.toast)
        .onChange(of: scenePhase, initial: true) { _, phase in
            model.scene(phase)
        }
        .onOpenURL { url in
            model.handleDeepLink(url)
        }
    }

    @ViewBuilder
    private var phaseContent: some View {
        switch model.phase {
        case .unpaired:
            PairView(model: model)
                .transition(.opacity)
        case .locked:
            LockView(model: model)
                .transition(.opacity)
        case .open:
            MainView(model: model)
                .transition(.opacity)
        }
    }
}

/// Non-blocking bottom snackbar with optional Undo / Retry action, matching Android's SnackbarHost.
private struct ToastBanner: View {
    let item: ToastItem
    let tokens: Tokens
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Text(item.message)
                .font(.system(size: 14))
                .foregroundStyle(tokens.text)
                .lineLimit(2)
            Spacer(minLength: 4)
            if let label = item.actionLabel, let action = item.action {
                Button {
                    dismiss()
                    action()
                } label: {
                    Text(label)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(tokens.primary)
                        .padding(.horizontal, 8)
                        .frame(minHeight: 36)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: 560, minHeight: 48)
        .background(tokens.containerHighest, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .shadow(color: .black.opacity(0.28), radius: 10, y: 4)
        .onTapGesture { dismiss() }
    }
}
