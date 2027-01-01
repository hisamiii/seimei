import SeimeiKit
import SwiftUI

/// Appearance override: follow system, force light, or force dark.
enum ThemeMode: String, CaseIterable, Identifiable {
    case system, light, dark
    var id: String { rawValue }
    var label: String { switch self { case .system: "System"; case .light: "Light"; case .dark: "Dark" } }
    var preferredColorScheme: ColorScheme? { switch self { case .system: nil; case .light: .light; case .dark: .dark } }
}

/// Semantic color tokens matching `web/themes/*.json`.
struct Tokens: Equatable {
    let surface, surfaceLow, surfaceLowest, container, containerHigh, containerHighest: Color
    var primary, onPrimary, primaryContainer, onPrimaryContainer, inversePrimary, tint: Color
    let tonal, onTonal, ok, warn, error, text, text2, text3, outline: Color
    let warnContainer, onWarnContainer, okContainer, onOkContainer, errorContainer, onErrorContainer, onWarn: Color
    let tints: [Color]

    init(
        surface: Color, surfaceLow: Color, surfaceLowest: Color, container: Color, containerHigh: Color, containerHighest: Color,
        primary: Color, onPrimary: Color, primaryContainer: Color, onPrimaryContainer: Color, inversePrimary: Color, tint: Color,
        tonal: Color, onTonal: Color, ok: Color, warn: Color, error: Color, text: Color, text2: Color, text3: Color, outline: Color,
        warnContainer: Color, onWarnContainer: Color, okContainer: Color, onOkContainer: Color, errorContainer: Color, onErrorContainer: Color,
        onWarn: Color, tints: [Color]
    ) {
        self.surface = surface; self.surfaceLow = surfaceLow; self.surfaceLowest = surfaceLowest
        self.container = container; self.containerHigh = containerHigh; self.containerHighest = containerHighest
        self.primary = primary; self.onPrimary = onPrimary; self.primaryContainer = primaryContainer
        self.onPrimaryContainer = onPrimaryContainer; self.inversePrimary = inversePrimary; self.tint = tint
        self.tonal = tonal; self.onTonal = onTonal; self.ok = ok; self.warn = warn; self.error = error
        self.text = text; self.text2 = text2; self.text3 = text3; self.outline = outline
        self.warnContainer = warnContainer; self.onWarnContainer = onWarnContainer
        self.okContainer = okContainer; self.onOkContainer = onOkContainer
        self.errorContainer = errorContainer; self.onErrorContainer = onErrorContainer
        self.onWarn = onWarn; self.tints = tints
    }

    /// Compact positional initializer from 28 hex values matching the field order above.
    init(hex h: [UInt32], tints: [UInt32]) {
        let c = h.map { Color(hex: $0) }
        self.init(
            surface: c[0], surfaceLow: c[1], surfaceLowest: c[2], container: c[3], containerHigh: c[4], containerHighest: c[5],
            primary: c[6], onPrimary: c[7], primaryContainer: c[8], onPrimaryContainer: c[9], inversePrimary: c[10], tint: c[11],
            tonal: c[12], onTonal: c[13], ok: c[14], warn: c[15], error: c[16], text: c[17], text2: c[18], text3: c[19], outline: c[20],
            warnContainer: c[21], onWarnContainer: c[22], okContainer: c[23], onOkContainer: c[24], errorContainer: c[25], onErrorContainer: c[26],
            onWarn: c[27], tints: tints.map { Color(hex: $0) }
        )
    }

    func withAccent(_ a: CatppuccinAccent.Palette) -> Tokens {
        var copy = self
        copy.primary = a.primary; copy.onPrimary = a.onPrimary
        copy.primaryContainer = a.primaryContainer; copy.onPrimaryContainer = a.onPrimaryContainer
        copy.inversePrimary = a.inversePrimary; copy.tint = a.tint
        return copy
    }

    /// Stable color from `tints` for a project or agent name.
    func projectTint(_ name: String) -> Color {
        guard !tints.isEmpty else { return primary }
        var h: UInt32 = 2_166_136_261
        for b in name.utf8 { h ^= UInt32(b); h = h &* 16_777_619 }
        return tints[Int(h % UInt32(tints.count))]
    }
}

