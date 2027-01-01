import Foundation

/// One of the server's notifications as APNs hands it to the app: its data fields are top-level strings beside "aps".
public struct PushNote: Sendable {
    /// A later note with the same tag replaces this one, and a take-back names it.
    public let tag: String
    /// The card a note asks about; question cards have none and take no answer from the notification.
    public let aid: String?
    /// A permission card: its answer names an option.
    public let perm: Bool
    /// The rule option id for "Always Allow" cards (`approval_always`).
    public let always: String?
    public let thread: String?
    /// A take-back: the card was settled elsewhere, so its notification goes.
    public let cancel: Bool
    /// The server's test, which shows even while the app is open.
    public let test: Bool

    public init?(userInfo: [AnyHashable: Any]) {
        func field(_ key: String) -> String? {
            userInfo[key] as? String
        }
        guard let kind = field("kind") else { return nil }
        let tag = field("tag") ?? kind
        self.tag = tag
        aid = field("aid")
        perm = field("perm") == "1"
        always = field("always")
        thread = tag.hasPrefix("thread:") ? field("thread") : nil
        cancel = field("cancel") == "1"
        test = field("test") == "1"
    }

    /// Allow, Always Allow, or Deny from the notification, as the page's buttons send it.
    public func decision(_ allow: Bool, always alwaysAllow: Bool = false) -> Post? {
        guard let aid else { return nil }
        var body: [String: Any] = ["decision": allow ? "approve" : "deny"]
        if allow {
            if alwaysAllow, let always, !always.isEmpty {
                body["option"] = always
            } else if perm {
                body["option"] = "once"
            }
        } else if perm {
            body["option"] = "deny"
        }
        return Post(path: "api/approvals/" + Api.escape(aid), body: body)
    }

    /// A reply typed into the notification: to the side thread it came from, else to the chat.
    public func replyRequest(text: String) -> Post {
        if let thread {
            return Post(path: "api/threads/\(Api.escape(thread))/send", body: ["text": text])
        }
        return Post(path: SendPayload.path, body: SendPayload.body(text: text, cid: UUID().uuidString))
    }

    /// Where a tap opens the page: a side thread's own page, else the chat.
    public var link: String {
        guard let thread else { return "" }
        return "#thread=" + Api.escape(thread)
    }

    /// The body that registers an APNs device token; sandbox for a development build.
    public static let registrationPath = "api/devices/push"
    public static let testPath = "api/devices/push/test"

    public static func registration(deviceToken: Data, sandbox: Bool) -> [String: Any] {
        var hex = ""
        for byte in deviceToken {
            let digits = String(byte, radix: 16)
            hex += digits.count == 1 ? "0" + digits : digits
        }
        return ["apns": hex, "sandbox": sandbox]
    }

    /// Clears the server's push record on logout or unregister.
    public static func clearRegistration() -> [String: Any] {
        ["clear": true]
    }
}
