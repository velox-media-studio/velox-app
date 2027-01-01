// The small parts the panels are made of.
import SwiftUI
import VeloxPlayer

/// The title of a group, with room for something on the right.
struct PlayerHeading<Trailing: View>: View {
    let title: String
    @ViewBuilder var trailing: Trailing

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack {
                name.fixedSize()
                Spacer(minLength: 8)
                trailing
            }
            VStack(alignment: .leading, spacing: 2) {
                name
                trailing
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 6)
        .padding(.top, 8)
    }

    private var name: some View {
        Text(verbatim: title)
            .playerFont(13, weight: .semibold)
            .foregroundStyle(VeloxPalette.dark.dimText)
    }
}

extension PlayerHeading where Trailing == EmptyView {
    init(_ title: String) {
        self.init(title: title) { EmptyView() }
    }
}

/// The rounded ground of a group of rows.
struct PlayerCard<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(spacing: 0) { content }
            .background(.white.opacity(0.07))
            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }
}

/// The hairline between two rows of a card.
struct PlayerLine: View {
    var body: some View {
        Rectangle().fill(.white.opacity(0.10)).frame(height: 0.5).padding(.leading, 14)
    }
}

/// A name with its buttons, which go under it when the two do not fit side by
/// side.
struct PlayerRow<Buttons: View>: View {
    let title: String
    @ViewBuilder var buttons: Buttons

    var body: some View {
        let name = Text(verbatim: title).playerFont(14)
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                name.fixedSize()
                Spacer(minLength: 8)
                buttons
            }
            VStack(alignment: .leading, spacing: 2) {
                name.padding(.top, 8)
                FlowLayout(spacing: 6) { buttons }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, 14)
        .padding(.trailing, 8)
        .padding(.vertical, 4)
    }
}

/// A capsule button of the panel, 44 points to the touch.
struct PlayerPill: View {
    let title: String
    let lit: Bool
    let identifier: String
    var icon: String?
    /// What VoiceOver calls it, where the title alone says too little.
    var label: String?
    /// Room either side of the title.
    var inset = 12.0
    let action: () -> Void
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let icon { Image(systemName: icon).font(.system(size: 14)) }
                Text(verbatim: title)
                    .playerFont(14, weight: .medium)
                    .monospacedDigit()
                    .multilineTextAlignment(.center)
            }
            .foregroundStyle(lit ? Color(hex: 0x17181B) : VeloxPalette.dark.text)
            .padding(.horizontal, inset)
            .padding(.vertical, 6)
            .frame(minWidth: 46, minHeight: 36)
            .background(lit ? VeloxPalette.dark.text : .white.opacity(0.11), in: Capsule())
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(PlayerPressStyle())
        .opacity(isEnabled ? 1 : 0.4)
        .accessibilityLabel(Text(verbatim: label ?? title))
        .accessibilityValue(Text(verbatim: label == nil ? "" : title))
        .accessibilityAddTraits(lit ? .isSelected : [])
        .accessibilityIdentifier(identifier)
    }
}

/// A round button that steps a value; holding it keeps stepping.
struct PlayerStepper: View {
    let icon: String
    let label: String
    let identifier: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 14, weight: .semibold))
                .frame(width: 34, height: 34)
                .background(.white.opacity(0.15), in: Circle())
                .frame(width: 44, height: 44)
                .contentShape(Circle())
        }
        .buttonStyle(PlayerPressStyle())
        .buttonRepeatBehavior(.enabled)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(identifier)
    }
}

/// The design's segmented row, with the lit part sliding to the chosen one.
struct PlayerSegments: View {
    let titles: [String]
    let identifiers: [String]
    let selected: Int
    let select: (Int) -> Void

    @Namespace private var space
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(titles.enumerated()), id: \.offset) { index, title in
                Button {
                    select(index)
                } label: {
                    Text(verbatim: title)
                        .playerFont(14, weight: .medium)
                        .lineLimit(1)
                        .minimumScaleFactor(0.5)
                        // Room between the words of two segments.
                        .padding(.horizontal, 8)
                        .foregroundStyle(index == selected ? VeloxPalette.dark.text : VeloxPalette.dark.secondaryText)
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .background {
                            if index == selected {
                                let lit = RoundedRectangle(cornerRadius: 11, style: .continuous)
                                    .fill(.white.opacity(0.2))
                                if reduceMotion {
                                    lit.transition(.opacity)
                                } else {
                                    lit.matchedGeometryEffect(id: "lit", in: space)
                                }
                            }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(PlayerPressStyle())
                .accessibilityAddTraits(index == selected ? .isSelected : [])
                .accessibilityIdentifier(identifiers[index])
            }
        }
        .padding(3)
        .background(.white.opacity(0.10), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// A track or another pick of a list, with a mark on the chosen one.
struct PlayerChoice: View {
    let name: String
    let detail: String
    let chosen: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: name).playerFont(15, weight: .medium)
                    if !detail.isEmpty {
                        Text(verbatim: detail).playerFont(12).foregroundStyle(VeloxPalette.dark.dimText)
                    }
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 4)
                if chosen {
                    Image(systemName: "checkmark")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(VeloxPalette.dark.lamp)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
            .frame(minHeight: 46)
            .contentShape(Rectangle())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityAddTraits(chosen ? .isSelected : [])
    }
}

