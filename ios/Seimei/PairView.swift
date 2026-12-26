import SeimeiKit
import SwiftUI
import UIKit

/// Two-step themed pairing screen matching Android's ServerScreen and PairScreen (code or password).
struct PairView: View {
    @Bindable var model: Model
    @Environment(\.tokens) private var t

    @State private var serverInput = ""
    @State private var rawCode = ""
    @State private var password = ""
    @State private var withPassword = false
    @State private var deviceName = ""
    @State private var faceID = true

    private var formattedCode: String {
        let clean = String(rawCode.uppercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.prefix(8))
        if clean.count > 4 {
            return "\(clean.prefix(4))-\(clean.dropFirst(4))"
        }
        return clean
    }

    var body: some View {
        ScrollView {
            VStack(spacing: 0) {
                Spacer().frame(height: 52)
                markTile
                Spacer().frame(height: 20)

                if let activeServer = model.pairServer {
                    pairStep(server: activeServer)
                } else {
                    serverStep
                }

                Spacer().frame(height: 28)
            }
            .padding(.horizontal, 24)
        }
        .scrollDismissesKeyboard(.interactively)
        .background(t.surface.ignoresSafeArea())
        .onAppear {
            if serverInput.isEmpty {
                serverInput = Server.shown(model.server)
            }
            if deviceName.isEmpty {
                deviceName = model.name.isEmpty ? UIDevice.current.name : model.name
            }
            faceID = model.faceID && Model.canFaceID
        }
        .animation(Motion.spring, value: model.pairServer != nil)
        .animation(Motion.snappy, value: withPassword)
    }

    private var markTile: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .fill(t.primaryContainer)
                .frame(width: 72, height: 72)
            SeimanGlyph(size: 40, color: t.onPrimaryContainer)
        }
    }

    // MARK: - Step 1: Server Address

    private var serverStep: some View {
        VStack(spacing: 16) {
            VStack(spacing: 8) {
                Text("Server address")
                    .font(.system(size: 24, weight: .semibold))
                    .foregroundStyle(t.text)
                Text("The \(model.brand) page shows it under Phone app")
                    .font(.system(size: 14))
                    .foregroundStyle(t.text3)
                    .multilineTextAlignment(.center)
            }
            .padding(.bottom, 12)

            themedField("Address", placeholder: "host.example.org", text: $serverInput)
                .keyboardType(.URL)
                .textContentType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.go)
                .onSubmit { model.checkServer(serverInput) }

            if let err = model.error {
                Text(err)
                    .font(.system(size: 14))
                    .foregroundStyle(t.error)
                    .multilineTextAlignment(.center)
            }

            primaryPillButton("Continue", busy: model.busy, disabled: serverInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty) {
                model.checkServer(serverInput)
            }
        }
    }

    // MARK: - Step 2: Code or Password

    private func pairStep(server: String) -> some View {
        VStack(spacing: 14) {
            VStack(spacing: 8) {
                Text("Pair this phone")
                    .font(.system(size: 24, weight: .semibold))
                    .foregroundStyle(t.text)
                Text(withPassword ? "The password isn't stored" : "On the \(model.brand) page: Settings, Phone app, Pair a phone")
                    .font(.system(size: 14))
                    .foregroundStyle(t.text3)
                    .multilineTextAlignment(.center)
            }
            .padding(.bottom, 6)

            // Server chip with Change button
            HStack(spacing: 8) {
                Image(systemName: "globe")
                    .font(.system(size: 15))
                    .foregroundStyle(t.text2)
                Text(Server.shown(server))
                    .font(.system(size: 14))
                    .foregroundStyle(t.text)
                    .lineLimit(1)
                Button {
                    model.changeServer()
                } label: {
                    Text("Change")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(t.primary)
                        .padding(.horizontal, 8)
                        .frame(minHeight: 34)
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(model.busy)
            }
            .padding(.leading, 14)
            .padding(.trailing, 6)
            .padding(.vertical, 3)
            .background(t.containerHigh, in: Capsule())
            .padding(.bottom, 6)

            if withPassword {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Password")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(t.text3)
                    SecureField("Password", text: $password)
                        .font(.system(size: 16))
                        .foregroundStyle(t.text)
                        .textContentType(.password)
                        .padding(.horizontal, 16)
                        .frame(height: 52)
                        .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(t.outline.opacity(0.35), lineWidth: 1))
                }
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Code")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(t.text3)
                    TextField("ABCD-EFGH", text: Binding(
                        get: { formattedCode },
                        set: { rawCode = $0.filter { $0.isASCII && ($0.isLetter || $0.isNumber) }.uppercased() }
                    ))
                    .font(.system(size: 22, weight: .medium, design: .monospaced))
                    .kerning(2.5)
                    .foregroundStyle(t.text)
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
                    .padding(.horizontal, 16)
                    .frame(height: 54)
                    .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(t.primary.opacity(0.6), lineWidth: 1.5))
                }
            }

            themedField("Name for this phone", placeholder: "iPhone", text: $deviceName)
                .autocorrectionDisabled()

            if Model.canFaceID {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Unlock with Face ID")
                            .font(.system(size: 15, weight: .medium))
                            .foregroundStyle(t.text)
                        Text("The key that logs this iPhone in works only after Face ID.")
                            .font(.system(size: 12))
                            .foregroundStyle(t.text3)
                    }
                    Spacer()
                    Toggle("", isOn: $faceID)
                        .labelsHidden()
                        .tint(t.primary)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            }

            if let err = model.error {
                Text(err)
                    .font(.system(size: 14))
                    .foregroundStyle(t.error)
                    .multilineTextAlignment(.center)
                    .padding(.top, 4)
            }

            let canSubmit = withPassword ? !password.isEmpty : PairCode.normalize(rawCode).count == 8
            primaryPillButton("Pair", busy: model.busy, disabled: !canSubmit) {
                if withPassword {
                    model.pairWithPassword(server: server, password: password, name: deviceName, faceID: faceID)
                } else {
                    model.pair(server: server, code: rawCode, name: deviceName, faceID: faceID)
                }
            }
            .padding(.top, 6)

            Button {
                withPassword.toggle()
                password = ""
                model.error = nil
            } label: {
                Text(withPassword ? "Use a code instead" : "Use the password instead")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(t.primary)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 38)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
    }

    private func themedField(_ label: String, placeholder: String, text: Binding<String>) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(t.text3)
            TextField(placeholder, text: text)
                .font(.system(size: 16))
                .foregroundStyle(t.text)
                .padding(.horizontal, 16)
                .frame(height: 52)
                .background(t.containerHigh, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(t.outline.opacity(0.35), lineWidth: 1))
        }
    }

    private func primaryPillButton(_ label: String, busy: Bool, disabled: Bool, action: @escaping () -> Void) -> some View {
        Button {
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            action()
        } label: {
            ZStack {
                Text(label)
                    .font(.system(size: 16, weight: .semibold))
                    .opacity(busy ? 0 : 1)
                if busy {
                    ProgressView().tint(t.onPrimary)
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: 54)
            .background((disabled ? t.containerHigh : t.primary), in: Capsule())
            .foregroundStyle(disabled ? t.text3 : t.onPrimary)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .disabled(busy || disabled)
    }
}
