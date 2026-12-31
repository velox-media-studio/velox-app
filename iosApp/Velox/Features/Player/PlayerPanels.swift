import SwiftUI
import VeloxPlayer

extension PlayerTrackNames.Track {
    init(_ track: PlayerTrackInfo) {
        self.init(
            media: MediaTrack(
                kind: track.type == .audio ? .audio : track.type == .subtitle ? .subtitle : .video,
                language: track.lang, title: track.title, codec: track.codec, profile: track.codecProfile,
                channels: track.channels, isDefault: track.isDefault, isForced: track.isForced,
                isExternal: track.isExternal),
            fileName: track.externalFilename, hearingImpaired: track.hearingImpaired)
    }
}

/// The glass panel: tracks and chapters, or the speed.
struct PlayerPanel: View {
    let model: PlayerModel
    let page: PlayerPageState
    let kind: PlayerPanelKind
    /// Zero makes it a column of the window rather than a sheet of glass.
    let radius: Double
    /// Room above the title, under the window's buttons on the Mac.
    let headerTop: Double
    let locale: Locale

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var secondSubtitle = false
    @State private var direction = 0.0
    /// The rate the slider asked for and the player has not reported yet.
    @State private var sentRate: Double?
    /// Wide enough for "1.25×" at any text size.
    @ScaledMetric private var presetWidth = 46.0

    private var tabs: [PlayerPanelTab] {
        model.listSections.isEmpty ? [.audio, .subtitles] : PlayerPanelTab.allCases
    }

    /// The next item may have nothing to list while that tab is open.
    private var shownKind: PlayerPanelKind {
        kind == .tabs(.list) && model.listSections.isEmpty ? .tabs(.subtitles) : kind
    }