/// Catppuccin accent palette entries from `web/themes/catppuccin.json`.
struct CatppuccinAccent: Identifiable {
    struct Palette {
        let primary, onPrimary, primaryContainer, onPrimaryContainer, inversePrimary, tint: Color
        init(primary: Color, onPrimary: Color, primaryContainer: Color, onPrimaryContainer: Color, inversePrimary: Color, tint: Color) {
            self.primary = primary; self.onPrimary = onPrimary; self.primaryContainer = primaryContainer
            self.onPrimaryContainer = onPrimaryContainer; self.inversePrimary = inversePrimary; self.tint = tint
        }
        init(_ h: [UInt32]) {
            self.init(primary: Color(hex: h[0]), onPrimary: Color(hex: h[1]), primaryContainer: Color(hex: h[2]),
                      onPrimaryContainer: Color(hex: h[3]), inversePrimary: Color(hex: h[4]), tint: Color(hex: h[5]))
        }
    }

    let id: String
    let dark, light: Palette
    func palette(for scheme: ColorScheme) -> Palette { scheme == .dark ? dark : light }
    static let defaultId = "mauve"

    private static let table: [(String, [UInt32], [UInt32])] = [
        ("rosewater", [0xF5E0DC, 0x3A363E, 0x403D4A, 0xFBF3F2, 0x877B79, 0x2D2C3A], [0x9F6456, 0xFFFFFF, 0xECE1E1, 0x794C42, 0xEFCAC2, 0xEEEBED]),
        ("flamingo",  [0xF2CDCD, 0x3A333B, 0x403A47, 0xFAECEC, 0x857171, 0x2D2A39], [0xAD5E5E, 0xFFFFFF, 0xECDEE1, 0x7A4242, 0xF0C2C2, 0xEEEAED]),
        ("pink",      [0xF5C2E7, 0x3A3140, 0x40384C, 0xFBE8F6, 0x876B7F, 0x2D293B], [0xA95493, 0xFFFFFF, 0xEEDDEE, 0x814170, 0xF6C1E8, 0xEFEAF2]),
        ("mauve",     [0xCBA6F7, 0x2D1B47, 0x3D3552, 0xECDCFF, 0x7028D9, 0x2A2633], [0x8839EF, 0xFFFFFF, 0xDFD4F4, 0x4B1F83, 0xC9A6F8, 0xE9E6F5]),
        ("red",       [0xF38BA8, 0x3A2734, 0x402F42, 0xFAD3DE, 0x864C5C, 0x2D2637], [0xD20F39, 0xFFFFFF, 0xEACDD7, 0x74081F, 0xEB93A6, 0xEDE3EA]),
        ("maroon",    [0xEBA0AC, 0x382B35, 0x3F3342, 0xF7DBDF, 0x81585F, 0x2C2737], [0xD43F4D, 0xFFFFFF, 0xEED5DB, 0x7F262E, 0xF4ABB2, 0xEEE7EB]),
        ("peach",     [0xFAB387, 0x3B2E2E, 0x41363C, 0xFDE2D1, 0x8A624A, 0x2D2834], [0xC74E0B, 0xFFFFFF, 0xF1DAD0, 0x8C3706, 0xFFB991, 0xF0E9E7]),
        ("yellow",    [0xF9E2AF, 0x3B3736, 0x413D43, 0xFDF4E1, 0x897C60, 0x2D2C37], [0xA06715, 0xFFFFFF, 0xECE1D2, 0x7B4E10, 0xF1CC99, 0xEEEBE8]),
        ("green",     [0xA6E3A1, 0x2C3733, 0x343E40, 0xDDF4DB, 0x5B7D59, 0x282C36], [0x358323, 0xFFFFFF, 0xD3E4D5, 0x235818, 0xA9D4A0, 0xE4ECE9]),
        ("teal",      [0x94E2D5, 0x29373C, 0x313D49, 0xD6F4EF, 0x517C75, 0x262C3A], [0x148187, 0xFFFFFF, 0xCCE2E6, 0x0D5054, 0x97CED1, 0xE2EBEF]),
        ("sky",       [0x89DCEB, 0x273640, 0x2F3C4C, 0xD2F2F7, 0x4B7981, 0x252B3B], [0x047CAD, 0xFFFFFF, 0xC9E5F2, 0x025B7E, 0x8ED6F3, 0xE1ECF4]),
        ("sapphire",  [0x74C7EC, 0x233241, 0x2C394C, 0xCAEAF8, 0x406D82, 0x242A3B], [0x1A7D8E, 0xFFFFFF, 0xCEE4EB, 0x125764, 0x9BD4DE, 0xE3ECF1]),
        ("blue",      [0x89B4FA, 0x272E43, 0x2F364F, 0xD2E2FD, 0x4B638A, 0x25283C], [0x1E66F5, 0xFFFFFF, 0xCEDBF5, 0x103887, 0x9ABAFA, 0xE2E9F5]),
        ("lavender",  [0xB4BEFE, 0x2E3044, 0x36384F, 0xE2E6FF, 0x63698C, 0x28293D], [0x5D6ECE, 0xFFFFFF, 0xDBE0F6, 0x3F4A8B, 0xC0C9FE, 0xE8EBF5]),
    ]

