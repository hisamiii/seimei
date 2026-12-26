import SeimeiKit
import SwiftUI

/// Appearance override: follow system, force light, or force dark.
enum ThemeMode: String, CaseIterable, Identifiable {
    case system
    case light
    case dark

    var id: String { rawValue }

    var label: String {
        switch self {
        case .system: return "System"
        case .light: return "Light"
        case .dark: return "Dark"
        }
    }

    var preferredColorScheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }
}

/// Exact port of Android's `Tokens.kt` and `web/themes/*.json` so iOS matches Android pixel-for-pixel in color.
struct Tokens: Equatable {
    let surface: Color
    let surfaceLow: Color
    let surfaceLowest: Color
    let container: Color
    let containerHigh: Color
    let containerHighest: Color
    let primary: Color
    let onPrimary: Color
    let primaryContainer: Color
    let onPrimaryContainer: Color
    let inversePrimary: Color
    let tint: Color
    let tonal: Color
    let onTonal: Color
    let ok: Color
    let warn: Color
    let error: Color
    let text: Color
    let text2: Color
    let text3: Color
    let outline: Color
    let warnContainer: Color
    let onWarnContainer: Color
    let okContainer: Color
    let onOkContainer: Color
    let errorContainer: Color
    let onErrorContainer: Color
    let onWarn: Color
    let chart1: Color
    let chart2: Color
    let chart3: Color
    let chart4: Color
    let chart5: Color
    let chart6: Color
    let tints: [Color]

    var chartPalette: [Color] { [chart1, chart2, chart3, chart4, chart5, chart6] }

    func withAccent(_ a: CatppuccinAccent.Palette) -> Tokens {
        Tokens(
            surface: surface, surfaceLow: surfaceLow, surfaceLowest: surfaceLowest,
            container: container, containerHigh: containerHigh, containerHighest: containerHighest,
            primary: a.primary, onPrimary: a.onPrimary,
            primaryContainer: a.primaryContainer, onPrimaryContainer: a.onPrimaryContainer,
            inversePrimary: a.inversePrimary, tint: a.tint,
            tonal: tonal, onTonal: onTonal,
            ok: ok, warn: warn, error: error,
            text: text, text2: text2, text3: text3, outline: outline,
            warnContainer: warnContainer, onWarnContainer: onWarnContainer,
            okContainer: okContainer, onOkContainer: onOkContainer,
            errorContainer: errorContainer, onErrorContainer: onErrorContainer,
            onWarn: onWarn,
            chart1: chart1, chart2: chart2, chart3: chart3,
            chart4: chart4, chart5: chart5, chart6: chart6,
            tints: tints
        )
    }

    /// Stable color from `tints` for a project or agent name.
    func projectTint(_ name: String) -> Color {
        guard !tints.isEmpty else { return primary }
        var h: UInt32 = 2_166_136_261
        for b in name.utf8 {
            h ^= UInt32(b)
            h = h &* 16_777_619
        }
        return tints[Int(h % UInt32(tints.count))]
    }
}

/// Catppuccin accent palette entries from `web/themes/catppuccin.json`.
struct CatppuccinAccent: Identifiable {
    struct Palette {
        let primary: Color
        let onPrimary: Color
        let primaryContainer: Color
        let onPrimaryContainer: Color
        let inversePrimary: Color
        let tint: Color
    }

    let id: String
    let dark: Palette
    let light: Palette

    func palette(for scheme: ColorScheme) -> Palette {
        scheme == .dark ? dark : light
    }

    static let defaultId = "mauve"

