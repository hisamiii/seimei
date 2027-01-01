import BackgroundTasks
import SeimeiKit
import UIKit
import UserNotifications

/// The app's notifications: the actions on a card or a reply, the server's take-backs and the APNs token.
@MainActor
final class AppDelegate: NSObject, UIApplicationDelegate, UNUserNotificationCenterDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        center.setNotificationCategories(AppDelegate.categories)
        BGTaskScheduler.shared.register(
            forTaskWithIdentifier: LiveActivityManager.backgroundRefreshIdentifier,
            using: .main
        ) { task in
            MainActor.assumeIsolated {
                guard let refreshTask = task as? BGAppRefreshTask else {
                    task.setTaskCompleted(success: false)
                    return
                }
                Model.shared.handleBackgroundRefresh(refreshTask)
            }
        }
        return true
    }

    /// The server sets "approval" or "approval_always" on a card with an answer and "reply" on chat notes.
    /// An answer opens the app, which sends it only once a login with the device key works.
    private static var categories: Set<UNNotificationCategory> {
        let answer: UNNotificationActionOptions = [.foreground, .authenticationRequired]
        let deny = UNNotificationAction(identifier: "deny", title: "Deny", options: answer.union(.destructive))
        let allow = UNNotificationAction(identifier: "allow", title: "Allow", options: answer)
        let always = UNNotificationAction(identifier: "always", title: "Always Allow", options: answer)
        let reply = UNTextInputNotificationAction(
            identifier: "reply", title: "Reply", options: [.foreground], textInputButtonTitle: "Send",
            textInputPlaceholder: "Message")
        return [
            UNNotificationCategory(identifier: "approval", actions: [deny, allow], intentIdentifiers: [], options: []),
            UNNotificationCategory(identifier: "approval_always", actions: [deny, allow, always], intentIdentifiers: [], options: []),
            UNNotificationCategory(identifier: "reply", actions: [reply], intentIdentifiers: [], options: []),
        ]
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        Model.shared.pushToken(deviceToken)
    }

    /// A take-back: the server settled a card elsewhere, so its notification goes from the screen.
    func application(
        _ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any],
        fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void
    ) {
        guard let note = PushNote(userInfo: userInfo), note.cancel else {
            completionHandler(.noData)
            return
        }
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { delivered in
            let gone = delivered.filter { $0.request.content.userInfo["tag"] as? String == note.tag }
            center.removeDeliveredNotifications(withIdentifiers: gone.map { $0.request.identifier })
            completionHandler(gone.isEmpty ? .noData : .newData)
        }
    }

    /// While the app is open its page shows everything, so only the server's test notification shows on top.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let test = PushNote(userInfo: notification.request.content.userInfo)?.test ?? false
        completionHandler(test ? [.banner, .list, .sound] : [])
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        guard let note = PushNote(userInfo: response.notification.request.content.userInfo) else {
            completionHandler()
            return
        }
        let action = response.actionIdentifier
        let text = (response as? UNTextInputNotificationResponse)?.userText
        Task { @MainActor in
            Model.shared.act(on: note, action: action, text: text)
            completionHandler()
        }
    }
}
