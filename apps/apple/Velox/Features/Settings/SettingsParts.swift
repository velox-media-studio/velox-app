// The rows, groups and headers the settings pages are made of.
import SwiftUI

/// The least height of a row; a pointer needs less than a finger.
#if os(macOS)
nonisolated let settingsTwoLineRowHeight: CGFloat = 59
nonisolated let settingsRowHeight: CGFloat = 44
#else
nonisolated let settingsTwoLineRowHeight: CGFloat = 66
nonisolated let settingsRowHeight: CGFloat = 52
#endif

/// A card of rows with hairlines between them.
struct SettingsGroup<Content: View>: View {
    var title: String? = nil
    var top: CGFloat = 26
    @ViewBuilder var content: Content
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        VStack(alignment: .leading, spacing: 0) {
            if let title {
                Text(verbatim: title)
                    .sourceFont(17, .semibold, style: .headline)
                    .foregroundStyle(palette.text)
                    .frame(minHeight: 25)
                    .padding(.bottom, 10)
                    .accessibilityAddTraits(.isHeader)
            }
            VStack(spacing: 0) {
                Group(subviews: content) { rows in
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                        row.overlay(alignment: .top) {
                            if index > 0 {
                                Rectangle().fill(palette.hairline).frame(height: 0.5).padding(.leading, 16)
                            }
                        }
                    }
                }
            }
            .background(palette.surface)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .padding(.top, top)
    }
}

/// Icon, title, small print, and something at the end.
struct SettingsRow<Trailing: View>: View {
    var icon: String? = nil
    let title: String
    var detail: String? = nil
    var tint: Color? = nil
    /// The value takes the width it needs before the title does.
    var valueFirst = false
    /// The title takes only its own width and the value all the rest.
    var shortTitle = false
    @ViewBuilder var trailing: Trailing
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        // With large text the value goes under the title.
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4)) : AnyLayout(HStackLayout(spacing: 13))
        let fitsTitle = shortTitle && !typeSize.isAccessibilitySize
        HStack(spacing: 13) {
            if let icon {
                Image(systemName: icon)
                    .font(.system(size: 18))
                    .foregroundStyle(palette.dimText)
                    .frame(width: 22)
                    .accessibilityHidden(true)
            }
            layout {
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: title)
                        .sourceFont(15, .medium)
                        .foregroundStyle(tint ?? palette.text)
                    if let detail {
                        Text(verbatim: detail)
                            .sourceFont(13, style: .footnote)
                            .foregroundStyle(palette.dimText)
                    }
                }
                .fixedSize(horizontal: fitsTitle, vertical: true)
                .frame(maxWidth: fitsTitle ? nil : .infinity, alignment: .leading)
                trailing
                    .frame(maxWidth: fitsTitle ? .infinity : nil, alignment: .trailing)
                    .layoutPriority(valueFirst ? 1 : 0)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .frame(minHeight: detail == nil ? settingsRowHeight : settingsTwoLineRowHeight)
        .contentShape(Rectangle())
    }
}

extension SettingsRow where Trailing == EmptyView {
    init(icon: String? = nil, title: String, detail: String? = nil, tint: Color? = nil) {
        self.init(icon: icon, title: title, detail: detail, tint: tint) {}
    }
}

/// The value at the end of a row, with the arrow when the row opens something.
struct SettingsValue: View {
    let text: String
    var arrow = true
    /// Kept on one line, cut in the middle; large text may still wrap.
    var singleLine = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        HStack(spacing: 13) {
            if !text.isEmpty {
                Text(verbatim: text)
                    .sourceFont(14)
                    .foregroundStyle(palette.dimText)
                    .multilineTextAlignment(.trailing)
                    .lineLimit(singleLine && !typeSize.isAccessibilitySize ? 1 : nil)
                    .truncationMode(.middle)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if arrow { SettingsArrow() }
        }
    }
}

struct SettingsArrow: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Image(systemName: "chevron.right")
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(VeloxPalette.palette(for: colorScheme).dimText)
            .frame(width: 17)
            .accessibilityHidden(true)
    }
}

/// Back button and title of a settings page.
struct SettingsHeader: View {
    let title: String
    var size: CGFloat = 26
    /// The round glass button of a first page, or a bare arrow.
    var glass = true
    let backLabel: String
    var back: (() -> Void)?
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        HStack(spacing: glass ? 14 : 4) {
            if let back {
                Button(action: back) {
                    let arrow = Image(systemName: "chevron.left")
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(palette.text)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                    if glass { arrow.veloxGlass(cornerRadius: 22) } else { arrow }
                }
                .buttonStyle(.plain)
                .padding(.leading, glass ? 0 : -12)
                .accessibilityLabel(Text(verbatim: backLabel))
                .accessibilityIdentifier("settingsBack")
            }
            Text(verbatim: title)
                .sourceFont(size, .bold, style: .title2)
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .foregroundStyle(palette.text)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("settingsTitle")
            Spacer(minLength: 0)
        }
        .frame(minHeight: 44)
    }
}

/// The round gear button of the phone pages.
struct SettingsGearButton: View {
    let label: String
    let action: () -> Void
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Button(action: action) {
            Image(systemName: "gearshape")
                .font(.system(size: 20, weight: .medium))
                .foregroundStyle(VeloxPalette.palette(for: colorScheme).text)
                .frame(width: 44, height: 44)
                .contentShape(Circle())
                .veloxGlass(cornerRadius: 22)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier("settingsGear")
    }
}