    static let all: [CatppuccinAccent] = [
        .init(
            id: "rosewater",
            dark: .init(primary: Color(hex: 0xF5E0DC), onPrimary: Color(hex: 0x3A363E), primaryContainer: Color(hex: 0x403D4A), onPrimaryContainer: Color(hex: 0xFBF3F2), inversePrimary: Color(hex: 0x877B79), tint: Color(hex: 0x2D2C3A)),
            light: .init(primary: Color(hex: 0x9F6456), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xECE1E1), onPrimaryContainer: Color(hex: 0x794C42), inversePrimary: Color(hex: 0xEFCAC2), tint: Color(hex: 0xEEEBED))
        ),
        .init(
            id: "flamingo",
            dark: .init(primary: Color(hex: 0xF2CDCD), onPrimary: Color(hex: 0x3A333B), primaryContainer: Color(hex: 0x403A47), onPrimaryContainer: Color(hex: 0xFAECEC), inversePrimary: Color(hex: 0x857171), tint: Color(hex: 0x2D2A39)),
            light: .init(primary: Color(hex: 0xAD5E5E), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xECDEE1), onPrimaryContainer: Color(hex: 0x7A4242), inversePrimary: Color(hex: 0xF0C2C2), tint: Color(hex: 0xEEEAED))
        ),
        .init(
            id: "pink",
            dark: .init(primary: Color(hex: 0xF5C2E7), onPrimary: Color(hex: 0x3A3140), primaryContainer: Color(hex: 0x40384C), onPrimaryContainer: Color(hex: 0xFBE8F6), inversePrimary: Color(hex: 0x876B7F), tint: Color(hex: 0x2D293B)),
            light: .init(primary: Color(hex: 0xA95493), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xEEDDEE), onPrimaryContainer: Color(hex: 0x814170), inversePrimary: Color(hex: 0xF6C1E8), tint: Color(hex: 0xEFEAF2))
        ),
        .init(
            id: "mauve",
            dark: .init(primary: Color(hex: 0xCBA6F7), onPrimary: Color(hex: 0x2D1B47), primaryContainer: Color(hex: 0x3D3552), onPrimaryContainer: Color(hex: 0xECDCFF), inversePrimary: Color(hex: 0x7028D9), tint: Color(hex: 0x2A2633)),
            light: .init(primary: Color(hex: 0x8839EF), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xDFD4F4), onPrimaryContainer: Color(hex: 0x4B1F83), inversePrimary: Color(hex: 0xC9A6F8), tint: Color(hex: 0xE9E6F5))
        ),
        .init(
            id: "red",
            dark: .init(primary: Color(hex: 0xF38BA8), onPrimary: Color(hex: 0x3A2734), primaryContainer: Color(hex: 0x402F42), onPrimaryContainer: Color(hex: 0xFAD3DE), inversePrimary: Color(hex: 0x864C5C), tint: Color(hex: 0x2D2637)),
            light: .init(primary: Color(hex: 0xD20F39), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xEACDD7), onPrimaryContainer: Color(hex: 0x74081F), inversePrimary: Color(hex: 0xEB93A6), tint: Color(hex: 0xEDE3EA))
        ),
        .init(
            id: "maroon",
            dark: .init(primary: Color(hex: 0xEBA0AC), onPrimary: Color(hex: 0x382B35), primaryContainer: Color(hex: 0x3F3342), onPrimaryContainer: Color(hex: 0xF7DBDF), inversePrimary: Color(hex: 0x81585F), tint: Color(hex: 0x2C2737)),
            light: .init(primary: Color(hex: 0xD43F4D), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xEED5DB), onPrimaryContainer: Color(hex: 0x7F262E), inversePrimary: Color(hex: 0xF4ABB2), tint: Color(hex: 0xEEE7EB))
        ),
        .init(
            id: "peach",
            dark: .init(primary: Color(hex: 0xFAB387), onPrimary: Color(hex: 0x3B2E2E), primaryContainer: Color(hex: 0x41363C), onPrimaryContainer: Color(hex: 0xFDE2D1), inversePrimary: Color(hex: 0x8A624A), tint: Color(hex: 0x2D2834)),
            light: .init(primary: Color(hex: 0xC74E0B), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xF1DAD0), onPrimaryContainer: Color(hex: 0x8C3706), inversePrimary: Color(hex: 0xFFB991), tint: Color(hex: 0xF0E9E7))
        ),
        .init(
            id: "yellow",
            dark: .init(primary: Color(hex: 0xF9E2AF), onPrimary: Color(hex: 0x3B3736), primaryContainer: Color(hex: 0x413D43), onPrimaryContainer: Color(hex: 0xFDF4E1), inversePrimary: Color(hex: 0x897C60), tint: Color(hex: 0x2D2C37)),
            light: .init(primary: Color(hex: 0xA06715), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xECE1D2), onPrimaryContainer: Color(hex: 0x7B4E10), inversePrimary: Color(hex: 0xF1CC99), tint: Color(hex: 0xEEEBE8))
        ),
        .init(
            id: "green",
            dark: .init(primary: Color(hex: 0xA6E3A1), onPrimary: Color(hex: 0x2C3733), primaryContainer: Color(hex: 0x343E40), onPrimaryContainer: Color(hex: 0xDDF4DB), inversePrimary: Color(hex: 0x5B7D59), tint: Color(hex: 0x282C36)),
            light: .init(primary: Color(hex: 0x358323), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xD3E4D5), onPrimaryContainer: Color(hex: 0x235818), inversePrimary: Color(hex: 0xA9D4A0), tint: Color(hex: 0xE4ECE9))
        ),
        .init(
            id: "teal",
            dark: .init(primary: Color(hex: 0x94E2D5), onPrimary: Color(hex: 0x29373C), primaryContainer: Color(hex: 0x313D49), onPrimaryContainer: Color(hex: 0xD6F4EF), inversePrimary: Color(hex: 0x517C75), tint: Color(hex: 0x262C3A)),
            light: .init(primary: Color(hex: 0x148187), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xCCE2E6), onPrimaryContainer: Color(hex: 0x0D5054), inversePrimary: Color(hex: 0x97CED1), tint: Color(hex: 0xE2EBEF))
        ),
        .init(
            id: "sky",
            dark: .init(primary: Color(hex: 0x89DCEB), onPrimary: Color(hex: 0x273640), primaryContainer: Color(hex: 0x2F3C4C), onPrimaryContainer: Color(hex: 0xD2F2F7), inversePrimary: Color(hex: 0x4B7981), tint: Color(hex: 0x252B3B)),
            light: .init(primary: Color(hex: 0x047CAD), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xC9E5F2), onPrimaryContainer: Color(hex: 0x025B7E), inversePrimary: Color(hex: 0x8ED6F3), tint: Color(hex: 0xE1ECF4))
        ),
        .init(
            id: "sapphire",
            dark: .init(primary: Color(hex: 0x74C7EC), onPrimary: Color(hex: 0x233241), primaryContainer: Color(hex: 0x2C394C), onPrimaryContainer: Color(hex: 0xCAEAF8), inversePrimary: Color(hex: 0x406D82), tint: Color(hex: 0x242A3B)),
            light: .init(primary: Color(hex: 0x1A7D8E), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xCEE4EB), onPrimaryContainer: Color(hex: 0x125764), inversePrimary: Color(hex: 0x9BD4DE), tint: Color(hex: 0xE3ECF1))
        ),
        .init(
            id: "blue",
            dark: .init(primary: Color(hex: 0x89B4FA), onPrimary: Color(hex: 0x272E43), primaryContainer: Color(hex: 0x2F364F), onPrimaryContainer: Color(hex: 0xD2E2FD), inversePrimary: Color(hex: 0x4B638A), tint: Color(hex: 0x25283C)),
            light: .init(primary: Color(hex: 0x1E66F5), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xCEDBF5), onPrimaryContainer: Color(hex: 0x103887), inversePrimary: Color(hex: 0x9ABAFA), tint: Color(hex: 0xE2E9F5))
        ),
        .init(
            id: "lavender",
            dark: .init(primary: Color(hex: 0xB4BEFE), onPrimary: Color(hex: 0x2E3044), primaryContainer: Color(hex: 0x36384F), onPrimaryContainer: Color(hex: 0xE2E6FF), inversePrimary: Color(hex: 0x63698C), tint: Color(hex: 0x28293D)),
            light: .init(primary: Color(hex: 0x5D6ECE), onPrimary: Color(hex: 0xFFFFFF), primaryContainer: Color(hex: 0xDBE0F6), onPrimaryContainer: Color(hex: 0x3F4A8B), inversePrimary: Color(hex: 0xC0C9FE), tint: Color(hex: 0xE8EBF5))
        ),
    ]

    static func named(_ id: String?) -> CatppuccinAccent {
        all.first { $0.id == id } ?? all[3]
    }
}

