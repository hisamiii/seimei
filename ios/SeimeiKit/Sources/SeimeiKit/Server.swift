import Foundation

/// The server's address as the app keeps it: an origin like https://seimei.example.org.
public enum Server {
    public static let httpsOnly = "Needs an https address"

    /// Why a typed address is not a server's.
    public struct Refusal: Error, Equatable {
        public let why: String
    }

    /// The origin in what the user typed: https:// unless given, no path, no login.
    /// The page's requests carry the Origin a browser writes for it, and the server checks it against its config.
    public static func normalize(_ typed: String) throws -> String {
        let text = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty {
            throw Refusal(why: "Type the server's address")
        }
        let bad = Refusal(why: "That isn't a server address")
        var scheme = "https"
        var rest = Substring(text)
        if let r = text.range(of: "://") {
            scheme = text[..<r.lowerBound].lowercased()
            rest = text[r.upperBound...]
        }
        guard scheme == "https" || scheme == "http" else { throw bad }
        var authority = rest.prefix(while: { $0 != "/" && $0 != "?" && $0 != "#" })
        if let at = authority.lastIndex(of: "@") {
            authority = authority[authority.index(after: at)...]
        }
        let host: String
        var port = ""
        if authority.hasPrefix("[") {
            guard let close = authority.firstIndex(of: "]") else { throw bad }
            host = authority[...close].lowercased()
            let after = authority[authority.index(after: close)...]
            if after.hasPrefix(":") {
                port = String(after.dropFirst())
            } else if !after.isEmpty {
                throw bad
            }
            let inside = host.dropFirst().dropLast()
            guard !inside.isEmpty, inside.allSatisfy({ $0.isHexDigit || $0 == ":" || $0 == "." }) else { throw bad }
        } else {
            let parts = authority.split(separator: ":", omittingEmptySubsequences: false)
            guard parts.count <= 2 else { throw bad }
            host = parts[0].lowercased()
            if parts.count == 2 {
                port = String(parts[1])
            }
            let labels = host.split(separator: ".", omittingEmptySubsequences: false)
            let named = labels.allSatisfy { label in
                !label.isEmpty && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
            }
            guard named else { throw bad }
        }
        if !port.isEmpty {
            guard port.allSatisfy({ $0.isASCII && $0.isNumber }), let n = Int(port), n > 0, n < 65536 else { throw bad }
            let usual = (scheme == "https" && n == 443) || (scheme == "http" && n == 80)
            port = usual ? "" : String(n)
        }
        // Plain http only reaches this phone itself: the Simulator's own machine in a test.
        if scheme == "http" && !["localhost", "127.0.0.1", "[::1]"].contains(host) {
            throw Refusal(why: httpsOnly)
        }
        return scheme + "://" + host + (port.isEmpty ? "" : ":" + port)
    }

    /// The address as the user knows it: no https://.
    public static func shown(_ origin: String) -> String {
        guard let r = origin.range(of: "://") else { return origin }
        return String(origin[r.upperBound...])
    }

    /// The Set-Cookie line that logs the server's page in with a session token, as the server itself would set it.
    /// A __Host- cookie needs https, so plain http uses the server's other name.
    public static func cookie(origin: String, token: String) -> String {
        if origin.hasPrefix("https://") {
            return "__Host-seimei=\(token); Path=/; Secure; HttpOnly; SameSite=Lax"
        }
        return "seimei=\(token); Path=/; HttpOnly; SameSite=Lax"
    }
}

/// A server-registered slash command shown in the composer autocomplete picker.
public struct SlashCommand: Identifiable, Equatable, Hashable, Sendable {
    public let name, args, summary: String
    public var id: String { name }
    public var hasArgs: Bool { !args.isEmpty }
    public var requiresArgs: Bool { args.hasPrefix("<") }

    public init(name: String, args: String = "", summary: String = "") {
        self.name = name; self.args = args; self.summary = summary
    }

    public init?(json: [String: Any]) {
        guard let raw = json["name"] as? String else { return nil }
        let name = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return nil }
        self.init(name: name, args: (json["args"] as? String) ?? "", summary: (json["summary"] as? String) ?? "")
    }

    public static func list(from raw: Any?) -> [SlashCommand] {
        if let arr = raw as? [[String: Any]] { return arr.compactMap(SlashCommand.init(json:)) }
        if let obj = raw as? [String: Any], let arr = obj["commands"] as? [[String: Any]] { return arr.compactMap(SlashCommand.init(json:)) }
        return []
    }

    public static func matching(draft: String, in commands: [SlashCommand]) -> [SlashCommand] {
        guard draft.hasPrefix("/"), !draft.contains(where: { $0.isWhitespace || $0.isNewline }) else { return [] }
        let prefix = String(draft.dropFirst()).lowercased()
        return prefix.isEmpty ? commands : commands.filter { $0.name.lowercased().hasPrefix(prefix) }
    }
}