    static let all: [CatppuccinAccent] = table.map { CatppuccinAccent(id: $0.0, dark: Palette($0.1), light: Palette($0.2)) }
    static func named(_ id: String?) -> CatppuccinAccent { all.first { $0.id == id } ?? all[3] }
}

struct SeimeiTheme: Identifiable {
    let id, name, darkLabel, lightLabel: String
    let dark, light: Tokens

    func variantLabel(for scheme: ColorScheme) -> String { scheme == .dark ? darkLabel : lightLabel }

    func tokens(for scheme: ColorScheme, accent: String? = nil) -> Tokens {
        let base = scheme == .dark ? dark : light
        guard (id == "catppuccin" || id == "oled"), let accent, !accent.isEmpty else { return base }
        let p = CatppuccinAccent.named(accent).palette(for: scheme)
        if id == "oled" {
            return base.withAccent(.init(
                primary: p.primary, onPrimary: p.onPrimary,
                primaryContainer: scheme == .dark ? Color(hex: 0x1A1824) : p.primaryContainer,
                onPrimaryContainer: p.onPrimaryContainer, inversePrimary: p.inversePrimary,
                tint: scheme == .dark ? Color(hex: 0x111116) : p.tint
            ))
        }
        return base.withAccent(p)
    }

    static let all: [SeimeiTheme] = [catppuccin, rosePine, gruvbox, nord, oled]
    static func all(including custom: SeimeiTheme?) -> [SeimeiTheme] { custom.map { all + [$0] } ?? all }
    static func named(_ id: String, custom: SeimeiTheme? = nil) -> SeimeiTheme {
        if id == "custom", let custom { return custom }
        return all.first { $0.id == id } ?? catppuccin
    }

    static func fromServerCustom(_ custom: ServerCustomTheme) -> SeimeiTheme {
        SeimeiTheme(
            id: "custom", name: custom.name,
            darkLabel: custom.dark.label.isEmpty ? "Dark" : custom.dark.label,
            lightLabel: custom.light.label.isEmpty ? "Light" : custom.light.label,
            dark: tokensFromServerSide(custom.dark, fallback: catppuccin.dark),
            light: tokensFromServerSide(custom.light, fallback: catppuccin.light)
        )
    }

