import SwiftUI
@preconcurrency import VeloxCoreBindings
import VeloxPlayer

/// What the player says about the file and the screen. Read once a second while
/// the controls or the card show; only the views reading a value redraw with it.
@MainActor
@Observable
final class PlayerInfoStore {
    struct File: Equatable {
        var item: String?
        var loading: Bool
    }

    private(set) var details: FfiPlaybackDetails?
    private(set) var bitrates = PlayerBitrateHistory()
    private(set) var outputIsHdr: Bool?
    private(set) var passthrough = true
    private(set) var screenShowsHdr = false
    /// Asks the screen the page's window is on.
    @ObservationIgnored var screen: () -> Bool = { false }
    @ObservationIgnored private var current = File(item: nil, loading: false)

    func watch(_ model: PlayerModel) async {
        let next = File(
            item: model.queue?.currentKey ?? model.currentURL?.path, loading: model.status == .loading)
        // Nothing of the last file stays up while the next one loads.
        if next.item != current.item || next.loading { forget() }
        current = next
        guard !next.loading else { return }
        while !Task.isCancelled {
            model.readDetails { [weak self] details, passthrough in
                self?.take(details, passthrough: passthrough, of: next.item)
            }
            try? await Task.sleep(for: .seconds(1))
        }
    }

    /// Nothing is shown any more: the curve would have a gap in it.
    func pause() {
        bitrates = PlayerBitrateHistory()
    }

    private func forget() {
        details = nil
        outputIsHdr = nil
        bitrates = PlayerBitrateHistory()
    }

    private func take(_ new: FfiPlaybackDetails, passthrough on: Bool, of item: String?) {
        guard item == current.item, !current.loading else { return }
        details = new
        let shows = screen()
        // Set only on a change: the tags under the title follow these.
        if screenShowsHdr != shows { screenShowsHdr = shows }
        if passthrough != on { passthrough = on }
        if outputIsHdr != new.video?.outputIsHdr { outputIsHdr = new.video?.outputIsHdr }
        if let rate = new.video?.bitrate { bitrates.add(rate) }
    }
}

/// Finds the screen the window is on, to ask whether it can show HDR.
struct PlayerScreenProbe {
    let info: PlayerInfoStore
}

#if os(iOS)
extension PlayerScreenProbe: UIViewRepresentable {
    func makeUIView(context _: Context) -> UIView {
        let view = UIView()
        view.isUserInteractionEnabled = false
        info.screen = { [weak view] in (view?.window?.screen.potentialEDRHeadroom ?? 1) > 1 }
        return view
    }

    func updateUIView(_: UIView, context _: Context) {}
}
#else
extension PlayerScreenProbe: NSViewRepresentable {
    func makeNSView(context _: Context) -> NSView {
        let view = NSView()
        info.screen = { [weak view] in
            (view?.window?.screen?.maximumPotentialExtendedDynamicRangeColorComponentValue ?? 1) > 1
        }
        return view
    }

    func updateNSView(_: NSView, context _: Context) {}
}
#endif

/// The current file, as far as the tags and the card are concerned.
@MainActor
private struct PlayerFacts {
    let model: PlayerModel
    let locale: Locale

    func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }
    func format(_ key: String, _ value: String) -> String { String(format: text(key), value) }
    func joined(_ parts: [String]) -> String { parts.joined(separator: text("comma")) }

    var hasPicture: Bool {
        // A cover picture is not a film.
        let videos = model.tracks.filter { $0.type == .video }
        return videos.isEmpty || videos.contains { !$0.isAlbumArt }
    }

    var resolution: String? {
        hasPicture ? VeloxSpec.resolutionLabel(width: model.video.width, height: model.video.height) : nil
    }

    var hdr: String? {
        guard hasPicture else { return nil }
        let format: HdrFormat? = switch model.video.hdr {
        case .hdr10: .hdr10
        case .hdr10Plus: .hdr10Plus
        case .hlg: .hlg
        case .dolbyVision: .dolbyVision
        case .sdr: nil
        }
        return VeloxSpec.hdrLabel(format, locale: locale)
    }

    var audio: MediaTrack? {
        model.tracks.first { $0.id == model.activeAudioTrackId && $0.type == .audio }
            .map { PlayerTrackNames.Track($0).media }
    }

    var atmos: Bool { audio.map(PlayerTrackNames.saysAtmos) ?? false }
}

/// Resolution, HDR and Atmos under the title; opens the file information.
struct PlayerTagRow: View {
    let model: PlayerModel
    let page: PlayerPageState
    let info: PlayerInfoStore
    let locale: Locale

