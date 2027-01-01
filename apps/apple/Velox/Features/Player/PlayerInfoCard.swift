import SwiftUI
@preconcurrency import VeloxCoreBindings
import VeloxPlayer

/// Puts the file information card under the title, when it is open and nothing
/// stands in its way.
struct PlayerInfoLayer: View {
    let model: PlayerModel
    let page: PlayerPageState
    let store: PlayerDetailsStore
    let layout: PlayerInfoPlace.Layout
    let size: CGSize
    let safe: EdgeInsets
    let headerTop: Double
    /// An error page or a lost source has the screen.
    let covered: Bool
    let locale: Locale

    var body: some View {
        if page.infoOpen, !page.locked, !covered, !model.position.isScrubbing {
            let place = PlayerInfoPlace.of(
                layout, width: size.width, height: size.height, safeLeading: safe.leading, headerTop: headerTop)
            PlayerInfoCard(model: model, page: page, store: store, place: place, locale: locale)
                // A pinch on the card does nothing.
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { page.infoFrame = $0 }
                .padding(.leading, place.x)
                .padding(.top, place.y)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .transition(.opacity)
        }
    }
}

/// The glass card with what is known about the file.
struct PlayerInfoCard: View {
    let model: PlayerModel
    let page: PlayerPageState
    let store: PlayerDetailsStore
    let place: PlayerInfoPlace
    let locale: Locale
    @ScaledMetric(relativeTo: .footnote) private var labelWidth: CGFloat = 62

    private struct Row: Identifiable {
        var id: String
        var title: String
        var value: String
        /// Takes a whole line also in two columns.
        var wide = false
    }