struct SeimeiTheme: Identifiable {
    let id: String
    let name: String
    let darkLabel: String
    let lightLabel: String
    let dark: Tokens
    let light: Tokens

    func variantLabel(for scheme: ColorScheme) -> String {
        scheme == .dark ? darkLabel : lightLabel
    }

    func tokens(for scheme: ColorScheme, accent: String? = nil) -> Tokens {
        let base = scheme == .dark ? dark : light
        if (id == "catppuccin" || id == "oled"), let accent, !accent.isEmpty {
            let p = CatppuccinAccent.named(accent).palette(for: scheme)
            if id == "oled" {
                return base.withAccent(
                    CatppuccinAccent.Palette(
                        primary: p.primary,
                        onPrimary: p.onPrimary,
                        primaryContainer: scheme == .dark ? Color(hex: 0x1A1824) : p.primaryContainer,
                        onPrimaryContainer: p.onPrimaryContainer,
                        inversePrimary: p.inversePrimary,
                        tint: scheme == .dark ? Color(hex: 0x111116) : p.tint
                    )
                )
            }
            return base.withAccent(p)
        }
        return base
    }

    static let all: [SeimeiTheme] = [catppuccin, rosePine, gruvbox, nord, oled]

    static func all(including custom: SeimeiTheme?) -> [SeimeiTheme] {
        guard let custom else { return all }
        return all + [custom]
    }