    var body: some View {
        let _ = PlayerDrawCount.note("tags")
        let facts = PlayerFacts(model: model, locale: locale)
        let resolution = facts.resolution
        let hdr = facts.hdr
        let state = PlayerHdrTag.of(
            sourceIsHdr: hdr != nil, outputIsHdr: info.outputIsHdr, screenShowsHdr: info.screenShowsHdr)
        let rows = PlayerTag.rows(resolution: resolution != nil, hdr: hdr != nil, atmos: facts.atmos)
        if !rows.isEmpty {
            Button { page.toggleInfo() } label: {
                ViewThatFits(in: .horizontal) {
                    ForEach(rows.indices, id: \.self) { index in
                        HStack(spacing: 6) {
                            ForEach(rows[index], id: \.self) { tag in
                                switch tag {
                                case .resolution: chip(resolution ?? "")
                                case .atmos: chip(facts.text("tag.atmos"))
                                case .hdr:
                                    chip(
                                        state == .converted ? facts.format("tag.toSdr", hdr ?? "") : hdr ?? "",
                                        lit: state == .lit)
                                }
                            }
                        }
                    }
                }
                .animation(.easeInOut(duration: 0.2), value: state)
                // 44 points to touch, without making the title bar taller.
                .frame(minWidth: 44, alignment: .leading)
                .padding(.vertical, 13)
                .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle())
            .padding(.vertical, -13)
            .padding(.top, 2)
            .accessibilityLabel(Text(verbatim: sentence(facts, resolution: resolution, hdr: hdr, state: state)))
            .accessibilityIdentifier("playerTags")
        }
    }

    private func chip(_ text: String, lit: Bool = false) -> some View {
        Text(verbatim: text)
            .playerFont(11.5, weight: .semibold)
            .lineLimit(1)
            .fixedSize()
            .foregroundStyle(lit ? Color(hex: 0x17181B) : Color(hex: 0xCFCCC5))
            .padding(.horizontal, 6)
            .frame(minHeight: 18)
            .background {
                let shape = RoundedRectangle(cornerRadius: 5)
                if lit {
                    shape.fill(VeloxPalette.dark.lamp)
                } else {
                    shape.strokeBorder(.white.opacity(0.28), lineWidth: 1)
                }
            }
    }

    private func sentence(_ facts: PlayerFacts, resolution: String?, hdr: String?, state: PlayerHdrTag?) -> String {
        var parts: [String] = []
        if let resolution { parts.append(resolution) }
        if let hdr { parts.append(hdr) }
        if state == .lit { parts.append(facts.text("tag.shownAsHdr")) }
        if state == .converted { parts.append(facts.text("tag.converted")) }
        if facts.atmos { parts.append(facts.text("tag.atmos")) }
        parts.append(facts.text(page.infoOpen ? "tag.close" : "tag.open"))
        return facts.joined(parts)
    }
}

/// The glass card with what is known about the file.
struct PlayerInfoCard: View {
    let model: PlayerModel
    let page: PlayerPageState
    let info: PlayerInfoStore
    let place: PlayerInfoPlace
    let locale: Locale

    static func place(
        _ kind: PlayerLayoutKind, size: CGSize, safe: EdgeInsets, panel: PlayerStage.Panel,
        textSize: DynamicTypeSize
    ) -> PlayerInfoPlace? {
        let layout: PlayerInfoPlace.Layout = switch kind {
        case .phoneSideways: .phoneSideways
        case .phoneUpright: .phoneUpright
        case .pad: .pad
        case .mac: .mac
        }
        var right = 0.0
        var bottom = 0.0
        switch panel {
        case .none: break
        case .side(let width): right = width
        case .bottom(let height): bottom = height
        }
        return PlayerInfoPlace.of(
            layout, width: size.width, height: size.height,
            leading: max(PlayerControls.side(kind), safe.leading),
            // The title and the tags grow with the text and push down what is under them.
            headerTop: PlayerControls.top(kind, safe: safe)
                + (textSize.isAccessibilitySize ? 18 : textSize >= .xxLarge ? 8 : 0),
            takenRight: right, takenBottom: bottom)
    }

    private struct Row: Identifiable {
        var id: String
        var title: String
        var value: String
    }

    var body: some View {
        let _ = PlayerDrawCount.note("info")
        let facts = PlayerFacts(model: model, locale: locale)
        let rows = rows(facts)
        ViewThatFits(in: .vertical) {
            card(content(rows, facts))
            card(ScrollView { content(rows, facts) }.scrollIndicators(.hidden))
        }
        .frame(width: place.width)
        .frame(maxHeight: place.maxHeight, alignment: .top)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
    }

