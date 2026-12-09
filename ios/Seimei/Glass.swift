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
                    .contentShape(shape)
            } else {
                glassEffect(base, in: shape)
                    .contentShape(shape)
            }
        } else {
            background(.ultraThinMaterial, in: shape)
                .background((tint ?? .clear).opacity(0.12), in: shape)
                .overlay(shape.stroke(Color.primary.opacity(0.12), lineWidth: 0.5))
                .contentShape(shape)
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

/// Restores UINavigationController's edge swipe-back when SwiftUI hides the navigation bar.
struct InteractivePopEnabler: UIViewControllerRepresentable {
    let enabled: Bool
    let depth: Int

    func makeUIViewController(context: Context) -> Controller {
        Controller()
    }

    func updateUIViewController(_ controller: Controller, context: Context) {
        let changed = controller.allowPop != enabled || controller.lastDepth != depth
        controller.allowPop = enabled
        controller.lastDepth = depth
        guard changed else { return }
        controller.attach()
        // Re-assert after NavigationStack finishes an animated push or pop transition.
        DispatchQueue.main.async { [weak controller] in
            controller?.attach()
        }
    }

    final class Controller: UIViewController, UIGestureRecognizerDelegate {
        var allowPop = false
        var lastDepth = -1

        override func viewDidLoad() {
            super.viewDidLoad()
            view.backgroundColor = .clear
            view.isUserInteractionEnabled = false
        }

        override func didMove(toParent parent: UIViewController?) {
            super.didMove(toParent: parent)
            attach()
        }

        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            attach()
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            attach()
        }

        func attach() {
            guard let nav = navigationController,
                  let pop = nav.interactivePopGestureRecognizer else { return }
            pop.delegate = self
            pop.isEnabled = true
        }

        func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            guard allowPop, let nav = navigationController,
                  nav.viewControllers.count > 1, nav.transitionCoordinator == nil else {
                return false
            }
            if let pan = gestureRecognizer as? UIPanGestureRecognizer {
                let v = pan.velocity(in: nav.view)
                if v != .zero {
                    return v.x > 0 && v.x >= abs(v.y)
                }
                let t = pan.translation(in: nav.view)
                if t != .zero {
                    return t.x > 0 && t.x >= abs(t.y)
                }
            }
            return true
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            false
        }

        func gestureRecognizer(
            _ gestureRecognizer: UIGestureRecognizer,
            shouldBeRequiredToFailBy otherGestureRecognizer: UIGestureRecognizer
        ) -> Bool {
            guard allowPop, let nav = navigationController, nav.viewControllers.count > 1,
                  otherGestureRecognizer is UIPanGestureRecognizer else {
                return false
            }
            // Only delay pan gestures when the touch starts at the leading edge so vertical scroll stays immediate.
            return gestureRecognizer.location(in: nav.view).x <= 44
        }
    }
}