    var body: some View {
        let _ = PlayerDrawCount.note("info")
        let rows = rows
        ViewThatFits(in: .vertical) {
            card(content(rows))
            card(ScrollView { content(rows) }.scrollIndicators(.hidden))
        }
        .frame(width: place.width)
        .frame(maxHeight: place.maxHeight, alignment: .top)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
    }

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }
    private func format(_ key: String, _ value: String) -> String { String(format: text(key), value) }
    private func joined(_ parts: [String]) -> String { parts.joined(separator: text("comma")) }

    private func card(_ content: some View) -> some View {
        content
            .veloxGlass(cornerRadius: 26, level: .panel)
            // A touch on the card is not one on the picture.
            .contentShape(RoundedRectangle(cornerRadius: 26))
            .onTapGesture {}
            .overlay(alignment: .topTrailing) {
                PlayerIconButton(
                    icon: "xmark", label: text("tag.close"), identifier: "playerInfoClose", size: 14
                ) { page.infoOpen = false }
                .padding(.top, 6)
                .padding(.trailing, 6)
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("playerInfo")
    }

    /// Rows in pairs for two columns; a wide row is on its own.
    private func lines(_ rows: [Row]) -> [[Row]] {
        var lines: [[Row]] = []
        for row in rows {
            if place.twoColumns, !row.wide, let last = lines.last, last.count == 1, !last[0].wide {
                lines[lines.count - 1].append(row)
            } else {
                lines.append([row])
            }
        }
        return lines
    }

    private func content(_ rows: [Row]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: text("info.title"))
                .playerFont(15, weight: .bold)
                .padding(.trailing, 44)
                .accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 5) {
                ForEach(lines(rows), id: \.first?.id) { line in
                    HStack(alignment: .top, spacing: 12) {
                        ForEach(line) { cell($0) }
                        // Half a line stays half.
                        if place.twoColumns, line.count == 1, !line[0].wide {
                            Color.clear.frame(maxWidth: .infinity, maxHeight: 1)
                        }
                    }
                }
            }
            .playerFont(13)
            .monospacedDigit()
            curve
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 18)
        .padding(.top, 14)
        .padding(.bottom, place.twoColumns ? 10 : 12)
    }

    private func cell(_ row: Row) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Text(verbatim: row.title)
                .foregroundStyle(.white.opacity(0.6))
                .frame(width: labelWidth, alignment: .leading)
            Text(verbatim: row.value)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: joined([row.title, row.value])))
        .accessibilityIdentifier("playerInfo.\(row.id)")
    }

    @ViewBuilder private var curve: some View {
        let points = store.bitrates.points
        if !points.isEmpty {
            GeometryReader { geometry in
                Path { path in
                    path.addLines(points.map {
                        CGPoint(x: $0.x * geometry.size.width, y: $0.y * geometry.size.height)
                    })
                }
                .stroke(VeloxPalette.dark.lamp, style: StrokeStyle(lineWidth: 1.5, lineJoin: .round))
            }
            .frame(height: place.twoColumns ? 22 : 30)
            .accessibilityHidden(true)
        }
    }

    /// What is not known has no row.
    private var rows: [Row] {
        var rows: [Row] = []
        func add(_ id: String, _ value: String?, title: String? = nil, wide: Bool = false) {
            guard let value, !value.isEmpty else { return }
            rows.append(Row(id: id, title: text("info.\(title ?? id)"), value: value, wide: wide))
        }
        let details = store.details
        if model.hasMovingPicture, let video = details?.video {
            var codec: [String] = []
            if let name = video.codec {
                codec.append([PlayerInfoText.codec(name), video.profile].compactMap { $0 }.joined(separator: " "))
            }
            if let depth = video.bitDepth {
                codec.append(String(format: text("info.bitDepth"), Int64(depth)))
            }
            add("video", joined(codec))
            if let width = video.width, let height = video.height, width > 0, height > 0 {
                add("resolution", "\(width) × \(height)")
            }
            add("fps", video.fps.map { format("info.fpsValue", PlayerInfoText.frameRate($0)) })
            add("bitrate", video.bitrate.map(PlayerInfoText.bitrate))
            if let hdr = hdrName(profile: video.dolbyVisionProfile) {
                add("hdr", hdrRow(hdr), wide: true)
            } else {
                add("hdr", "SDR", title: "range", wide: true)
            }
        }
        add("audio", audioRow, wide: true)
        if model.hasMovingPicture, let video = details?.video {
            add("decoder", video.hardware.map { hardware in
                guard hardware else { return text("info.software") }
                return joined(
                    [text("info.hardware"), video.hardwareDecoder.map(PlayerInfoText.decoder)].compactMap { $0 })
            })
            add("renderer", model.gpuContext.map(PlayerInfoText.graphics))
            add("dropped", video.droppedFrames.map { String($0) })
        }
        let path = model.sourceFile?.path ?? model.currentURL?.path ?? ""
        add("file", joined(
            [
                PlayerInfoText.container(extension: (path as NSString).pathExtension, format: details?.container),
                details?.fileSize.map { VeloxFormat.fileSize(bytes: $0, locale: locale) },
            ].compactMap { $0 }))
        return rows
    }

    private var audioRow: String? {
        guard let track = model.tracks.first(where: { $0.id == model.activeAudioTrackId && $0.type == .audio })
        else { return nil }
        let media = PlayerTrackNames.Track(track).media
        let words = [
            PlayerTrackNames.codecName(media),
            PlayerTrackNames.saysAtmos(media) ? L10n.string("spec.atmos", locale: locale) : nil,
            VeloxSpec.channelLabel(media.channels, locale: locale),
        ].compactMap { $0 }.joined(separator: " ")
        let stereo = PlayerInfoText.playsAsStereo(
            file: store.details?.audio?.channels, output: store.outputChannels)
        return stereo ? joined([words, text("info.stereo")]) : words
    }

    private func hdrName(profile: UInt32?) -> String? {
        let format: HdrFormat? = switch model.video.hdr {
        case .hdr10: .hdr10
        case .hdr10Plus: .hdr10Plus
        case .hlg: .hlg
        case .dolbyVision: .dolbyVision
        case .sdr: nil
        }
        guard var name = VeloxSpec.hdrLabel(format, locale: locale) else { return nil }
        if format == .dolbyVision, let profile { name += " \(profile)" }
        return name
    }

    private func hdrRow(_ name: String) -> String {
        let note = PlayerHdrNote.of(
            outputIsHdr: store.outputIsHdr, screenShowsHdr: store.screenShowsHdr, passthrough: store.passthrough)
        let toSdr = text("info.toSdr")
        func why(_ key: String) -> String { joined([name, String(format: text("info.why"), toSdr, text(key))]) }
        return switch note {
        case nil: name
        case .direct: joined([name, text("info.direct")])
        case .converted: joined([name, toSdr])
        case .noScreen: why("info.noScreen")
        case .turnedOff: why("info.turnedOff")
        }
    }
}
