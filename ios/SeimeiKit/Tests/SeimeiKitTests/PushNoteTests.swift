import Foundation
import XCTest

@testable import SeimeiKit

/// The payloads as the server's APNs sender writes them: every data field a string beside "aps".
final class PushNoteTests: XCTestCase {
    let card: [AnyHashable: Any] = [
        "aps": [
            "alert": ["title": "Run a command", "body": "ls -la"], "thread-id": "approvals", "category": "approval",
            "sound": "default", "interruption-level": "time-sensitive",
        ] as [String: Any],
        "kind": "approval", "tag": "approval:1a2b3c4d", "group": "approvals", "alert": "1", "tab": "chat",
        "title": "Run a command", "body": "ls -la", "aid": "1a2b3c4d", "perm": "1",
    ]
    let alwaysCard: [AnyHashable: Any] = [
        "aps": [
            "alert": ["title": "Run a command", "body": "ls -la"], "thread-id": "approvals",
            "category": "approval_always", "sound": "default", "interruption-level": "time-sensitive",
        ] as [String: Any],
        "kind": "approval", "tag": "approval:1a2b3c4d", "group": "approvals", "alert": "1", "tab": "chat",
        "title": "Run a command", "body": "ls -la", "aid": "1a2b3c4d", "perm": "1", "always": "r1",
    ]

    func testACard() throws {
        let note = try XCTUnwrap(PushNote(userInfo: card))
        XCTAssertEqual(note.tag, "approval:1a2b3c4d")
        XCTAssertEqual(note.aid, "1a2b3c4d")
        XCTAssertTrue(note.perm)
        XCTAssertNil(note.always)
        XCTAssertFalse(note.cancel)
        XCTAssertFalse(note.test)
        XCTAssertNil(note.thread)
        XCTAssertEqual(note.link, "")
        let allow = try XCTUnwrap(note.decision(true))
        XCTAssertEqual(allow.path, "api/approvals/1a2b3c4d")
        XCTAssertEqual(allow.body["decision"] as? String, "approve")
        XCTAssertEqual(allow.body["option"] as? String, "once")
        let deny = try XCTUnwrap(note.decision(false))
        XCTAssertEqual(deny.body["decision"] as? String, "deny")
        XCTAssertEqual(deny.body["option"] as? String, "deny")
        XCTAssertEqual(deny.body.count, 2)
    }

    func testAlwaysAllowCard() throws {
        let note = try XCTUnwrap(PushNote(userInfo: alwaysCard))
        XCTAssertEqual(note.always, "r1")
        let allow = try XCTUnwrap(note.decision(true))
        XCTAssertEqual(allow.body["option"] as? String, "once")
        let always = try XCTUnwrap(note.decision(true, always: true))
        XCTAssertEqual(always.path, "api/approvals/1a2b3c4d")
        XCTAssertEqual(always.body["decision"] as? String, "approve")
        XCTAssertEqual(always.body["option"] as? String, "r1")
        let deny = try XCTUnwrap(note.decision(false))
        XCTAssertEqual(deny.body["option"] as? String, "deny")
        let fallback = try XCTUnwrap(PushNote(userInfo: card)?.decision(true, always: true))
        XCTAssertEqual(fallback.body["option"] as? String, "once")
    }

    /// A card that is no permission request (a plan, a computer action) names no option.
    func testACardWithoutOptions() throws {
        var info = card
        info["perm"] = nil
        let allow = try XCTUnwrap(PushNote(userInfo: info)?.decision(true))
        XCTAssertEqual(allow.body["decision"] as? String, "approve")
        XCTAssertEqual(allow.body.count, 1)
    }

    /// A question card has no aid: it is answered on the page, not from the notification.
    func testAQuestion() throws {
        let info: [AnyHashable: Any] = [
            "kind": "approval", "tag": "approval:5e6f7a8b", "title": "A worker asks you", "body": "Which one?",
            "plain": "1",
        ]
        let note = try XCTUnwrap(PushNote(userInfo: info))
        XCTAssertNil(note.decision(true))
        XCTAssertNil(note.decision(false))
    }