    private func card(_ content: some View) -> some View {
        content
            .veloxGlass(cornerRadius: 26, level: .panel)
            // A touch on the card is not one on the picture.
            .contentShape(RoundedRectangle(cornerRadius: 26))
            .onTapGesture {}
            .overlay(alignment: .topTrailing) {
                PlayerIconButton(
                    icon: "xmark", label: facts.text("tag.close"), identifier: "playerInfoClose", size: 14
                ) { page.infoOpen = false }
                .padding(.top, 4)
                .padding(.trailing, 6)
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("playerInfo")
    }

    private var facts: PlayerFacts { PlayerFacts(model: model, locale: locale) }

    private func content(_ rows: [Row], _ facts: PlayerFacts) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(verbatim: facts.text("info.title"))
                .playerFont(15, weight: .semibold)
                .padding(.trailing, 44)
                .accessibilityAddTraits(.isHeader)
            Grid(alignment: .topLeading, horizontalSpacing: place.twoColumns ? 12 : 10, verticalSpacing: 5) {
                let step = place.twoColumns ? 2 : 1
                ForEach(Array(stride(from: 0, to: rows.count, by: step)), id: \.self) { start in
                    GridRow {
                        ForEach(rows[start..<min(start + step, rows.count)]) { row in
                            Text(verbatim: row.title)
                                .foregroundStyle(.white.opacity(0.6))
                                .fixedSize()
                            Text(verbatim: row.value)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .accessibilityLabel(Text(verbatim: facts.joined([row.title, row.value])))
                                .accessibilityIdentifier("playerInfo.\(row.id)")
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

    @ViewBuilder private var curve: some View {
        let points = info.bitrates.points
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
    private func rows(_ facts: PlayerFacts) -> [Row] {
        var rows: [Row] = []
        func add(_ id: String, _ value: String?) {
            guard let value, !value.isEmpty else { return }
            rows.append(Row(id: id, title: facts.text("info.\(id)"), value: value))
        }
        let details = info.details
        if facts.hasPicture, let video = details?.video {
            var codec: [String] = []
            if let name = video.codec {
                codec.append([PlayerInfoText.codec(name), video.profile].compactMap { $0 }.joined(separator: " "))
            }
            if let depth = video.bitDepth {
                codec.append(String(format: facts.text("info.bitDepth"), Int64(depth)))
            }
            add("video", facts.joined(codec))
            if let width = video.width, let height = video.height, width > 0, height > 0 {
                add("resolution", "\(width) × \(height)")
            }
            add("fps", video.fps.map { facts.format("info.fpsValue", PlayerInfoText.frameRate($0)) })
            add("bitrate", video.bitrate.map(PlayerInfoText.bitrate))
            add("hdr", hdrRow(facts, profile: video.dolbyVisionProfile))
            add("decoder", video.hardware.map { hardware in
                guard hardware else { return facts.text("info.software") }
                return facts.joined(
                    [facts.text("info.hardware"), video.hardwareDecoder.map(PlayerInfoText.decoder)]
                        .compactMap { $0 })
            })
            add("dropped", video.droppedFrames.map { String($0) })
        }
        if let audio = facts.audio {
            let name = PlayerTrackNames.codecName(audio)
            let words = [
                name, facts.atmos ? facts.text("tag.atmos") : nil,
                VeloxSpec.channelLabel(audio.channels, locale: locale),
            ]
            add("audio", words.compactMap { $0 }.joined(separator: " "))
        }
        add("file", facts.joined(
            [
                details?.container.map(PlayerInfoText.container),
                details?.fileSize.map { VeloxFormat.fileSize(bytes: $0, locale: locale) },
            ].compactMap { $0 }))
        return rows
    }

    private func hdrRow(_ facts: PlayerFacts, profile: UInt32?) -> String? {
        guard var format = facts.hdr else { return nil }
        if model.video.hdr == .dolbyVision, let profile { format += " \(profile)" }
        let note = PlayerHdrNote.of(
            outputIsHdr: info.outputIsHdr, screenShowsHdr: info.screenShowsHdr, passthrough: info.passthrough)
        let toSdr = facts.text("info.toSdr")
        return switch note {
        case nil: format
        case .direct: facts.joined([format, facts.text("info.direct")])
        case .converted: facts.joined([format, toSdr])
        case .noScreen: why(facts, format, toSdr, "info.noScreen")
        case .turnedOff: why(facts, format, toSdr, "info.turnedOff")
        }
    }

    private func why(_ facts: PlayerFacts, _ format: String, _ toSdr: String, _ key: String) -> String {
        facts.joined([format, String(format: facts.text("info.why"), toSdr, facts.text(key))])
    }
}
