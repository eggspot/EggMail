import EggMailKit
import SwiftUI

/// The look of the mail inside your app: a few colors, and the rest follows from them.
///
/// A color that would make a text hard to read is moved towards black or white. ``corrections`` names those colors.
public struct MailTheme: Sendable, Equatable {
    /// How round buttons and cards are.
    public enum Corners: String, Sendable, CaseIterable, Codable {
        case none, small, medium, large

        var radius: CGFloat {
            switch self {
            case .none: 0
            case .small: 5
            case .medium: 10
            case .large: 16
            }
        }
    }

    /// How much room a row has.
    public enum Density: String, Sendable, CaseIterable, Codable {
        case comfortable, compact
    }

    /// The name of a font your app has registered, or `nil` for the font of the system.
    public var fontName: String?
    /// How round buttons and cards are.
    public var corners: Corners
    /// How much room a row has.
    public var density: Density
    /// The colors that had to be changed to stay readable, such as `light.text`.
    public let corrections: [String]
    let light: Palette
    let dark: Palette

    /// Makes a theme of your colors. Without `dark`, the colors of `light` are used in the dark too.
    public init(
        light: ThemeColors, dark: ThemeColors? = nil, fontName: String? = nil, corners: Corners = .medium,
        density: Density = .comfortable
    ) throws {
        let (inLight, inDark) = try (paletteOf(colors: light), paletteOf(colors: dark ?? light))
        self.light = inLight.palette
        self.dark = inDark.palette
        corrections = inLight.corrected.map { "light.\($0)" } + inDark.corrected.map { "dark.\($0)" }
        self.fontName = fontName
        self.corners = corners
        self.density = density
    }

    /// The look of EggMail itself.
    public static let eggMail: MailTheme = {
        let light = ThemeColors(
            accent: "#8a5200", background: "#faf8f3", surface: "#ffffff", text: "#1f1d19", onAccent: nil,
            muted: "#5e594f", border: "#e6e0d2", danger: "#a3231a"
        )
        let dark = ThemeColors(
            accent: "#f2c94c", background: "#151410", surface: "#1e1c17", text: "#ece8dd", onAccent: nil,
            muted: "#aaa391", border: "#302c24", danger: "#ff9d94"
        )
        guard let theme = try? MailTheme(light: light, dark: dark) else { preconditionFailure("our own colors are colors") }
        return theme
    }()

    func font(_ style: Font.TextStyle, weight: Font.Weight = .regular) -> Font {
        guard let fontName else { return .system(style).weight(weight) }
        return .custom(fontName, size: Self.size(of: style), relativeTo: style).weight(weight)
    }

    private static func size(of style: Font.TextStyle) -> CGFloat {
        switch style {
        case .largeTitle: 34
        case .title: 28
        case .title2: 22
        case .title3: 20
        case .callout: 16
        case .subheadline: 15
        case .footnote: 13
        case .caption: 12
        case .caption2: 11
        default: 17
        }
    }
}

extension EnvironmentValues {
    @Entry var mailTheme: MailTheme = .eggMail
}

extension View {
    /// Gives the mail inside this view the look of your app.
    public func mailTheme(_ theme: MailTheme) -> some View {
        environment(\.mailTheme, theme)
    }
}

extension Color {
    init(hex: String) {
        let value = UInt32(hex.dropFirst(), radix: 16) ?? 0
        let part = { (shift: UInt32) in Double((value >> shift) & 0xFF) / 255 }
        self.init(.sRGB, red: part(16), green: part(8), blue: part(0))
    }
}

@propertyWrapper
struct Look: DynamicProperty {
    @Environment(\.mailTheme) private var theme
    @Environment(\.colorScheme) private var scheme

    var wrappedValue: Colors { Colors(theme: theme, palette: scheme == .dark ? theme.dark : theme.light) }

    struct Colors {
        let theme: MailTheme
        let palette: Palette

        var background: Color { Color(hex: palette.background) }
        var surface: Color { Color(hex: palette.surface) }
        var raised: Color { Color(hex: palette.surfaceRaised) }
        var border: Color { Color(hex: palette.border) }
        var text: Color { Color(hex: palette.text) }
        var muted: Color { Color(hex: palette.muted) }
        var accent: Color { Color(hex: palette.accent) }
        var onAccent: Color { Color(hex: palette.onAccent) }
        var accentSoft: Color { Color(hex: palette.accentSoft) }
        var onAccentSoft: Color { Color(hex: palette.onAccentSoft) }
        var unread: Color { Color(hex: palette.unread) }
        var flag: Color { Color(hex: palette.flag) }
        var danger: Color { Color(hex: palette.danger) }
        var dangerSoft: Color { Color(hex: palette.dangerSoft) }
        var onDangerSoft: Color { Color(hex: palette.onDangerSoft) }

        var rowPadding: CGFloat { theme.density == .compact ? 6 : 10 }

        func font(_ style: Font.TextStyle, _ weight: Font.Weight = .regular) -> Font {
            theme.font(style, weight: weight)
        }
    }
}