    static func named(_ id: String, custom: SeimeiTheme? = nil) -> SeimeiTheme {
        if id == "custom", let custom { return custom }
        return all.first { $0.id == id } ?? catppuccin
    }

    static func fromServerCustom(_ custom: ServerCustomTheme) -> SeimeiTheme {
        SeimeiTheme(
            id: "custom",
            name: custom.name,
            darkLabel: custom.dark.label.isEmpty ? "Dark" : custom.dark.label,
            lightLabel: custom.light.label.isEmpty ? "Light" : custom.light.label,
            dark: tokensFromServerSide(custom.dark, fallback: catppuccin.dark),
            light: tokensFromServerSide(custom.light, fallback: catppuccin.light)
        )
    }

    private static func tokensFromServerSide(_ side: ServerThemeSide, fallback f: Tokens) -> Tokens {
        func col(_ key: String, _ def: Color) -> Color {
            side.tokens[key].flatMap(Color.init(hexString:)) ?? def
        }
        let parsedTints = side.tints.compactMap(Color.init(hexString:))
        return Tokens(
            surface: col("surface", f.surface),
            surfaceLow: col("surface-low", f.surfaceLow),
            surfaceLowest: col("surface-lowest", f.surfaceLowest),
            container: col("container", f.container),
            containerHigh: col("container-high", f.containerHigh),
            containerHighest: col("container-highest", f.containerHighest),
            primary: col("primary", f.primary),
            onPrimary: col("on-primary", f.onPrimary),
            primaryContainer: col("primary-container", f.primaryContainer),
            onPrimaryContainer: col("on-primary-container", f.onPrimaryContainer),
            inversePrimary: col("inverse-primary", f.inversePrimary),
            tint: col("tint", f.tint),
            tonal: col("tonal", f.tonal),
            onTonal: col("on-tonal", f.onTonal),
            ok: col("ok", f.ok),
            warn: col("warn", f.warn),
            error: col("error", f.error),
            text: col("text", f.text),
            text2: col("text-2", f.text2),
            text3: col("text-3", f.text3),
            outline: col("outline", f.outline),
            warnContainer: col("warn-container", f.warnContainer),
            onWarnContainer: col("on-warn-container", f.onWarnContainer),
            okContainer: col("ok-container", f.okContainer),
            onOkContainer: col("on-ok-container", f.onOkContainer),
            errorContainer: col("error-container", f.errorContainer),
            onErrorContainer: col("on-error-container", f.onErrorContainer),
            onWarn: col("on-warn", f.onWarn),
            chart1: f.chart1, chart2: f.chart2, chart3: f.chart3,
            chart4: f.chart4, chart5: f.chart5, chart6: f.chart6,
            tints: parsedTints.isEmpty ? f.tints : parsedTints
        )
    }

    private static let darkTints: [Color] = [
        Color(hex: 0x89B4FA), Color(hex: 0xA6E3A1), Color(hex: 0x94E2D5), Color(hex: 0xCBA6F7),
        Color(hex: 0xF5C2E7), Color(hex: 0xB4BEFE), Color(hex: 0xF9E2AF), Color(hex: 0x74C7EC),
        Color(hex: 0xEBA0AC), Color(hex: 0xFAB387),
    ]

    private static let lightTints: [Color] = [
        Color(hex: 0x1E66F5), Color(hex: 0x40A02B), Color(hex: 0x179299), Color(hex: 0x8839EF),
        Color(hex: 0xEA76CB), Color(hex: 0x7287FD), Color(hex: 0xDF8E1D), Color(hex: 0x209FB5),
        Color(hex: 0xE64553), Color(hex: 0xFE640B),
    ]

