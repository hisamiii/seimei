import SwiftUI
import UIKit

/// Shared spring animation curves for crisp, native iOS transitions across the app.
enum Motion {
    /// Primary spring for drawer open/close, section switches, and card expansions.
    static let spring = Animation.spring(response: 0.32, dampingFraction: 0.86)
    /// Snappier spring for button states, badges, and micro-interactions.
    static let snappy = Animation.spring(response: 0.24, dampingFraction: 0.86)
    /// Interactive spring for gesture-driven motion.
    static let interactive = Animation.interactiveSpring(response: 0.28, dampingFraction: 0.86)
}

/// Dismisses the active software keyboard, if any.
@MainActor
func dismissKeyboard() {
    UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
}

/// Liquid Glass helpers for floating controls; messages and screenshots stay solid.
extension View {
    /// A floating control surface: iOS 26 Liquid Glass, or a translucent material with a subtle border on iOS 17-25.
    @ViewBuilder
    func glassSurface(in shape: some Shape, tint: Color? = nil, interactive: Bool = false) -> some View {
        if #available(iOS 26, *) {
            let base = interactive ? Glass.regular.interactive() : Glass.regular
            if let tint {
                glassEffect(base.tint(tint.opacity(0.18)), in: shape)
            } else {
                glassEffect(base, in: shape)
            }
        } else {
            background(.ultraThinMaterial, in: shape)
                .background((tint ?? .clear).opacity(0.12), in: shape)
                .overlay(shape.stroke(Color.primary.opacity(0.12), lineWidth: 0.5))
        }
    }

    @ViewBuilder
    func glassButton(prominent: Bool = false) -> some View {
        if #available(iOS 26, *) {
            if prominent { buttonStyle(.glassProminent) } else { buttonStyle(.glass) }
        } else {
            if prominent { buttonStyle(.borderedProminent) } else { buttonStyle(.bordered) }
        }
    }

    @ViewBuilder
    func glassGroup(spacing: CGFloat? = nil) -> some View {
        if #available(iOS 26, *) {
            GlassEffectContainer(spacing: spacing) { self }
        } else {
            self
        }
    }
}