/// A delay in steps of a tenth of a second; holding a button keeps stepping.
struct PlayerDelayRow: View {
    let title: String
    let milliseconds: Int64
    let identifier: String
    let locale: Locale
    let set: (Int64) -> Void

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        HStack(spacing: 0) {
            Text(verbatim: title).playerFont(14)
            Spacer(minLength: 4)
            PlayerStepper(
                icon: "minus", label: String(format: text("delay.less"), title), identifier: identifier + "Less"
            ) { set(milliseconds - 100) }
            Text(verbatim: String(format: text("delay.value"), playerDelayText(milliseconds: milliseconds)))
                .playerFont(14, weight: .medium).monospacedDigit()
                .frame(minWidth: 62)
                .accessibilityIdentifier(identifier)
            PlayerStepper(
                icon: "plus", label: String(format: text("delay.more"), title), identifier: identifier + "More"
            ) { set(milliseconds + 100) }
        }
        .padding(.leading, 14)
        .padding(.trailing, 6)
        .padding(.vertical, 2)
    }
}

/// A name, a slider and what it stands at. A swipe up or down stays with the
/// list around it.
struct PlayerValueRow: View {
    let title: String
    let share: Double
    let value: String
    /// What one VoiceOver step moves, as a share of the length.
    let step: Double
    let identifier: String
    let change: (Double) -> Void

    @ScaledMetric private var nameWidth = 62.0
    @ScaledMetric private var valueWidth = 40.0

    var body: some View {
        HStack(spacing: 8) {
            Text(verbatim: title)
                .playerFont(14)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .frame(width: nameWidth, alignment: .leading)
                .accessibilityHidden(true)
            PlayerTrackSlider(
                value: share, label: title, valueText: value, step: step, minimumDrag: 8, change: change
            )
            .accessibilityIdentifier(identifier)
            Text(verbatim: value)
                .playerFont(13)
                .monospacedDigit()
                .lineLimit(1)
                .foregroundStyle(VeloxPalette.dark.secondaryText)
                .frame(minWidth: valueWidth, alignment: .trailing)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 46)
    }
}

/// The last row of a list of tracks, which picks a file to add to it.
struct PlayerAddRow: View {
    let title: String
    let identifier: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack {
                Text(verbatim: title).playerFont(15).foregroundStyle(VeloxPalette.dark.secondaryText)
                Spacer()
                Image(systemName: "plus").font(.system(size: 16)).foregroundStyle(VeloxPalette.dark.dimText)
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 46)
            .contentShape(Rectangle())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityIdentifier(identifier)
    }
}

/// A switch with a line under its name.
struct PlayerToggleRow: View {
    let title: String
    let note: String
    let identifier: String
    let isOn: Binding<Bool>

    var body: some View {
        Toggle(isOn: isOn) {
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: title).playerFont(15, weight: .medium)
                Text(verbatim: note)
                    .playerFont(12)
                    .foregroundStyle(VeloxPalette.dark.secondaryText)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .toggleStyle(.switch)
        .tint(VeloxPalette.dark.lamp)
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .frame(minHeight: 46)
        .accessibilityIdentifier(identifier)
    }
}

/// A name and its segments, one under the other when they do not fit.
struct PlayerChoicesRow: View {
    let title: String
    let titles: [String]
    let identifiers: [String]
    let selected: Int
    let select: (Int) -> Void

    @ScaledMetric private var segmentWidth = 64.0

    var body: some View {
        let name = Text(verbatim: title).playerFont(14)
        let segments = PlayerSegments(titles: titles, identifiers: identifiers, selected: selected, select: select)
        let width = segmentWidth * Double(titles.count) + 6
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                name.fixedSize()
                Spacer(minLength: 0)
                segments.frame(width: width)
            }
            VStack(alignment: .leading, spacing: 4) {
                name.padding(.top, 8)
                segments
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, 14)
        .padding(.trailing, 8)
        .padding(.vertical, 4)
    }
}