    static let catppuccin = SeimeiTheme(
        id: "catppuccin", name: "Catppuccin", darkLabel: "Mocha", lightLabel: "Latte",
        dark: Tokens(
            surface: Color(hex: 0x1E1E2E), surfaceLow: Color(hex: 0x181825), surfaceLowest: Color(hex: 0x11111B),
            container: Color(hex: 0x26263A), containerHigh: Color(hex: 0x313244), containerHighest: Color(hex: 0x3A3B50),
            primary: Color(hex: 0xCBA6F7), onPrimary: Color(hex: 0x2D1B47),
            primaryContainer: Color(hex: 0x3D3552), onPrimaryContainer: Color(hex: 0xECDCFF),
            inversePrimary: Color(hex: 0x7028D9), tint: Color(hex: 0x2A2633),
            tonal: Color(hex: 0x35384D), onTonal: Color(hex: 0xDFE3FF),
            ok: Color(hex: 0xA6E3A1), warn: Color(hex: 0xFAB387), error: Color(hex: 0xF38BA8),
            text: Color(hex: 0xCDD6F4), text2: Color(hex: 0xBAC2DE), text3: Color(hex: 0xA6ADC8),
            outline: Color(hex: 0x6C7086),
            warnContainer: Color(hex: 0x45393E), onWarnContainer: Color(hex: 0xFFDCC4),
            okContainer: Color(hex: 0x364142), onOkContainer: Color(hex: 0xC8F3C3),
            errorContainer: Color(hex: 0x45293A), onErrorContainer: Color(hex: 0xFFD0DC),
            onWarn: Color(hex: 0x3B2313),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70),
            chart4: Color(hex: 0xA87FFB), chart5: Color(hex: 0xE86399), chart6: Color(hex: 0xE5B53B),
            tints: darkTints
        ),
        light: Tokens(
            surface: Color(hex: 0xEFF1F5), surfaceLow: Color(hex: 0xE4E7EE), surfaceLowest: Color(hex: 0xDCE0E8),
            container: Color(hex: 0xF7F8FB), containerHigh: Color(hex: 0xEEF0F6), containerHighest: Color(hex: 0xDCE0E8),
            primary: Color(hex: 0x8839EF), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xDFD4F4), onPrimaryContainer: Color(hex: 0x4B1F83),
            inversePrimary: Color(hex: 0xC9A6F8), tint: Color(hex: 0xE9E6F5),
            tonal: Color(hex: 0xD6DBF1), onTonal: Color(hex: 0x525B91),
            ok: Color(hex: 0x3B9427), warn: Color(hex: 0xB54205), error: Color(hex: 0xBE0D33),
            text: Color(hex: 0x4C4F69), text2: Color(hex: 0x54576D), text3: Color(hex: 0x626579),
            outline: Color(hex: 0x848896),
            warnContainer: Color(hex: 0xF1DDD4), onWarnContainer: Color(hex: 0x7F3206),
            okContainer: Color(hex: 0xD6E6D9), onOkContainer: Color(hex: 0x205016),
            errorContainer: Color(hex: 0xEBD1DB), onErrorContainer: Color(hex: 0x69081C),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60),
            chart4: Color(hex: 0x7C4DFF), chart5: Color(hex: 0xC93772), chart6: Color(hex: 0xB8820E),
            tints: lightTints
        )
    )

    static let rosePine = SeimeiTheme(
        id: "rose-pine", name: "Ros\u{00E9} Pine", darkLabel: "Main", lightLabel: "Dawn",
        dark: Tokens(
            surface: Color(hex: 0x191724), surfaceLow: Color(hex: 0x16141F), surfaceLowest: Color(hex: 0x121019),
            container: Color(hex: 0x1F1D2E), containerHigh: Color(hex: 0x26233A), containerHighest: Color(hex: 0x2F2C45),
            primary: Color(hex: 0xC4A7E7), onPrimary: Color(hex: 0x322B3E),
            primaryContainer: Color(hex: 0x342E43), onPrimaryContainer: Color(hex: 0xE9DEF6),
            inversePrimary: Color(hex: 0x7F6C96), tint: Color(hex: 0x242031),
            tonal: Color(hex: 0x322C42), onTonal: Color(hex: 0xF7E4E3),
            ok: Color(hex: 0x9CCFD8), warn: Color(hex: 0xF6C177), error: Color(hex: 0xEB6F92),
            text: Color(hex: 0xE0DEF4), text2: Color(hex: 0xC5C2DC), text3: Color(hex: 0x908CAA),
            outline: Color(hex: 0x6E6A86),
            warnContainer: Color(hex: 0x413633), onWarnContainer: Color(hex: 0xFBE2C0),
            okContainer: Color(hex: 0x313844), onOkContainer: Color(hex: 0xD1E9ED),
            errorContainer: Color(hex: 0x3F2738), onErrorContainer: Color(hex: 0xF6BDCD),
            onWarn: Color(hex: 0x362A1A),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70),
            chart4: Color(hex: 0xA87FFB), chart5: Color(hex: 0xE86399), chart6: Color(hex: 0xE5B53B),
            tints: darkTints
        ),
        light: Tokens(
            surface: Color(hex: 0xFAF4ED), surfaceLow: Color(hex: 0xF4EDE8), surfaceLowest: Color(hex: 0xEFE6DF),
            container: Color(hex: 0xFFFAF3), containerHigh: Color(hex: 0xFAF3EB), containerHighest: Color(hex: 0xE8DFD8),
            primary: Color(hex: 0x7F6C96), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xE9E0E2), onPrimaryContainer: Color(hex: 0x4F435D),
            inversePrimary: Color(hex: 0xC4A7E7), tint: Color(hex: 0xF3ECE8),
            tonal: Color(hex: 0xF9E9E3), onTonal: Color(hex: 0x7F5F76),
            ok: Color(hex: 0x286983), warn: Color(hex: 0x8F5B1A), error: Color(hex: 0xA34B64),
            text: Color(hex: 0x575279), text2: Color(hex: 0x635D7F), text3: Color(hex: 0x6B6882),
            outline: Color(hex: 0x8C8798),
            warnContainer: Color(hex: 0xF8E8D3), onWarnContainer: Color(hex: 0x754E1A),
            okContainer: Color(hex: 0xDDE1DE), onOkContainer: Color(hex: 0x143442),
            errorContainer: Color(hex: 0xF0E0DD), onErrorContainer: Color(hex: 0x5A323D),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60),
            chart4: Color(hex: 0x7C4DFF), chart5: Color(hex: 0xC93772), chart6: Color(hex: 0xB8820E),
            tints: lightTints
        )
    )

    static let gruvbox = SeimeiTheme(
        id: "gruvbox", name: "Gruvbox", darkLabel: "Dark", lightLabel: "Light",
        dark: Tokens(
            surface: Color(hex: 0x282828), surfaceLow: Color(hex: 0x1D2021), surfaceLowest: Color(hex: 0x141617),
            container: Color(hex: 0x32302F), containerHigh: Color(hex: 0x3C3836), containerHighest: Color(hex: 0x504945),
            primary: Color(hex: 0xFABD2F), onPrimary: Color(hex: 0x3D341B),
            primaryContainer: Color(hex: 0x4A4029), onPrimaryContainer: Color(hex: 0xFDE6B0),
            inversePrimary: Color(hex: 0xA06811), tint: Color(hex: 0x332F28),
            tonal: Color(hex: 0x403F3C), onTonal: Color(hex: 0xCDDBD6),
            ok: Color(hex: 0xB8BB26), warn: Color(hex: 0xFE8019), error: Color(hex: 0xFB4934),
            text: Color(hex: 0xEBDBB2), text2: Color(hex: 0xD5C4A1), text3: Color(hex: 0xBDAE93),
            outline: Color(hex: 0x7C6F64),
            warnContainer: Color(hex: 0x4F3825), onWarnContainer: Color(hex: 0xFFC595),
            okContainer: Color(hex: 0x424228), onOkContainer: Color(hex: 0xDEE09B),
            errorContainer: Color(hex: 0x4E2E2A), onErrorContainer: Color(hex: 0xFDABA2),
            onWarn: Color(hex: 0x381C06),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70),
            chart4: Color(hex: 0xA87FFB), chart5: Color(hex: 0xE86399), chart6: Color(hex: 0xE5B53B),
            tints: darkTints
        ),
        light: Tokens(
            surface: Color(hex: 0xFBF1C7), surfaceLow: Color(hex: 0xF2E5BC), surfaceLowest: Color(hex: 0xEBDBB2),
            container: Color(hex: 0xF9F5D7), containerHigh: Color(hex: 0xF5ECCB), containerHighest: Color(hex: 0xEBDBB2),
            primary: Color(hex: 0xA06811), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xF0DDAA), onPrimaryContainer: Color(hex: 0x64410B),
            inversePrimary: Color(hex: 0xFABD2F), tint: Color(hex: 0xF4E8BD),
            tonal: Color(hex: 0xD7E1CA), onTonal: Color(hex: 0x29484D),
            ok: Color(hex: 0x79740E), warn: Color(hex: 0xAF3A03), error: Color(hex: 0x9D0006),
            text: Color(hex: 0x3C3836), text2: Color(hex: 0x504945), text3: Color(hex: 0x665C54),
            outline: Color(hex: 0x958775),
            warnContainer: Color(hex: 0xF0D7AC), onWarnContainer: Color(hex: 0x581D02),
            okContainer: Color(hex: 0xE9E0AD), onOkContainer: Color(hex: 0x3C3A07),
            errorContainer: Color(hex: 0xEECFBC), onErrorContainer: Color(hex: 0x4E0003),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60),
            chart4: Color(hex: 0x7C4DFF), chart5: Color(hex: 0xC93772), chart6: Color(hex: 0xB8820E),
            tints: lightTints
        )
    )

    static let nord = SeimeiTheme(
        id: "nord", name: "Nord", darkLabel: "Polar Night", lightLabel: "Snow Storm",
        dark: Tokens(
            surface: Color(hex: 0x2E3440), surfaceLow: Color(hex: 0x292E39), surfaceLowest: Color(hex: 0x242933),
            container: Color(hex: 0x3B4252), containerHigh: Color(hex: 0x434C5E), containerHighest: Color(hex: 0x4C566A),
            primary: Color(hex: 0x88C0D0), onPrimary: Color(hex: 0x36444F),
            primaryContainer: Color(hex: 0x3C4A57), onPrimaryContainer: Color(hex: 0xD2E7ED),
            inversePrimary: Color(hex: 0x56779E), tint: Color(hex: 0x323A47),
            tonal: Color(hex: 0x475164), onTonal: Color(hex: 0xCDD9E6),
            ok: Color(hex: 0xA3BE8C), warn: Color(hex: 0xD08770), error: Color(hex: 0xBF616A),
            text: Color(hex: 0xECEFF4), text2: Color(hex: 0xE5E9F0), text3: Color(hex: 0xD8DEE9),
            outline: Color(hex: 0x737F96),
            warnContainer: Color(hex: 0x4B4349), onWarnContainer: Color(hex: 0xE9C8BD),
            okContainer: Color(hex: 0x434D4E), onOkContainer: Color(hex: 0xD5E1CA),
            errorContainer: Color(hex: 0x483C48), onErrorContainer: Color(hex: 0xE2B6BA),
            onWarn: Color(hex: 0x2E1E19),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70),
            chart4: Color(hex: 0xA87FFB), chart5: Color(hex: 0xE86399), chart6: Color(hex: 0xE5B53B),
            tints: darkTints
        ),
        light: Tokens(
            surface: Color(hex: 0xECEFF4), surfaceLow: Color(hex: 0xE1E6EE), surfaceLowest: Color(hex: 0xD8DEE9),
            container: Color(hex: 0xF5F7FA), containerHigh: Color(hex: 0xEBEEF4), containerHighest: Color(hex: 0xD8DEE9),
            primary: Color(hex: 0x56779E), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xD5DDE8), onPrimaryContainer: Color(hex: 0x34475F),
            inversePrimary: Color(hex: 0x88C0D0), tint: Color(hex: 0xE4EAF2),
            tonal: Color(hex: 0xE5EDEF), onTonal: Color(hex: 0x50646B),
            ok: Color(hex: 0x5E8A4A), warn: Color(hex: 0x9A4E2C), error: Color(hex: 0xA8414B),
            text: Color(hex: 0x2E3440), text2: Color(hex: 0x3B4252), text3: Color(hex: 0x4C566A),
            outline: Color(hex: 0x7E8696),
            warnContainer: Color(hex: 0xE4DBDB), onWarnContainer: Color(hex: 0x5A3220),
            okContainer: Color(hex: 0xD8E1DC), onOkContainer: Color(hex: 0x2F4525),
            errorContainer: Color(hex: 0xE6DBE1), onErrorContainer: Color(hex: 0x603035),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60),
            chart4: Color(hex: 0x7C4DFF), chart5: Color(hex: 0xC93772), chart6: Color(hex: 0xB8820E),
            tints: lightTints
        )
    )

    static let oled = SeimeiTheme(
        id: "oled", name: "OLED", darkLabel: "Black", lightLabel: "White",
        dark: Tokens(
            surface: Color(hex: 0x000000), surfaceLow: Color(hex: 0x000000), surfaceLowest: Color(hex: 0x0D0D12),
            container: Color(hex: 0x14141A), containerHigh: Color(hex: 0x1D1D25), containerHighest: Color(hex: 0x272732),
            primary: Color(hex: 0xCBA6F7), onPrimary: Color(hex: 0x2D1B47),
            primaryContainer: Color(hex: 0x1A1824), onPrimaryContainer: Color(hex: 0xECDCFF),
            inversePrimary: Color(hex: 0x7028D9), tint: Color(hex: 0x111116),
            tonal: Color(hex: 0x20202B), onTonal: Color(hex: 0xE4E6F5),
            ok: Color(hex: 0xA6E3A1), warn: Color(hex: 0xFAB387), error: Color(hex: 0xF38BA8),
            text: Color(hex: 0xF0F2FA), text2: Color(hex: 0xC2C6D8), text3: Color(hex: 0x8E93A8),
            outline: Color(hex: 0x525568),
            warnContainer: Color(hex: 0x2D211B), onWarnContainer: Color(hex: 0xFFDCC4),
            okContainer: Color(hex: 0x1E291F), onOkContainer: Color(hex: 0xC8F3C3),
            errorContainer: Color(hex: 0x301B24), onErrorContainer: Color(hex: 0xFFD0DC),
            onWarn: Color(hex: 0x3B2313),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70),
            chart4: Color(hex: 0xA87FFB), chart5: Color(hex: 0xE86399), chart6: Color(hex: 0xE5B53B),
            tints: darkTints
        ),
        light: Tokens(
            surface: Color(hex: 0xFFFFFF), surfaceLow: Color(hex: 0xF6F6FA), surfaceLowest: Color(hex: 0xEEEEF4),
            container: Color(hex: 0xF2F2F7), containerHigh: Color(hex: 0xE8E8F0), containerHighest: Color(hex: 0xDCDCE6),
            primary: Color(hex: 0x8839EF), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xDFD4F4), onPrimaryContainer: Color(hex: 0x4B1F83),
            inversePrimary: Color(hex: 0xC9A6F8), tint: Color(hex: 0xE9E6F5),
            tonal: Color(hex: 0xE2E4F0), onTonal: Color(hex: 0x3A3D52),
            ok: Color(hex: 0x3B9427), warn: Color(hex: 0xB54205), error: Color(hex: 0xBE0D33),
            text: Color(hex: 0x1C1D24), text2: Color(hex: 0x45475A), text3: Color(hex: 0x66697D),
            outline: Color(hex: 0x8A8D9E),
            warnContainer: Color(hex: 0xF1DDD4), onWarnContainer: Color(hex: 0x7F3206),
            okContainer: Color(hex: 0xD6E6D9), onOkContainer: Color(hex: 0x205016),
            errorContainer: Color(hex: 0xEBD1DB), onErrorContainer: Color(hex: 0x69081C),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60),
            chart4: Color(hex: 0x7C4DFF), chart5: Color(hex: 0xC93772), chart6: Color(hex: 0xB8820E),
            tints: lightTints
        )
    )
}

