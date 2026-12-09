import SwiftUI

/// Bottom-aligned lock screen matching Android's LockScreen: seiman glyph, biometric unlock, and password fallback.
struct LockView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t
    @State private var password = ""
    @State private var askingUnpair = false

    var body: some View {
        ScrollView {
            VStack(spacing: 14) {
                Spacer(minLength: 140)

                SeimanGlyph(size: 46, color: t.primary)

                Text(model.brand)
                    .font(.system(size: 28, weight: .medium))
                    .foregroundStyle(t.text)
                    .padding(.bottom, 4)

                Button {
                    model.unlock()
                } label: {
                    HStack(spacing: 8) {
                        if model.busy {
                            ProgressView().tint(t.onPrimary)
                        } else {
                            Image(systemName: model.faceID ? "faceid" : "lock.open")
                                .font(.system(size: 18, weight: .semibold))
                            Text(model.faceID ? "Use Face ID" : "Unlock")
                                .font(.system(size: 16, weight: .semibold))
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .frame(height: 54)
                    .background(t.primary, in: Capsule())
                    .foregroundStyle(t.onPrimary)
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(model.busy)

                Text("or")
                    .font(.system(size: 12))
                    .foregroundStyle(t.text3)

                VStack(spacing: 10) {
                    SecureField("Password", text: $password)
                        .font(.system(size: 16))
                        .foregroundStyle(t.text)
                        .textContentType(.password)
                        .submitLabel(.go)
                        .onSubmit { model.passwordLogin(password: password) }
                        .padding(.horizontal, 20)
                        .frame(height: 54)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 18, style: .continuous))

                    Button {
                        model.passwordLogin(password: password)
                    } label: {
                        Text("Log in")
                            .font(.system(size: 16, weight: .medium))
                            .frame(maxWidth: .infinity)
                            .frame(height: 54)
                            .background(t.tonal, in: Capsule())
                            .foregroundStyle(t.onTonal)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .disabled(model.busy || password.isEmpty)
                }

                if let error = model.error {
                    Text(error)
                        .font(.system(size: 14))
                        .foregroundStyle(t.error)
                        .multilineTextAlignment(.center)
                        .padding(.top, 4)
                }

                Button("Unpair", role: .destructive) {
                    askingUnpair = true
                }
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(t.error)
                .padding(.top, 8)
                .disabled(model.busy)
                .confirmationDialog("Unpair this iPhone?", isPresented: $askingUnpair, titleVisibility: .visible) {
                    Button("Unpair", role: .destructive) {
                        model.unpair()
                    }
                } message: {
                    Text("It forgets the server and its key. Pairing again needs a new code.")
                }
            }
            .padding(.horizontal, 26)
            .padding(.bottom, 24)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
        .defaultScrollAnchor(.bottom)
        .background(t.surface.ignoresSafeArea())
        .animation(Motion.snappy, value: model.busy)
        .animation(Motion.snappy, value: model.error)
    }
}