    private static func tokensFromServerSide(_ side: ServerThemeSide, fallback f: Tokens) -> Tokens {
        func col(_ k: String, _ d: Color) -> Color { side.tokens[k].flatMap(Color.init(hexString:)) ?? d }
        let parsed = side.tints.compactMap(Color.init(hexString:))
        return Tokens(
            surface: col("surface", f.surface), surfaceLow: col("surface-low", f.surfaceLow), surfaceLowest: col("surface-lowest", f.surfaceLowest),
            container: col("container", f.container), containerHigh: col("container-high", f.containerHigh), containerHighest: col("container-highest", f.containerHighest),
            primary: col("primary", f.primary), onPrimary: col("on-primary", f.onPrimary), primaryContainer: col("primary-container", f.primaryContainer),
            onPrimaryContainer: col("on-primary-container", f.onPrimaryContainer), inversePrimary: col("inverse-primary", f.inversePrimary), tint: col("tint", f.tint),
            tonal: col("tonal", f.tonal), onTonal: col("on-tonal", f.onTonal), ok: col("ok", f.ok), warn: col("warn", f.warn), error: col("error", f.error),
            text: col("text", f.text), text2: col("text-2", f.text2), text3: col("text-3", f.text3), outline: col("outline", f.outline),
            warnContainer: col("warn-container", f.warnContainer), onWarnContainer: col("on-warn-container", f.onWarnContainer),
            okContainer: col("ok-container", f.okContainer), onOkContainer: col("on-ok-container", f.onOkContainer),
            errorContainer: col("error-container", f.errorContainer), onErrorContainer: col("on-error-container", f.onErrorContainer),
            onWarn: col("on-warn", f.onWarn), tints: parsed.isEmpty ? f.tints : parsed
        )
    }

    private static let catDarkTints: [UInt32] = [0x89B4FA, 0xA6E3A1, 0x94E2D5, 0xCBA6F7, 0xF5C2E7, 0xB4BEFE, 0xF9E2AF, 0x74C7EC, 0xEBA0AC, 0xFAB387]
    private static let catLightTints: [UInt32] = [0x1E66F5, 0x40A02B, 0x179299, 0x8839EF, 0xEA76CB, 0x7287FD, 0xDF8E1D, 0x209FB5, 0xE64553, 0xFE640B]

    static let catppuccin = SeimeiTheme(
        id: "catppuccin", name: "Catppuccin", darkLabel: "Mocha", lightLabel: "Latte",
        dark: Tokens(hex: [0x1E1E2E, 0x181825, 0x11111B, 0x26263A, 0x313244, 0x3A3B50, 0xCBA6F7, 0x2D1B47, 0x3D3552, 0xECDCFF, 0x7028D9, 0x2A2633, 0x35384D, 0xDFE3FF, 0xA6E3A1, 0xFAB387, 0xF38BA8, 0xCDD6F4, 0xBAC2DE, 0xA6ADC8, 0x6C7086, 0x45393E, 0xFFDCC4, 0x364142, 0xC8F3C3, 0x45293A, 0xFFD0DC, 0x3B2313], tints: catDarkTints),
        light: Tokens(hex: [0xEFF1F5, 0xF5F6FA, 0xFFFFFF, 0xE6E9EF, 0xDCE0E8, 0xCCD0DA, 0x8839EF, 0xFFFFFF, 0xDFD4F4, 0x4B1F83, 0xC9A6F8, 0xE9E6F5, 0xD6DBF1, 0x525B91, 0x2F801F, 0xB54205, 0xBE0D33, 0x4C4F69, 0x54576D, 0x5B5E72, 0x767A8A, 0xF1DDD4, 0x7F3206, 0xD6E6D9, 0x205016, 0xEBD1DB, 0x69081C, 0xFFFFFF], tints: catLightTints)
    )

    static let rosePine = SeimeiTheme(
        id: "rose-pine", name: "Ros\u{00E9} Pine", darkLabel: "Main", lightLabel: "Dawn",
        dark: Tokens(hex: [0x191724, 0x16141F, 0x121019, 0x1F1D2E, 0x26233A, 0x2F2C45, 0xC4A7E7, 0x322B3E, 0x342E43, 0xE9DEF6, 0x6C5C7F, 0x252132, 0x322C42, 0xF7E4E3, 0x9CCFD8, 0xF6C177, 0xEB6F92, 0xE0DEF4, 0xC5C2DC, 0x908CAA, 0x6E6A86, 0x413633, 0xFBE2C0, 0x313844, 0xD1E9ED, 0x3F2738, 0xF6BDCD, 0x362A1A],
                     tints: [0x9CCFD8, 0xC4A7E7, 0xEBBCBA, 0xF6C177, 0xEB6F92, 0x31748F, 0xE0DEF4, 0x908CAA, 0xC4A7E7, 0x9CCFD8]),
        light: Tokens(hex: [0xFAF4ED, 0xF4EDE8, 0xEFE6DF, 0xFFFAF3, 0xFAF3EB, 0xE8DFD8, 0x7F6C96, 0xFFFFFF, 0xE9E0E2, 0x4F435D, 0xCDC3D8, 0xF4EDE9, 0xF9E9E3, 0x7F5F76, 0x286983, 0x8F5B1A, 0xA34B64, 0x575279, 0x635D7F, 0x6B6882, 0x8C8798, 0xF8E8D3, 0x754E1A, 0xDDE1DE, 0x143442, 0xF0E0DD, 0x5A323D, 0xFFFFFF],
                      tints: [0x56949F, 0x907AA9, 0xD7827E, 0xEA9D34, 0xB4637A, 0x286983, 0x575279, 0x797593, 0x907AA9, 0x56949F])
    )

