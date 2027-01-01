// Pieces the add source pages share: colours, buttons, cards and the sheet's
// own dialog.
import SwiftUI

/// The palette and the measures of one page of the sheet.
struct AddSourceStyle {
    let palette: VeloxPalette
    /// A phone has rounder cards and fields than iPad and Mac.
    let compact: Bool

    var cardRadius: CGFloat { compact ? 24 : 18 }
    var fieldRadius: CGFloat { compact ? 25 : 15 }
    /// On the phone's glass a solid dark card all but disappears, so it is a
    /// light wash there.
    var cardFill: Color { compact && !palette.isLight ? palette.text.opacity(0.08) : palette.sheet2 }
    /// Small print. The wash on the phone's dark glass needs it lighter.
    var noteText: Color { compact && !palette.isLight ? palette.text.opacity(0.7) : palette.dimText }
    var danger: Color { Color(hex: palette.isLight ? 0xB3261E : 0xFF7A6B) }
    /// Cards are white on the light sheet; other fills need to show on them.
    var quietFill: Color { palette.isLight ? palette.raisedSurface : palette.hover }
}

extension EnvironmentValues {
    @Entry var addSourceStrings = SourceSetupStrings(locale: Locale(identifier: "zh-Hans"))
    @Entry var addSourceCompact = true
}

/// Reads the style and the strings from the environment.
@MainActor
@propertyWrapper
struct SheetStyle: DynamicProperty {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.addSourceCompact) private var compact

    var wrappedValue: AddSourceStyle {
        AddSourceStyle(palette: .palette(for: colorScheme), compact: compact)
    }
}

extension View {
    func addSourceCard(_ style: AddSourceStyle) -> some View {
        background(style.cardFill, in: RoundedRectangle(cornerRadius: style.cardRadius, style: .continuous))
    }

    /// The hint under a field or a list.
    func addSourceNote(_ style: AddSourceStyle, color: Color? = nil) -> some View {
        sourceFont(13, style: .footnote)
            .foregroundStyle(color ?? style.noteText)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct AddSourceSectionTitle: View {
    let text: String
    @SheetStyle private var style

    var body: some View {
        Text(verbatim: text)
            .sourceFont(17, .semibold, style: .headline)
            .foregroundStyle(style.palette.text)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, 10)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The wide button at the bottom of a page.
struct AddSourceButtonStyle: ButtonStyle {
    enum Kind { case main, quiet, plain }

    var kind: Kind = .main
    var fills = true
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @SheetStyle private var style

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .sourceFont(16, .semibold, style: .headline)
            .multilineTextAlignment(.center)
            .foregroundStyle(ink)
            .padding(.horizontal, 22)
            .padding(.vertical, 10)
            .frame(maxWidth: fills ? .infinity : nil, minHeight: kind == .plain ? 44 : 52)
            .background(fill, in: Capsule(style: .circular))
            .contentShape(Capsule(style: .circular))
            .scaleEffect(configuration.isPressed && !reduceMotion ? 0.96 : 1)
            .opacity(configuration.isPressed ? 0.7 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }

    private var ink: Color {
        switch kind {
        case .main: isEnabled ? VeloxPalette.lampInk : style.palette.dimText
        case .quiet: style.palette.text
        case .plain: style.palette.lampText
        }
    }

    private var fill: Color {
        switch kind {
        case .main: isEnabled ? style.palette.lamp : style.palette.raisedSurface
        case .quiet: style.palette.text.opacity(0.1)
        case .plain: .clear
        }
    }
}

/// A row of a list. Unlike the plain style it does not fade a disabled row,
/// whose small print has to stay readable.
struct AddSourceRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? 0.6 : 1)
    }
}

/// The design's switch in its own card: a dark knob on the lamp colour. The
/// whole row turns it.
struct AddSourceSwitchStyle: ToggleStyle {
    @SheetStyle private var style

    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(spacing: 12) {
                configuration.label
                Capsule(style: .circular)
                    .fill(configuration.isOn ? style.palette.lampFill : style.palette.faintText)
                    .frame(width: 50, height: 30)
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        Circle()
                            .fill(configuration.isOn ? style.palette.knob : .white)
                            .frame(width: 24, height: 24)
                            .padding(3)
                    }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .frame(minHeight: 52)
            .addSourceCard(style)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
        }
    }
}

/// A dialog inside the sheet, for content a system alert cannot show.
struct AddSourceDialog<Content: View>: View {
    @ViewBuilder var content: Content
    @SheetStyle private var style

    var body: some View {
        ZStack {
            Color.black.opacity(0.42).ignoresSafeArea()
            ViewThatFits(in: .vertical) {
                card
                ScrollView { card }
            }
            .padding(20)
        }
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isModal)
    }

    private var card: some View {
        content
            .padding(22)
            .frame(maxWidth: 360)
            .background(style.palette.sheet, in: RoundedRectangle(cornerRadius: 28, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 28, style: .continuous)
                    .strokeBorder(style.palette.hairline, lineWidth: 0.5)
            }
    }
}

#if os(iOS)
/// How the sheet sits on screen. On a phone it is as tall as its content and
/// floats on the system's glass. On iPad it stays a centred panel.
struct AddSourceSurface: ViewModifier {
    let floats: Bool
    /// What the header and the page need. Taller than the screen is fine:
    /// the system stops at the top and the page scrolls.
    let height: CGFloat
    let color: Color

    /// The height on screen, on its way to `height`.
    @State private var shown: CGFloat = 480
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        if !floats {
            content
                .presentationDetents([.large])
                .presentationSizing(.fitted)
                .presentationCornerRadius(30)
                .presentationBackground(color)
        } else if #available(iOS 26.0, *) {
            sized(content)
        } else {
            sized(content)
                .presentationCornerRadius(32)
                .presentationBackground(.regularMaterial)
        }
    }

    private func sized(_ content: Content) -> some View {
        content
            .modifier(AddSourceDetent(height: shown))
            .onChange(of: height, initial: true) {
                withAnimation(reduceMotion ? nil : .smooth(duration: 0.3)) { shown = height }
            }
    }
}

/// A new detent on its own makes the sheet jump, so SwiftUI steps the height
/// and the sheet gets every value on the way.
private struct AddSourceDetent: ViewModifier, Animatable {
    var height: CGFloat

    nonisolated var animatableData: CGFloat {
        get { height }
        set { height = newValue }
    }

    func body(content: Content) -> some View {
        content.presentationDetents([.height(height)])
    }
}
#endif
