import Foundation
import XCTest

@testable import SeimeiKit

final class ServerTests: XCTestCase {
    private func refusal(_ typed: String) -> String? {
        do {
            _ = try Server.normalize(typed)
            return nil
        } catch {
            return (error as? Server.Refusal)?.why
        }
    }

    func testOrigins() throws {
        XCTAssertEqual(try Server.normalize("seimei.example.org"), "https://seimei.example.org")
        XCTAssertEqual(try Server.normalize("  Seimei.Example.org/ "), "https://seimei.example.org")
        XCTAssertEqual(try Server.normalize("https://seimei.example.org/chat?x=1#y"), "https://seimei.example.org")
        XCTAssertEqual(try Server.normalize("seimei.example.org:8443"), "https://seimei.example.org:8443")
        XCTAssertEqual(try Server.normalize("https://seimei.example.org:443"), "https://seimei.example.org")
        XCTAssertEqual(try Server.normalize("https://me:pw@seimei.example.org"), "https://seimei.example.org")
        XCTAssertEqual(try Server.normalize("HTTPS://Seimei.Example.org"), "https://seimei.example.org")
        XCTAssertEqual(try Server.normalize("http://localhost:8431"), "http://localhost:8431")
        XCTAssertEqual(try Server.normalize("http://127.0.0.1:8431/"), "http://127.0.0.1:8431")
        XCTAssertEqual(try Server.normalize("http://[::1]:8417"), "http://[::1]:8417")
        XCTAssertEqual(try Server.shown(Server.normalize("seimei.example.org")), "seimei.example.org")
    }

    func testRefusals() {
        XCTAssertEqual(refusal("http://192.168.1.20:8417"), Server.httpsOnly)
        XCTAssertEqual(refusal("http://seimei.example.org"), Server.httpsOnly)
        XCTAssertEqual(refusal("   "), "Type the server's address")
        XCTAssertEqual(refusal("ftp://seimei.example.org"), "That isn't a server address")
        XCTAssertEqual(refusal("not a host"), "That isn't a server address")
        XCTAssertEqual(refusal("https://"), "That isn't a server address")
        XCTAssertEqual(refusal("https://seimei.example.org:99999"), "That isn't a server address")
        XCTAssertEqual(refusal("about:blank"), "That isn't a server address")
    }

    /// The web view keeps only the server's own origin and opens the rest in Safari.
    func testOtherOriginsAreNotTheServer() {
        let server = "https://seimei.example.org"
        XCTAssertEqual(try? Server.normalize("https://seimei.example.org/api/files/a.png"), server)
        XCTAssertNotEqual(try? Server.normalize("https://seimei.example.org@other.example.org/"), server)
        XCTAssertNotEqual(try? Server.normalize("https://other.example.org/#@seimei.example.org"), server)
        XCTAssertNotEqual(try? Server.normalize("http://seimei.example.org/"), server)
        XCTAssertNotEqual(try? Server.normalize("https://seimei.example.org:8443/"), server)
    }

    func testCookies() {
        XCTAssertEqual(
            Server.cookie(origin: "https://seimei.example.org", token: "t0k"),
            "__Host-seimei=t0k; Path=/; Secure; HttpOnly; SameSite=Lax")
        XCTAssertEqual(
            Server.cookie(origin: "http://localhost:8431", token: "t0k"), "seimei=t0k; Path=/; HttpOnly; SameSite=Lax")
    }

    func testPairCodes() {
        XCTAssertEqual(PairCode.normalize(" abcd-efgh "), "ABCDEFGH")
        XCTAssertEqual(PairCode.normalize("AB2C 3D4E"), "AB2C3D4E")
        XCTAssertEqual(PairCode.normalize("ab\u{00e9}cd"), "ABCD")
    }

    func testBase64URL() {
        XCTAssertEqual(Base64URL.encode(Data()), "")
        XCTAssertEqual(Base64URL.encode(Data("f".utf8)), "Zg")
        XCTAssertEqual(Base64URL.encode(Data("fo".utf8)), "Zm8")
        XCTAssertEqual(Base64URL.encode(Data("foo".utf8)), "Zm9v")
        XCTAssertEqual(Base64URL.encode(Data([0xfb, 0xff])), "-_8")
        XCTAssertEqual(Base64URL.encode(Data([0xfb, 0xef, 0xbe, 0xff, 0xff, 0xff])), "----____")
    }

    func testTheLoginMessage() {
        let message = Pairing.loginMessage(nonce: "n0nce")
        XCTAssertEqual(message, Data("seimei device login\nn0nce".utf8))
        XCTAssertEqual(message.count, 20 + 5)
    }

    func testSlashCommandsParsingAndMatching() {
        let raw: [[String: Any]] = [
            ["name": "compact", "args": "", "summary": "Compact dispatcher context now"],
            ["name": "task", "args": "<title>", "summary": "Add an open task"],
            ["name": "workers", "args": "", "summary": "List active and recent shikigami"],
            ["name": "watches", "args": "", "summary": "List active watch rules"],
            ["name": "   ", "args": "", "summary": "Ignored blank name"],
        ]
        let list = SlashCommand.list(from: raw)
        XCTAssertEqual(list.count, 4); XCTAssertEqual(list[0].name, "compact")
        XCTAssertFalse(list[0].hasArgs); XCTAssertTrue(list[1].hasArgs); XCTAssertTrue(list[1].requiresArgs)
        XCTAssertEqual(SlashCommand.list(from: ["commands": raw]).count, 4)
        XCTAssertEqual(SlashCommand.matching(draft: "/", in: list).map(\.name), ["compact", "task", "workers", "watches"])
        XCTAssertEqual(SlashCommand.matching(draft: "/w", in: list).map(\.name), ["workers", "watches"])
        XCTAssertEqual(SlashCommand.matching(draft: "/TA", in: list).map(\.name), ["task"])
        XCTAssertTrue(SlashCommand.matching(draft: "/task fix", in: list).isEmpty)
        XCTAssertTrue(SlashCommand.matching(draft: "/root/seimei", in: list).isEmpty)
        XCTAssertTrue(SlashCommand.matching(draft: "hello", in: list).isEmpty)
        XCTAssertTrue(SlashCommand.matching(draft: "/help\nmore", in: list).isEmpty)
    }
}