    static let gruvbox = SeimeiTheme(
        id: "gruvbox", name: "Gruvbox", darkLabel: "Dark", lightLabel: "Light",
        dark: Tokens(hex: [0x282828, 0x1D2021, 0x141617, 0x32302F, 0x3C3836, 0x504945, 0xFABD2F, 0x3D341B, 0x4A4029, 0xFDE6B0, 0x735512, 0x373228, 0x403F3C, 0xCDDBD6, 0xB8BB26, 0xFE8019, 0xFC6B5A, 0xEBDBB2, 0xD5C4A1, 0xBDAE93, 0x8A7C70, 0x4F3825, 0xFFC595, 0x424228, 0xDEE09B, 0x4E2E2A, 0xFDABA2, 0x381C06],
                     tints: [0x83A598, 0xB8BB26, 0x8EC07C, 0xD3869B, 0xFABD2F, 0xFE8019, 0xFB4934, 0x83A598, 0x8EC07C, 0xD3869B]),
        light: Tokens(hex: [0xFBF1C7, 0xF2E5BC, 0xEBDBB2, 0xF9F5D7, 0xF5ECCB, 0xEBDBB2, 0x8A570B, 0xFFFFFF, 0xF0DDAA, 0x64410B, 0xDEC195, 0xF7EABC, 0xD7E1CA, 0x29484D, 0x79740E, 0xAF3A03, 0x9D0006, 0x3C3836, 0x504945, 0x665C54, 0x827564, 0xF0D7AC, 0x581D02, 0xE9E0AD, 0x3C3A07, 0xEECFAC, 0x4E0003, 0xFFFFFF],
                      tints: [0x076678, 0x79740E, 0x427B58, 0x8F3F71, 0xB57614, 0xAF3A03, 0x9D0006, 0x076678, 0x427B58, 0x8F3F71])
    )

    static let nord = SeimeiTheme(
        id: "nord", name: "Nord", darkLabel: "Polar Night", lightLabel: "Snow Storm",
        dark: Tokens(hex: [0x2E3440, 0x292E39, 0x242933, 0x3B4252, 0x434C5E, 0x4C566A, 0x88C0D0, 0x36444F, 0x3C4A57, 0xD2E7ED, 0x4B6A72, 0x343E4A, 0x475164, 0xCDD9E6, 0xA3BE8C, 0xE2A18A, 0xEE9BA3, 0xECEFF4, 0xE5E9F0, 0xD8DEE9, 0x8592AA, 0x4B4349, 0xE9C8BD, 0x434D4E, 0xD5E1CA, 0x483C48, 0xE2B6BA, 0x2E1E19],
                     tints: [0x88C0D0, 0xA3BE8C, 0x8FBCBB, 0xB48EAD, 0xEBCB8B, 0x81A1C1, 0xD08770, 0x5E81AC, 0xBF616A, 0x8FBCBB]),
        light: Tokens(hex: [0xECEFF4, 0xE1E6EE, 0xD8DEE9, 0xF5F7FA, 0xEBEEF4, 0xD8DEE9, 0x43658E, 0xFFFFFF, 0xD5DDE8, 0x34475F, 0xB7C6DA, 0xE3E8F0, 0xE5EDEF, 0x50646B, 0x4A7638, 0x9A4E2C, 0xA8414B, 0x2E3440, 0x3B4252, 0x4C566A, 0x737B8C, 0xE4DBDB, 0x5A3220, 0xD8E1DC, 0x2F4525, 0xE6DBE1, 0x603035, 0xFFFFFF],
                      tints: [0x5E81AC, 0x5E8A4A, 0x4C8A89, 0x8C6A8A, 0xB08A3E, 0x4C6A8F, 0xB3633F, 0x3B5A80, 0xBF616A, 0x4C8A89])
    )