/// Segmented list corner radii matching Android's `segment(i, n)`: large outer corners, 4 pt inner corners.
func segmentShape(index: Int, count: Int, outer: CGFloat = 20, inner: CGFloat = 4) -> UnevenRoundedRectangle {
    let top: CGFloat = index == 0 ? outer : inner
    let bottom: CGFloat = index == count - 1 ? outer : inner
    return UnevenRoundedRectangle(
        topLeadingRadius: top,
        bottomLeadingRadius: bottom,
        bottomTrailingRadius: bottom,
        topTrailingRadius: top,
        style: .continuous
    )
}

/// Interwoven five-point seiman star emblem matching Android's `ic_seimei_monochrome`.
struct SeimanGlyph: View {
    var size: CGFloat = 24
    var color: Color

    var body: some View {
        Canvas { ctx, sz in
            let cx = sz.width / 2
            let cy = sz.height / 2
            let r = min(sz.width, sz.height) * 0.44
            var pts: [CGPoint] = []
            for k in 0..<5 {
                let angle = -Double.pi / 2 + Double(k) * 2 * Double.pi / 5
                pts.append(CGPoint(x: cx + CGFloat(cos(angle)) * r, y: cy + CGFloat(sin(angle)) * r))
            }
            var path = Path()
            let order = [0, 2, 4, 1, 3, 0]
            path.move(to: pts[order[0]])
            for idx in order.dropFirst() {
                path.addLine(to: pts[idx])
            }
            ctx.stroke(
                path,
                with: .color(color),
                style: StrokeStyle(lineWidth: max(1.6, size * 0.115), lineCap: .round, lineJoin: .round)
            )
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

private struct TokensKey: EnvironmentKey {
    static let defaultValue = SeimeiTheme.catppuccin.dark
}

extension EnvironmentValues {
    var tokens: Tokens {
        get { self[TokensKey.self] }
        set { self[TokensKey.self] = newValue }
    }
}

extension Color {
    init(hex: UInt32, alpha: Double = 1.0) {
        self.init(
            red: Double((hex >> 16) & 0xFF) / 255.0,
            green: Double((hex >> 8) & 0xFF) / 255.0,
            blue: Double(hex & 0xFF) / 255.0,
            opacity: alpha
        )
    }

    init?(hexString: String) {
        var raw = hexString.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.hasPrefix("#") { raw.removeFirst() }
        if raw.count == 3 {
            raw = raw.map { "\($0)\($0)" }.joined()
        }
        guard raw.count == 6, let value = UInt32(raw, radix: 16) else { return nil }
        self.init(hex: value)
    }
}