    func testATakeBack() throws {
        let info: [AnyHashable: Any] = [
            "aps": ["content-available": 1], "kind": "approval", "tag": "approval:1a2b3c4d", "cancel": "1",
        ]
        let note = try XCTUnwrap(PushNote(userInfo: info))
        XCTAssertTrue(note.cancel)
        XCTAssertEqual(note.tag, "approval:1a2b3c4d")
    }

    func testAReplyGoesToTheChat() throws {
        let info: [AnyHashable: Any] = [
            "kind": "ping", "tag": "reply", "title": "seimei", "body": "Done.", "event": "42", "tab": "chat",
            "alert": "1",
        ]
        let note = try XCTUnwrap(PushNote(userInfo: info))
        let reply = note.replyRequest(text: "Thanks")
        XCTAssertEqual(reply.path, "api/send")
        XCTAssertEqual(reply.body["text"] as? String, "Thanks")
        XCTAssertEqual((reply.body["cid"] as? String)?.count, 36)
        XCTAssertEqual((reply.body["images"] as? [[String: String]])?.count, 0)
        XCTAssertEqual((reply.body["files"] as? [String])?.count, 0)
        XCTAssertEqual(reply.body.count, 4)
        XCTAssertNil(reply.body["mode"])
        XCTAssertEqual(note.link, "")
    }

    func testAReplyGoesToItsThread() throws {
        let info: [AnyHashable: Any] = [
            "kind": "ping", "tag": "thread:w 1", "thread": "w 1", "title": "Side thread", "body": "Answered.",
            "alert": "1",
        ]
        let note = try XCTUnwrap(PushNote(userInfo: info))
        XCTAssertEqual(note.thread, "w 1")
        let reply = note.replyRequest(text: "More")
        XCTAssertEqual(reply.path, "api/threads/w%201/send")
        XCTAssertEqual(reply.body["text"] as? String, "More")
        XCTAssertEqual(reply.body.count, 1)
        XCTAssertEqual(note.link, "#thread=w%201")
    }

    /// Only a side thread's own note names a thread to answer.
    func testOnlyAThreadNoteNamesItsThread() throws {
        let info: [AnyHashable: Any] = ["kind": "ping", "tag": "reply", "thread": "w1"]
        let note = try XCTUnwrap(PushNote(userInfo: info))
        XCTAssertNil(note.thread)
        XCTAssertEqual(note.replyRequest(text: "x").path, "api/send")
    }

    func testTheTestAndDefaults() throws {
        let test: [AnyHashable: Any] = [
            "kind": "ping", "tag": "test", "title": "seimei", "body": "Notifications work.", "alert": "1", "test": "1",
        ]
        XCTAssertTrue(try XCTUnwrap(PushNote(userInfo: test)).test)
        XCTAssertEqual(PushNote(userInfo: ["kind": "urgent"])?.tag, "urgent")
        XCTAssertNil(PushNote(userInfo: ["aps": ["alert": "Not from seimei"]]))
    }

    func testRegistration() {
        let body = PushNote.registration(deviceToken: Data([0x00, 0x0f, 0xab, 0xff]), sandbox: true)
        XCTAssertEqual(body["apns"] as? String, "000fabff")
        XCTAssertEqual(body["sandbox"] as? Bool, true)
        XCTAssertEqual(Set(body.keys), ["apns", "sandbox"])
        XCTAssertEqual(PushNote.registration(deviceToken: Data([0x10]), sandbox: false)["sandbox"] as? Bool, false)
        XCTAssertEqual(PushNote.registrationPath, "api/devices/push")
        XCTAssertEqual(PushNote.testPath, "api/devices/push/test")
        let clear = PushNote.clearRegistration()
        XCTAssertEqual(Set(clear.keys), ["clear"])
        XCTAssertEqual(clear["clear"] as? Bool, true)
    }
}