    static let oled = SeimeiTheme(
        id: "oled", name: "OLED", darkLabel: "Black", lightLabel: "White",
        dark: Tokens(hex: [0x000000, 0x000000, 0x0D0D12, 0x14141A, 0x1D1D25, 0x272732, 0xCBA6F7, 0x2D1B47, 0x1A1824, 0xECDCFF, 0x7028D9, 0x111116, 0x20202B, 0xE4E6F5, 0xA6E3A1, 0xFAB387, 0xF38BA8, 0xF0F2FA, 0xC2C6D8, 0x8E93A8, 0x525568, 0x2D211B, 0xFFDCC4, 0x1E291F, 0xC8F3C3, 0x301B24, 0xFFD0DC, 0x3B2313], tints: catDarkTints),
        light: Tokens(hex: [0xFFFFFF, 0xF6F6FA, 0xEEEEF4, 0xF2F2F7, 0xE8E8F0, 0xDCDCE6, 0x8839EF, 0xFFFFFF, 0xDFD4F4, 0x4B1F83, 0xC9A6F8, 0xE9E6F5, 0xE2E4F0, 0x3A3D52, 0x2F801F, 0xB54205, 0xBE0D33, 0x1C1D24, 0x45475A, 0x66697D, 0x8A8D9E, 0xF1DDD4, 0x7F3206, 0xD6E6D9, 0x205016, 0xEBD1DB, 0x69081C, 0xFFFFFF], tints: catLightTints)
    )
}

/// Segmented list corner radii matching Android's `segment(i, n)`: large outer corners, 4 pt inner corners.
func segmentShape(index: Int, count: Int, outer: CGFloat = 20, inner: CGFloat = 4) -> UnevenRoundedRectangle {
    let top: CGFloat = index == 0 ? outer : inner
    let bottom: CGFloat = index == count - 1 ? outer : inner
    return UnevenRoundedRectangle(topLeadingRadius: top, bottomLeadingRadius: bottom, bottomTrailingRadius: bottom, topTrailingRadius: top, style: .continuous)
}

/// Interwoven five-point seiman star emblem matching Android's `ic_seimei_monochrome`.
struct SeimanGlyph: View {
    var size: CGFloat = 24
    var color: Color

    var body: some View {
        Canvas { ctx, sz in
            let cx = sz.width / 2, cy = sz.height / 2, r = min(sz.width, sz.height) * 0.44
            let pts = (0..<5).map { k -> CGPoint in
                let a = -Double.pi / 2 + Double(k) * 2 * Double.pi / 5
                return CGPoint(x: cx + CGFloat(cos(a)) * r, y: cy + CGFloat(sin(a)) * r)
            }
            var path = Path()
            let order = [0, 2, 4, 1, 3, 0]
            path.move(to: pts[order[0]])
            for idx in order.dropFirst() { path.addLine(to: pts[idx]) }
            ctx.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: max(1.6, size * 0.115), lineCap: .round, lineJoin: .round))
        }
        .frame(width: size, height: size).accessibilityHidden(true)
    }
}

private struct TokensKey: EnvironmentKey { static let defaultValue = SeimeiTheme.catppuccin.dark }

extension EnvironmentValues {
    var tokens: Tokens {
        get { self[TokensKey.self] }
        set { self[TokensKey.self] = newValue }
    }
}

extension Color {
    init(hex: UInt32, alpha: Double = 1.0) {
        self.init(red: Double((hex >> 16) & 0xFF) / 255, green: Double((hex >> 8) & 0xFF) / 255, blue: Double(hex & 0xFF) / 255, opacity: alpha)
    }

    init?(hexString: String) {
        var raw = hexString.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw.hasPrefix("#") { raw.removeFirst() }
        if raw.count == 3 { raw = raw.map { "\($0)\($0)" }.joined() }
        guard raw.count == 6, let value = UInt32(raw, radix: 16) else { return nil }
        self.init(hex: value)
    }
}
