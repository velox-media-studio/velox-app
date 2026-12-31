import SwiftUI
import VeloxPlayer
#if os(macOS)
import AppKit
#endif

/// Subtitle tracks, then for the first one the line jumps, delay, place, size
/// and look.
struct PlayerSubtitlePanel: View {
    let model: PlayerModel
    let page: PlayerPageState
    let locale: Locale
    @Binding var secondSubtitle: Bool
    /// The settings beside the list, on an iPad held upright.
    var columns = false

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        if columns {
            PlayerColumns { tracks } second: { settings }
        } else {
            tracks
            settings
        }
    }

    @ViewBuilder private var tracks: some View {
        let tracks = model.tracks.filter { $0.type == .subtitle }
        PlayerSegments(
            titles: [text("sub.primary"), text("sub.secondary")],
            identifiers: ["playerPrimarySubtitle", "playerSecondSubtitle"], selected: secondSubtitle ? 1 : 0
        ) { index in
            withAnimation(reduceMotion ? nil : .spring(response: 0.4, dampingFraction: 0.75)) {
                secondSubtitle = index == 1
            }
        }
        let chosen = secondSubtitle ? model.secondarySubtitleTrackId : model.activeSubtitleTrackId
        // The same track cannot show twice.
        let offered = secondSubtitle ? tracks.filter { $0.id != model.activeSubtitleTrackId } : tracks
        PlayerCard {
            ForEach(offered) { track in
                let row = PlayerTrackNames.subtitle(.init(track), locale: locale)
                PlayerChoice(name: row.name, detail: row.detail, chosen: chosen == track.id) { select(track.id) }
                    .accessibilityIdentifier("playerSubtitleTrack")
                PlayerLine()
            }
            PlayerChoice(name: text("sub.off"), detail: "", chosen: chosen == nil) { select(nil) }
                .accessibilityIdentifier("playerSubtitleOff")
            PlayerLine()
            Button {
                page.pickingSubtitle = true
            } label: {
                HStack {
                    Text(verbatim: text("sub.add")).playerFont(15).foregroundStyle(VeloxPalette.dark.secondaryText)
                    Spacer()
                    Image(systemName: "plus").font(.system(size: 16)).foregroundStyle(VeloxPalette.dark.dimText)
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 46)
                .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle())
            .accessibilityIdentifier("playerAddSubtitle")
        }
    }

    private func select(_ id: Int64?) {
        if secondSubtitle {
            model.selectSecondarySubtitle(id)
        } else {
            model.selectSubtitleTrack(id)
        }
    }

    /// The place, size and delay are only the first subtitle's.
    @ViewBuilder private var settings: some View {
        if !secondSubtitle {
            let shown = model.tracks.first { $0.type == .subtitle && $0.id == model.activeSubtitleTrackId }
            let fixed = SubtitleRules.keepsOwnStyle(codec: shown?.codec)
            timing(shown: model.activeSubtitleTrackId != nil)
            PlayerHeading(text("sub.style"))
            look(fixed: fixed)
            Text(verbatim: text(fixed ? "sub.style.fixed" : "sub.style.remembered"))
                .playerFont(13)
                .foregroundStyle(VeloxPalette.dark.dimText)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 4)
                .accessibilityIdentifier("playerSubtitleNote")
        }
    }

    private func timing(shown: Bool) -> some View {
        let style = model.subtitleStyle
        return PlayerCard {
            PlayerRow(title: text("sub.jump")) {
                HStack(spacing: 7) {
                    PlayerPill(title: text("sub.line.previous"), lit: false, identifier: "playerLinePrevious") {
                        model.jumpToSubtitleLine(back: true)
                    }
                    PlayerPill(title: text("sub.line.next"), lit: false, identifier: "playerLineNext") {
                        model.jumpToSubtitleLine(back: false)
                    }
                }
                .disabled(!shown)
            }
            PlayerLine()
            PlayerDelayRow(
                title: text("delay.subtitle"), milliseconds: model.subtitleDelayMs, identifier: "playerSubtitleDelay",
                locale: locale
            ) { model.setSubtitleDelay($0) }
            PlayerLine()
            PlayerValueRow(
                title: text("sub.position"), share: Double(style.position) / 100, value: "\(style.position)",
                step: 0.01, identifier: "playerSubtitlePosition"
            ) { share in
                model.setSubtitleStyle { $0.position = Int((share * 100).rounded()) }
            }
            PlayerValueRow(
                title: text("sub.size"), share: SubtitleRules.share(ofSize: style.size),
                value: (Double(style.size) / 100).formatted(.percent.locale(locale)),
                step: Double(SubtitleRules.sizeStep) / Double(SubtitleRules.size.count - 1),
                identifier: "playerSubtitleSize"
            ) { share in
                model.setSubtitleStyle { $0.size = SubtitleRules.size(atShare: share) }
            }
        }
    }

    private func look(fixed: Bool) -> some View {
        let style = model.subtitleStyle
        return PlayerCard {
            if Self.faces.count > 1 {
                PlayerChoicesRow(
                    title: text("sub.font"), titles: Self.faces.map { text("sub.font.\($0.rawValue)") },
                    identifiers: Self.faces.map { "playerSubtitleFont-\($0.rawValue)" },
                    selected: Self.faces.firstIndex(of: style.face) ?? 0
                ) { index in
                    model.setSubtitleStyle { $0.face = Self.faces[index] }
                }
                PlayerLine()
            }
            PlayerRow(title: text("sub.color")) {
                HStack(spacing: 0) {
                    ForEach(SubtitleRules.colors, id: \.self) { swatch($0, chosen: style.color == $0) }
                }
            }
            PlayerLine()
            PlayerValueRow(
                title: text("sub.outline"), share: Double(style.outline) / Double(SubtitleRules.outline.upperBound),
                value: "\(style.outline)", step: 1 / Double(SubtitleRules.outline.upperBound),
                identifier: "playerSubtitleOutline"
            ) { share in
                model.setSubtitleStyle {
                    $0.outline = Int((share * Double(SubtitleRules.outline.upperBound)).rounded())
                }
            }
            PlayerLine()
            PlayerChoicesRow(
                title: text("sub.backing"),
                titles: SubtitleBacking.allCases.map { text("sub.backing.\($0.rawValue)") },
                identifiers: SubtitleBacking.allCases.map { "playerSubtitleBacking-\($0.rawValue)" },
                selected: SubtitleBacking.allCases.firstIndex(of: style.backing) ?? 0
            ) { index in
                model.setSubtitleStyle { $0.backing = SubtitleBacking.allCases[index] }
            }
        }
        .disabled(fixed)
        .opacity(fixed ? 0.4 : 1)
    }

    private func swatch(_ color: UInt32, chosen: Bool) -> some View {
        #if os(macOS)
        let (button, dot) = (34.0, 20.0)
        #else
        let (button, dot) = (44.0, 24.0)
        #endif
        let name = String(format: "%06X", color)
        return Button {
            model.setSubtitleStyle { $0.color = color }
        } label: {
            Circle()
                .fill(Color(hex: color))
                .frame(width: dot, height: dot)
                .overlay(Circle().stroke(.white.opacity(0.25), lineWidth: 1))
                .overlay {
                    if chosen {
                        Circle().stroke(VeloxPalette.dark.lamp, lineWidth: 2.5).frame(width: dot + 7.5, height: dot + 7.5)
                    }
                }
                .frame(width: button, height: button)
                .contentShape(Rectangle())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityLabel(Text(verbatim: text("sub.color.\(name)")))
        .accessibilityAddTraits(chosen ? .isSelected : [])
        .accessibilityIdentifier("playerSubtitleColor-\(name)")
    }

    /// iPhone and iPad bring only the sans family. A Mac offers the others it
    /// has installed.
    private static let faces: [SubtitleFace] = {
        #if os(macOS)
        let installed = Set(NSFontManager.shared.availableFontFamilies)
        return SubtitleFace.allCases.filter { face in face.family.map(installed.contains) ?? true }
        #else
        return [.sans]
        #endif
    }()
}
