import Foundation

/// One declarative panel action from `GET /api/panels` or SSE `panels`.
public struct PanelAction: Identifiable, Equatable, Hashable, Sendable {
    public let id, label: String
    public let confirm, style: String?

    public init(id: String, label: String, confirm: String? = nil, style: String? = nil) {
        self.id = id
        self.label = label
        self.confirm = confirm
        self.style = style
    }

    init?(json: [String: Any]) {
        let id = jsonStr(json, "id")
        guard !id.isEmpty else { return nil }
        self.id = id
        label = jsonStr(json, "label").isEmpty ? id : jsonStr(json, "label")
        let c = jsonStr(json, "confirm"), s = jsonStr(json, "style")
        confirm = c.isEmpty ? nil : c
        style = s.isEmpty ? nil : s
    }
}

/// One item inside a declarative panel section or top-level list.
public struct PanelItem: Identifiable, Equatable, Sendable {
    public let id, title: String
    public let subtitle, badge: String?
    public let active: Bool?
    public let meta: [String: String]
    public let actions: [PanelAction]

    public init(
        id: String, title: String, subtitle: String? = nil, badge: String? = nil,
        active: Bool? = nil, meta: [String: String] = [:], actions: [PanelAction] = []
    ) {
        self.id = id
        self.title = title
        self.subtitle = subtitle
        self.badge = badge
        self.active = active
        self.meta = meta
        self.actions = actions
    }

    init?(json: [String: Any]) {
        let id = jsonStr(json, "id")
        guard !id.isEmpty else { return nil }
        self.id = id
        title = jsonStr(json, "title")
        let sub = jsonStr(json, "subtitle"), bdg = jsonStr(json, "badge")
        subtitle = sub.isEmpty ? nil : sub
        badge = bdg.isEmpty ? nil : bdg
        active = json["active"] as? Bool
        var values: [String: String] = [:]
        for (k, v) in (json["meta"] as? [String: Any]) ?? [:] {
            if let s = v as? String { values[k] = s }
            else if let n = v as? NSNumber { values[k] = n.stringValue }
            else if let b = v as? Bool { values[k] = b ? "1" : "0" }
            else if let d = v as? Double { values[k] = String(d) }
            else if let i = v as? Int { values[k] = String(i) }
        }
        meta = values
        actions = ((json["actions"] as? [[String: Any]]) ?? []).compactMap(PanelAction.init(json:))
    }
}

/// A titled group of panel items.
public struct PanelSection: Identifiable, Equatable, Sendable {
    public let id, title: String
    public let items: [PanelItem]

    public init(id: String, title: String, items: [PanelItem]) {
        self.id = id
        self.title = title
        self.items = items
    }

    init?(json: [String: Any]) {
        let id = jsonStr(json, "id")
        guard !id.isEmpty else { return nil }
        self.id = id
        title = jsonStr(json, "title")
        items = ((json["items"] as? [[String: Any]]) ?? []).compactMap(PanelItem.init(json:))
    }
}

/// One declarative plugin or core panel from `GET /api/panels` or SSE `{ "type": "panels" }`.
public struct Panel: Identifiable, Equatable, Sendable {
    public let id, title, icon: String
    public let badge, empty: String?
    public let sections: [PanelSection]
    public let items: [PanelItem]
    public let actions: [PanelAction]

    public init(
        id: String, title: String, icon: String = "", badge: String? = nil, empty: String? = nil,
        sections: [PanelSection] = [], items: [PanelItem] = [], actions: [PanelAction] = []
    ) {
        self.id = id
        self.title = title
        self.icon = icon
        self.badge = badge
        self.empty = empty
        self.sections = sections
        self.items = items
        self.actions = actions
    }

    init?(json: [String: Any]) {
        let id = jsonStr(json, "id")
        guard !id.isEmpty else { return nil }
        self.id = id
        title = jsonStr(json, "title").isEmpty ? id : jsonStr(json, "title")
        icon = jsonStr(json, "icon")
        let bdg = jsonStr(json, "badge"), emp = jsonStr(json, "empty")
        badge = bdg.isEmpty ? nil : bdg
        empty = emp.isEmpty ? nil : emp
        sections = ((json["sections"] as? [[String: Any]]) ?? []).compactMap(PanelSection.init(json:))
        items = ((json["items"] as? [[String: Any]]) ?? []).compactMap(PanelItem.init(json:))
        actions = ((json["actions"] as? [[String: Any]]) ?? []).compactMap(PanelAction.init(json:))
    }

    /// Parses a `{"panels": [...]}` answer, a bare array, or a state snapshot.
    public static func list(from raw: Any?) -> [Panel] {
        if let arr = raw as? [[String: Any]] { return arr.compactMap(Panel.init(json:)) }
        if let obj = raw as? [String: Any], let arr = obj["panels"] as? [[String: Any]] {
            return arr.compactMap(Panel.init(json:))
        }
        return []
    }

    /// Flattens this panel's items into legacy `WatchRule` rows for the folded Watches view.
    public var watchRules: [WatchRule] {
        var out: [WatchRule] = []
        for section in sections {
            for item in section.items {
                out.append(WatchRule(panelItem: item, group: section.id))
            }
        }
        for item in items {
            out.append(WatchRule(panelItem: item, group: item.meta["group"] ?? "ping"))
        }
        return out
    }
}