    /// The half the list tab shows: the one asked for, or the only one there is.
    private var section: PlaylistSection {
        let sections = model.listSections
        return sections.contains(page.listSection) ? page.listSection : sections.first ?? .chapters
    }

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        let _ = PlayerDrawCount.note("panel")
        VStack(spacing: 0) {
            header
            if shownKind == .tabs(.list), section == .playlist {
                PlayerPlaylist(model: model, locale: locale) { sectionPicker }
                    .id(kind)
                    .transition(entrance)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        switch shownKind {
                        case .speed: speed
                        case .tabs(.audio): audio
                        case .tabs(.subtitles): subtitles
                        case .tabs(.list):
                            sectionPicker
                            chapters
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.top, 4)
                    .padding(.bottom, 18)
                    .id(kind)
                    .transition(entrance)
                }
                .scrollIndicators(.hidden)
            }
        }
        .foregroundStyle(VeloxPalette.dark.text)
        .background { backdrop }
        .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerPanel")
    }

    private var entrance: AnyTransition {
        reduceMotion ? .opacity : .asymmetric(
            insertion: .offset(x: 34 * direction, y: direction == 0 ? 16 : 0).combined(with: .opacity),
            removal: .identity)
    }

    /// Only with both a playlist and chapters is there anything to pick.
    @ViewBuilder private var sectionPicker: some View {
        let sections = model.listSections
        if sections.count > 1 {
            PlayerSegments(
                titles: sections.map { text(PlaylistRules.sectionKey($0)) },
                identifiers: sections.map { "playerSection-\($0)" },
                selected: sections.firstIndex(of: section) ?? 0
            ) { index in
                page.listSection = sections[index]
            }
        }
    }

    @ViewBuilder private var backdrop: some View {
        if radius == 0 {
            Color(hex: 0x18181B)
                .overlay(alignment: .leading) { Color.white.opacity(0.14).frame(width: 1) }
        } else {
            let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
            shape.fill(.ultraThinMaterial)
                .overlay(shape.fill(Color(hex: 0x141418).opacity(0.72)))
                .overlay(shape.strokeBorder(.white.opacity(0.17), lineWidth: 0.5))
                .shadow(color: .black.opacity(0.24), radius: 20, y: 12)
        }
    }

    private var header: some View {
        HStack(spacing: 6) {
            if case .tabs(let selected) = shownKind {
                PlayerSegments(
                    titles: tabs.map { text($0 == .list ? PlaylistRules.tabKey(model.listSections) : $0.titleKey) },
                    identifiers: tabs.map { "playerTab-\($0)" },
                    selected: tabs.firstIndex(of: selected) ?? 0
                ) { index in
                    direction = Double((index - (tabs.firstIndex(of: selected) ?? 0)).signum())
                    withAnimation(reduceMotion ? .easeOut(duration: 0.2) : .spring(response: 0.4, dampingFraction: 0.75)) {
                        page.panel = .tabs(tabs[index])
                    }
                }
            } else {
                Text(verbatim: text("speed.title"))
                    .playerFont(17, weight: .semibold)
                    .padding(.leading, 6)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            PlayerIconButton(icon: "xmark", label: text("panel.close"), identifier: "playerPanelClose", size: 15) {
                page.closePanel()
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, 10)
        .padding(.top, headerTop)
        .padding(.bottom, 6)
    }

    // MARK: - Audio

    @ViewBuilder private var audio: some View {
        let tracks = model.tracks.filter { $0.type == .audio }
        heading(text("audio.tracks"))
        card {
            ForEach(Array(tracks.enumerated()), id: \.element.id) { index, track in
                if index > 0 { line }
                let row = PlayerTrackNames.audio(.init(track), locale: locale)
                choice(row.name, row.detail, chosen: model.activeAudioTrackId == track.id) {
                    model.selectAudioTrack(track.id)
                }
                .accessibilityIdentifier("playerAudioTrack")
            }
        }
        card {
            delay(text("delay.audio"), milliseconds: model.audioDelayMs, identifier: "playerAudioDelay") {
                model.setAudioDelay($0)
            }
        }
    }

    // MARK: - Subtitles

    @ViewBuilder private var subtitles: some View {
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
        card {
            ForEach(offered) { track in
                let row = PlayerTrackNames.subtitle(.init(track), locale: locale)
                choice(row.name, row.detail, chosen: chosen == track.id) { select(track.id) }
                    .accessibilityIdentifier("playerSubtitleTrack")
                line
            }
            choice(text("sub.off"), "", chosen: chosen == nil) { select(nil) }
                .accessibilityIdentifier("playerSubtitleOff")
            line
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
        if !secondSubtitle {
            card {
                delay(text("delay.subtitle"), milliseconds: model.subtitleDelayMs, identifier: "playerSubtitleDelay") {
                    model.setSubtitleDelay($0)
                }
            }
        }
    }

    private func select(_ id: Int64?) {
        if secondSubtitle {
            model.selectSecondarySubtitle(id)
        } else {
            model.selectSubtitleTrack(id)
        }
    }

    // MARK: - Chapters

    private var chapters: some View {
        card {
            ForEach(Array(model.chapters.enumerated()), id: \.offset) { index, chapter in
                if index > 0 { line }
                let current = model.currentChapter.map(Int.init) == index
                Button {
                    model.seekToChapter(UInt32(index))
                } label: {
                    HStack(spacing: 10) {
                        Text(verbatim: "\(index + 1)")
                            .playerFont(13).monospacedDigit()
                            .foregroundStyle(VeloxPalette.dark.dimText)
                            .frame(minWidth: 22, alignment: .trailing)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(verbatim: ChapterMarks.name(
                                number: index + 1, name: chapter.title, template: text("chapter")))
                                .playerFont(15, weight: .medium)
                                .foregroundStyle(current ? VeloxPalette.dark.lampText : VeloxPalette.dark.text)
                            Text(verbatim: VeloxFormat.clock(milliseconds: chapter.startMs))
                                .playerFont(12).monospacedDigit()
                                .foregroundStyle(VeloxPalette.dark.dimText)
                        }
                        Spacer()
                        if current {
                            Image(systemName: "waveform").foregroundStyle(VeloxPalette.dark.lamp)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 6)
                    .frame(minHeight: 46)
                    .contentShape(Rectangle())
                }
                .buttonStyle(PlayerPressStyle())
                .accessibilityAddTraits(current ? .isSelected : [])
                .accessibilityIdentifier("playerChapter")
            }
        }
    }

    // MARK: - Speed

    @ViewBuilder private var speed: some View {
        let rate = model.speed
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Text(verbatim: String(format: "%.2f", rate))
                .playerFont(46, weight: .light).monospacedDigit()
                .accessibilityIdentifier("playerSpeedValue")
            Text(verbatim: text("speed.times")).playerFont(15).foregroundStyle(VeloxPalette.dark.dimText)
        }
        .frame(maxWidth: .infinity)
        PlayerTrackSlider(
            value: (SpeedScale.position(of: rate) + 2) / 4, label: text("speed.slider"),
            valueText: SpeedScale.label(rate), step: 0.05, origin: 0.5
        ) { share in
            guard let wanted = SpeedScale.change(toShare: share, from: model.speed, sent: sentRate) else { return }
            sentRate = wanted
            model.setSpeed(wanted)
        }
        .onChange(of: model.speed) { _, _ in sentRate = nil }
        .accessibilityIdentifier("playerSpeedSlider")
        // Each doubling is as wide as the next.
        GeometryReader { geometry in
            let length = geometry.size.width - 16
            ForEach(Array([0.25, 0.5, 1, 2, 4].enumerated()), id: \.offset) { index, mark in
                Text(verbatim: SpeedScale.label(mark))
                    .font(.system(size: 12))
                    .foregroundStyle(VeloxPalette.dark.dimText)
                    .position(x: 8 + length * Double(index) / 4, y: 8)
            }
        }
        .frame(height: 16)
        .padding(.top, -14)
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityHidden(true)
        LazyVGrid(columns: [GridItem(.adaptive(minimum: presetWidth), spacing: 6)], spacing: 6) {
            ForEach(SpeedScale.presets, id: \.self) { preset in
                let chosen = abs(rate - preset) < 0.001
                Button {
                    model.setSpeed(preset)
                } label: {
                    Text(verbatim: SpeedScale.label(preset) + "×")
                        .playerFont(14, weight: .medium).monospacedDigit().lineLimit(1)
                        .foregroundStyle(chosen ? Color(hex: 0x17181B) : VeloxPalette.dark.text)
                        .frame(maxWidth: .infinity, minHeight: 36)
                        .background(chosen ? VeloxPalette.dark.text : .white.opacity(0.11), in: Capsule())
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(PlayerPressStyle())
                .accessibilityAddTraits(chosen ? .isSelected : [])
                .accessibilityIdentifier("playerSpeed-\(SpeedScale.label(preset))")
            }
        }
        PlayerAdjustSections(model: model, page: page, locale: locale)
    }

    // MARK: - Parts

    private func heading(_ title: String) -> some View {
        Text(verbatim: title)
            .playerFont(13, weight: .semibold)
            .foregroundStyle(VeloxPalette.dark.dimText)
            .padding(.horizontal, 6)
            .padding(.top, 8)
    }

    private func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(spacing: 0, content: content)
            .background(.white.opacity(0.07))
            .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private var line: some View {
        Rectangle().fill(.white.opacity(0.10)).frame(height: 0.5).padding(.leading, 14)
    }

    private func choice(_ name: String, _ detail: String, chosen: Bool, action: @escaping () -> Void) -> some View {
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

    /// Steps of a tenth of a second; holding a button keeps stepping.
    private func delay(
        _ title: String, milliseconds: Int64, identifier: String, set: @escaping (Int64) -> Void
    ) -> some View {
        HStack(spacing: 0) {
            Text(verbatim: title).playerFont(14)
            Spacer(minLength: 4)
            stepper("minus", String(format: text("delay.less"), title), identifier + "Less") { set(milliseconds - 100) }
            Text(verbatim: String(format: text("delay.value"), playerDelayText(milliseconds: milliseconds)))
                .playerFont(14, weight: .medium).monospacedDigit()
                .frame(minWidth: 62)
                .accessibilityIdentifier(identifier)
            stepper("plus", String(format: text("delay.more"), title), identifier + "More") { set(milliseconds + 100) }
        }
        .padding(.leading, 14)
        .padding(.trailing, 6)
        .padding(.vertical, 2)
    }

    private func stepper(_ icon: String, _ label: String, _ identifier: String, action: @escaping () -> Void) -> some View {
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
                        .minimumScaleFactor(0.7)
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
