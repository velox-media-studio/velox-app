import SwiftUI
import UniformTypeIdentifiers
import VeloxPlayer
@preconcurrency import VeloxCoreBindings
#if os(iOS)
import UIKit
#else
import AppKit
#endif

/// Values a gesture or the mouse needs between two events. Nothing draws them.
@MainActor
private final class PlayerScratch {
    var brightness = 0.5
    var volume = 1.0
    var usesSystemVolume = false
    var pointer: CGPoint?
    var pointerSeen = Date.distantPast
    /// The width the touch gestures measure against.
    var width = 1.0
}

/// The playback page. Uses the shared single `CAMetalLayer` owned by the model;
/// closing the page only stops playback and leaves the session and layer alive
/// for the next open.
struct PlayerScreenView: View {
    let onClose: () -> Void
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(AppModel.self) private var app: AppModel?
    @State private var model = PlayerModel.shared
    @State private var page = PlayerPageState()
    @State private var details = PlayerDetailsStore()
    @State private var scratch = PlayerScratch()
    @State private var showErrorDetails = false
    @State private var copiedErrorDetail = false
    /// What the source says after playback of one of its files failed.
    @State private var sourceError: SourceError?
    /// Set once something has been waited for long enough to say so.
    @State private var spinning = false
    /// How tall the upright phone's page is from the title down, above the
    /// lower safe area. A guess until it has been measured.
    @State private var lowerHeight = 270.0
    #if os(iOS)
    @State private var levels = PlayerDeviceLevels()
    #endif

    var body: some View {
        GeometryReader { outer in
            let safe = outer.safeAreaInsets
            GeometryReader { geometry in
                screen(size: geometry.size, safe: safe)
            }
            .ignoresSafeArea()
        }
        .background(Color.black.ignoresSafeArea())
        // The page is dark whatever the system's appearance is.
        .environment(\.colorScheme, .dark)
        .playerSystemChrome(statusBarHidden: !controlsShown)
        .fileImporter(isPresented: picking, allowedContentTypes: pickedTypes) { result in
            guard case .success(let url) = result else { return }
            add(url, as: page.pickingKind)
        }
        .onChange(of: model.bars) { _, bars in page.sayIfNoBars(bars, locale: locale) }
        .modifier(PlayerSystemEvents(model: model, page: page, cannotPlay: text("audio.busy")))
        .onAppear(perform: appeared)
        .onChange(of: voiceOver, initial: true) { _, on in page.assistive = on }
        .onDisappear(perform: left)
        .onChange(of: model.errorInfo) { _, _ in
            showErrorDetails = false
            copiedErrorDetail = false
        }
        .onChange(of: model.queue?.currentKey) { old, new in
            // The model clears its own state for the next item; this is the page's.
            guard old != nil, new != nil else { return }
            showErrorDetails = false
            copiedErrorDetail = false
            page.itemChanged()
        }
        .onChange(of: showsError) { _, failed in
            if failed {
                page.panel = nil
                page.infoOpen = false
                page.unlock()
            }
        }
        .onChange(of: model.status == .ended) { _, ended in
            if ended, !page.locked { page.show() }
        }
        // Not on a change of rotation alone: turning the picture leaves the
        // phone as it is.
        .onChange(of: VideoSize(
            item: model.queue?.currentKey, width: model.video.shape.width, height: model.video.shape.height)
        ) { _, _ in
            #if os(iOS)
            if let upright = PlayerTurning.isUpright(
                width: model.video.shape.width, height: model.video.shape.height,
                rotation: model.video.rotation - Int32(model.picture.shape.rotation)) {
                PlayerOrientation.shared.videoShape(isUpright: upright)
            }
            #endif
        }
        .onChange(of: page.locked) { _, locked in
            #if os(iOS)
            PlayerOrientation.shared.setLocked(locked)
            #endif
        }
        .task(id: brokeWhilePlaying) { await askSource() }
        .task(id: waiting) {
            if waiting { try? await Task.sleep(for: .milliseconds(300)) }
            if !Task.isCancelled { spinning = waiting }
        }
        #if DEBUG
        .task(id: model.durationMs == nil) { await holdScrubForScreenshot() }
        // `-veloxAddAudio <path>` adds the file as if it had been picked.
        .task(id: model.durationMs == nil) {
            if model.durationMs != nil, let path = PlayerPageState.argumentValue("-veloxAddAudio") {
                add(URL(fileURLWithPath: path), as: .audio)
            }
        }
        .task(id: model.durationMs == nil) {
            await sweepForDrawCount()
            await timePreviews()
        }
        #if os(iOS)
        .task { await probeBrightness() }
        #endif
        #endif
        .task(id: HidingTimer(delay: hideDelay, interaction: page.interaction, visible: page.controlsVisible)) {
            await hideAfterDelay()
        }
    }

    private struct VideoSize: Equatable {
        var item: String?
        var width: UInt32
        var height: UInt32
    }

    private static let subtitleTypes = ["srt", "ass", "ssa", "vtt", "sub", "sup"]
        .compactMap { UTType(filenameExtension: $0) }

    /// Videos too, for their sound; a file without any is said to have none.
    private static let audioTypes: [UTType] = [.audio, .audiovisualContent]
        + ["mka", "dts", "ac3", "eac3", "thd", "flac", "opus", "ogg"].compactMap { UTType(filenameExtension: $0) }

    private var pickedTypes: [UTType] {
        page.pickingKind == .audio ? Self.audioTypes : Self.subtitleTypes
    }

    private var picking: Binding<Bool> {
        Binding(get: { page.picking }, set: { page.picking = $0 })
    }

    private func add(_ url: URL, as kind: PlayerPickedFile) {
        switch kind {
        case .subtitle:
            model.addSubtitleFile(url) { added in
                if !added { page.say(text("sub.addFailed"), kind: .problem) }
            }
        case .audio:
            model.addAudioFile(url) { problem in
                switch problem {
                case .noSound?: page.say(text("audio.add.noSound"))
                case .some: page.say(text("audio.add.failed"), kind: .problem)
                case nil: break
                }
            }
        }
    }

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    // MARK: - Layout

    private func layout(_ size: CGSize) -> PlayerLayoutKind {
        #if os(macOS)
        .mac
        #else
        UIDevice.current.userInterfaceIdiom != .phone ? .pad : size.width > size.height ? .phoneSideways : .phoneUpright
        #endif
    }

    private struct PanelPlace: Equatable {
        var width: Double
        var height: Double
        var trailing: Double
        var top: Double
        var bottom: Double
        var radius: Double
        var taken: PlayerStage.Panel
    }

    private func shownAspect(_ size: CGSize) -> Double {
        PictureRules.shownAspect(
            file: model.video.aspect ?? 16.0 / 9, turnedOnSide: abs(model.video.rotation % 180) == 90,
            choice: model.picture, window: size.height > 0 ? size.width / size.height : 0)
    }

    /// The layout of a screen held upright; nil for every other page.
    private func upright(
        _ kind: PlayerLayoutKind, size: CGSize, safe: EdgeInsets, panelOpen: Bool
    ) -> UprightLayout? {
        let fills = model.picture.general.fit != .fit
        switch kind {
        case .phoneUpright:
            return .phone(
                width: size.width, height: size.height, safeTop: safe.top, safeBottom: safe.bottom,
                controls: lowerHeight, aspect: shownAspect(size), fills: fills, panelOpen: panelOpen)
        case .pad where size.width < size.height && size.width >= UprightLayout.narrowestPad:
            return .pad(
                width: size.width, height: size.height, safeTop: safe.top, aspect: shownAspect(size),
                fills: fills, panelOpen: panelOpen)
        default:
            return nil
        }
    }

    private func sheet(_ kind: PlayerLayoutKind, size: CGSize, safe: EdgeInsets) -> PlayerSheet? {
        upright(kind, size: size, safe: safe, panelOpen: true).map { _ in kind == .pad ? .pad : .phone }
    }

    private func panelPlace(_ kind: PlayerLayoutKind, size: CGSize, safe: EdgeInsets) -> PanelPlace {
        // Held upright, a sheet under the picture, out to the edges.
        if let top = upright(kind, size: size, safe: safe, panelOpen: true)?.panelTop {
            let height = size.height - top
            return PanelPlace(
                width: size.width, height: height, trailing: 0, top: top, bottom: 0, radius: 28,
                taken: .bottom(height))
        }
        if kind == .mac {
            // A column of the window: to its edge, from top to bottom.
            let width = min(341.0, size.width)
            return PanelPlace(
                width: width, height: size.height, trailing: 0, top: 0, bottom: 0, radius: 0,
                taken: .side(width))
        }
        let pad = kind == .pad
        let inset = pad ? 16.0 : 14
        let trailing = max(inset, safe.trailing)
        let top = max(inset, safe.top)
        let width = min(pad ? 400.0 : 350, size.width - trailing - inset)
        return PanelPlace(
            width: width, height: size.height - top - inset, trailing: trailing, top: top, bottom: inset,
            radius: pad ? 30 : 36, taken: .side(width + trailing))
    }

    private struct StageKey: Equatable {
        var size: CGSize
        var stage: PlayerStage
        var picture: CGSize
    }

    private func stageKey(_ kind: PlayerLayoutKind, size: CGSize, safe: EdgeInsets) -> StageKey {
        if let tall = upright(kind, size: size, safe: safe, panelOpen: page.panel != nil) {
            return StageKey(size: tall.layer.size, stage: tall.stage, picture: tall.layer.size)
        }
        let aspect = shownAspect(size)
        let panel: PlayerStage.Panel = page.panel == nil ? .none : panelPlace(kind, size: size, safe: safe).taken
        let fitted = PlayerStage.fitted(width: size.width, height: size.height, aspect: aspect)
        return StageKey(
            size: size,
            stage: PlayerStage.beside(
                panel, width: size.width, height: size.height, aspect: aspect,
                compact: kind == .phoneSideways, rounded: kind != .mac),
            picture: CGSize(width: fitted.width, height: fitted.height))
    }

    private func screen(size: CGSize, safe: EdgeInsets) -> some View {
        let _ = PlayerDrawCount.note("screen")
        let kind = layout(size)
        let place = panelPlace(kind, size: size, safe: safe)
        let stage = stageKey(kind, size: size, safe: safe)
        let tall = upright(kind, size: size, safe: safe, panelOpen: page.panel != nil)
        let side = page.panel != nil && tall == nil
        let sideWidth: Double = if side, case .side(let width) = place.taken { width } else { 0 }
        let stalled = isStalled
        let words = UprightWords.of(model.currentItem, title: model.title, marked: model.hasMovingPicture, locale: locale)
        let frame = tall?.layer ?? CGRect(origin: .zero, size: size)
        let headerBottom = UprightLayout.headerBottom(safeTop: safe.top)
        let belowHeader = kind == .phoneUpright ? headerBottom + 8 : nil
        let dragging = page.scrub.active && model.position.isScrubbing
        let pictureRect = tall?.picture ?? drawnPicture(stage, size: size)
        return ZStack {
            Color.black
            PlayerSurface(host: model.layerHost)
                .frame(width: frame.width, height: frame.height)
                .position(x: frame.midX, y: frame.midY)
            // The one video layer still holds the previous film's last frame.
            if showsNothingYet { Color.black }
            // Its own stack, which keeps its place while the picture fades.
            ZStack {
                if let landing = page.scrub.landing {
                    PlayerLandingPicture(model: model, scrub: page.scrub, landing: landing, rect: pictureRect)
                        .id(landing.id)
                        .transition(.asymmetric(insertion: .identity, removal: .opacity))
                }
            }
            Color.black.opacity(dragging ? 0.4 : 0)
                .allowsHitTesting(false)
                .animation(.easeInOut(duration: 0.2), value: dragging)
            input
            if page.panel != nil {
                Color.clear
                    .contentShape(Rectangle())
                    .onTapGesture { page.closePanel() }
                    .accessibilityHidden(true)
            }

            // Waiting is said in the middle of what the panel leaves free.
            status(
                stalled: stalled, keys: showsKeys(kind, tall: tall != nil, taken: side, stalled: stalled),
                covered: covered(place: place, upright: tall != nil), picture: tall?.picture,
                bottom: tall?.panelTop.map { $0 - 8 } ?? size.height - UprightLayout.bottomInset(safe: safe.bottom))

            if kind == .phoneUpright {
                PlayerUprightMeasure(words: words, width: size.width) {
                    lowerHeight = $0 + UprightMetrics.fixedHeight
                }
            }

            chrome(
                kind, tall: tall != nil, safe: safe, taken: side ? place.width + place.trailing : 0,
                stalled: stalled, words: words, shade: shade(kind, tall: tall, size: size, safe: safe))

            PlayerScrubPreview(
                model: model, scrub: page.scrub, kind: kind, size: size, pictureRect: pictureRect, locale: locale)

            PlayerLostBanner(
                model: model, sourceName: sourceName,
                top: belowHeader ?? max(14, safe.top) + (controlsShown ? 56 : 4), locale: locale)

            PlayerInfoLayer(
                model: model, page: page, store: details, layout: infoLayout(kind), size: size, safe: safe,
                headerTop: headerTop(kind, safe: safe), covered: showsError || stalled || model.isDownloading,
                locale: locale)

            panel(
                kind, place: place, sheet: sheet(kind, size: size, safe: safe),
                headerTop: kind == .mac ? max(14, safe.top + 8) : tall != nil && kind == .pad ? 14 : 12)

            if page.locked, page.unlockVisible {
                PlayerUnlockButton(page: page, locale: locale, bottom: max(28, safe.bottom + 8))
                    .transition(.opacity)
            }
            PlayerHUDLayer(
                page: page, top: belowHeader ?? messageTop(kind, safe: safe), trailing: sideWidth)
            #if os(iOS)
            PlayerVolumeHost(levels: levels)
                .frame(width: 1, height: 1)
                .position(x: 0, y: 0)
            #endif
        }
        .frame(width: size.width, height: size.height)
        .coordinateSpace(.named(playerSpace))
        #if os(iOS)
        // On the window, so that a finger on a button pinches too.
        .background(PlayerPinchSurface(
            accepts: { point in
                page.panel == nil && !page.locked && !showsError && !(page.infoOpen && page.infoFrame.contains(point))
            },
            began: { page.scrub.cancelled(model: model) },
            pinched: { page.setFit($0, model, locale: locale) }))
        #endif
        .onChange(of: SubtitleHiding(
            hide: dragging || stalled || (page.infoOpen && infoLayout(kind).cardHidesSubtitles),
            status: model.status, connection: model.connection
        )) { old, new in
            if new.hide || old.hide { model.setSubtitlesHidden(new.hide) }
        }
        .onChange(of: model.awaitingSeekPicture) { _, waiting in
            // A picture that only fades is not what the film is waiting for.
            if !waiting, page.scrub.landing?.fills == true { page.scrub.fadeLanding() }
        }
        .onChange(of: model.queue?.currentKey) { page.scrub.landing = nil }
        .animation(panelAnimation, value: page.panel != nil)
        .animation(.easeInOut(duration: 0.2), value: page.unlockVisible)
        .animation(.easeInOut(duration: 0.2), value: page.infoOpen)
        .overlayPreferenceValue(PlayerSpinnerAnchor.self) { spinner in
            PlayerNetworkLine(
                model: model, page: page, spinner: spinner, below: kind == .phoneUpright, stalled: stalled,
                locale: locale)
        }
        // Read only while the badges or the card can be seen.
        .modifier(PlayerDetailsWatch(
            model: model, store: details,
            watching: !showsError && !page.locked
                && (page.infoOpen || chromeShown(upright: tall != nil))))
        .onChange(of: stage, initial: true) { old, new in
            // A new size is a new screen shape, which moves on its own.
            let duration = reduceMotion || old.size != new.size || old == new ? 0 : 0.5
            model.layerHost.setStage(new.stage, picture: new.picture, container: new.size, duration: duration)
        }
        .onChange(of: subtitlePlacement(kind, tall: tall, size: size, safe: safe), initial: true) { _, place in
            model.placeSubtitles(
                belowPicture: place.below, pictureOnTop: place.onTop, scalePercent: place.scale,
                minLift: place.minLift)
        }
    }

    private struct SubtitleHiding: Equatable {
        var hide: Bool
        // A new load shows them again, so it is said again.
        var status: PlayerPlaybackStatus
        var connection: PlayerConnection
    }

    private func drawnPicture(_ key: StageKey, size: CGSize) -> CGRect {
        PreviewPlacement.drawn(
            picture: key.picture, window: size, fit: model.picture.general.fit,
            scale: key.stage.scale, offsetX: key.stage.offsetX, offsetY: key.stage.offsetY)
    }

    private struct SubtitlePlace: Equatable {
        var below = false
        var onTop = false
        var scale: UInt32 = 100
        var minLift = 0.0
    }

    /// Only the upright phone puts subtitles under the picture or changes their
    /// size. Every layout lifts them clear of the controls.
    private func subtitlePlacement(
        _ kind: PlayerLayoutKind, tall: UprightLayout?, size: CGSize, safe: EdgeInsets
    ) -> SubtitlePlace {
        var place = SubtitlePlace()
        if kind == .phoneUpright, let tall {
            place = SubtitlePlace(
                below: tall.subtitlesBelow, onTop: tall.pictureOnTop,
                // Of the whole frame: the player itself makes up for what is cut.
                scale: UprightLayout.subtitleScale(
                    pictureHeight: tall.picture.height * cutGrowth, panelOpen: page.panel != nil))
        }
        // Under the picture they are clear of the controls already.
        guard !place.below, chromeShown(upright: tall != nil), hasTransport(stalled: isStalled) else { return place }
        let picture: CGRect
        if let tall {
            picture = tall.picture
        } else {
            let shown = stageKey(kind, size: size, safe: safe)
            picture = SubtitleLift.seen(
                window: size, fitted: shown.picture, fit: model.picture.general.fit, stage: shown.stage)
        }
        let controls = controlsHeight(kind, safe: safe)
        let codec = model.tracks.first { $0.type == .subtitle && $0.id == model.activeSubtitleTrackId }?.codec
        place.minLift = SubtitleLift.percent(
            window: size, picture: picture, controls: controls,
            // The player draws text larger over a cut picture.
            scale: Double(model.subtitleStyle.size) * Double(place.scale) / 10_000 * cutGrowth,
            styled: SubtitleRules.keepsOwnStyle(codec: codec))
        return place
    }

    /// The bars cut from what is on screen now.
    private var cutBars: PictureBars? {
        guard model.picture.general.cropBars, case .found(let bars) = model.bars else { return nil }
        return bars
    }

    /// The whole frame's height for each point of the cut picture's. Filling
    /// the window leaves text as it is.
    private var cutGrowth: Double {
        guard model.picture.general.fit != .fill else { return 1 }
        return cutBars?.wholeHeight(rotation: model.picture.shape.rotation) ?? 1
    }

    /// How far up from the bottom edge subtitles have to stay.
    private func controlsHeight(_ kind: PlayerLayoutKind, safe: EdgeInsets) -> Double {
        switch kind {
        case .phoneSideways: SubtitleLift.phoneSideways
        case .phoneUpright:
            UprightLayout.bottomInset(safe: safe.bottom) + lowerHeight + SubtitleLift.uprightGap
        case .pad: SubtitleLift.pad
        case .mac: SubtitleLift.mac
        }
    }

    private func shade(
        _ kind: PlayerLayoutKind, tall: UprightLayout?, size: CGSize, safe: EdgeInsets
    ) -> [Gradient.Stop] {
        var foot: Double?
        if model.activeSubtitleTrackId != nil {
            foot = controlsHeight(kind, safe: safe)
            // In the strip under the picture they end where the layer does.
            if kind == .phoneUpright, let tall, tall.subtitlesBelow {
                foot = min(size.height - tall.layer.maxY, controlsHeight(kind, safe: safe))
            }
        }
        let layout: SubtitleShade.Layout = switch kind {
        case .phoneSideways: .sideways
        case .phoneUpright: .upright
        case .pad: .pad
        case .mac: .mac
        }
        return SubtitleShade.stops(height: size.height, foot: foot, layout: layout).map {
            Gradient.Stop(color: .black.opacity($0.opacity), location: $0.location)
        }
    }

    private func covered(place: PanelPlace, upright: Bool) -> EdgeInsets {
        guard page.panel != nil else { return EdgeInsets() }
        return upright
            ? EdgeInsets(top: 0, leading: 0, bottom: place.height + place.bottom, trailing: 0)
            : EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: place.width + place.trailing)
    }

    private var panelAnimation: Animation {
        reduceMotion ? .easeOut(duration: 0.2) : .spring(response: 0.5, dampingFraction: 0.78)
    }

    @ViewBuilder private func panel(
        _ kind: PlayerLayoutKind, place: PanelPlace, sheet: PlayerSheet?, headerTop: Double
    ) -> some View {
        if let shown = page.panel {
            PlayerPanel(
                model: model, page: page, kind: shown, radius: place.radius, headerTop: headerTop, locale: locale,
                sheet: sheet)
                .frame(width: place.width, height: place.height)
                .padding(.trailing, place.trailing)
                .padding(.top, place.top)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                .transition(reduceMotion ? .opacity : .offset(
                    x: sheet == nil ? place.width + place.trailing : 0,
                    y: sheet == nil ? 0 : place.height
                ).combined(with: .opacity))
                .zIndex(1)
        }
    }

    // MARK: - Touches, mouse and keys

    private var input: some View {
        #if os(iOS)
        PlayerTouchSurface(
            item: model.queue?.currentKey, context: gestureContext, perform: perform, key: press)
            .accessibilityElement()
            .accessibilityLabel(Text(verbatim: text("surface")))
            .accessibilityIdentifier("playerSurface")
            .accessibilityAction {
                if page.locked {
                    page.revealUnlock()
                } else if page.controlsVisible {
                    page.hide()
                } else {
                    page.show()
                }
            }
        #else
        PlayerMouseSurface(
            click: {
                if page.panel != nil {
                    page.closePanel()
                } else if !showsError {
                    model.togglePlayPause()
                    page.show()
                }
            },
            scroll: scrolled, key: press)
        .onContinuousHover { phase in
            guard case .active(let location) = phase else { return }
            pointerMoved(to: location)
        }
        .accessibilityHidden(true)
        #endif
    }

    #if os(iOS)
    private var gestureContext: @MainActor (Double, Double) -> PlayerGestureMachine.Context {
        { width, height in
            scratch.width = width
            return PlayerGestureMachine.Context(
                width: width, height: height, durationMs: showsError ? 0 : model.durationMs ?? 0,
                positionMs: model.position.shownMs, rate: model.speed, controlsVisible: controlsShown,
                locked: page.locked)
        }
    }

    private func perform(_ actions: [PlayerGestureMachine.Action]) {
        for action in actions {
            switch action {
            case .showControls:
                page.show()
            case .hideControls:
                if !showsError { page.hide() }
            case .togglePlayPause:
                model.togglePlayPause()
                page.show()
            case .skip(let seconds, let total):
                model.skip(by: Int64(seconds) * 1000)
                page.splash(
                    forward: seconds > 0,
                    text: String(format: text(seconds > 0 ? "skip.forward" : "skip.back"), Int64(abs(total))))
            case .holdBegan(let rate):
                model.setSpeed(rate)
                page.flash(PlayerHUD(icon: "forward.fill", text: SpeedScale.label(rate) + "×"), stays: true)
            case .holdEnded(let restore):
                model.setSpeed(restore)
                page.clearHUD()
            case .seekMoved(let target, let offset):
                page.scrub.swipeMoved(targetMs: target, offsetMs: offset, width: scratch.width, model: model)
                if !page.controlsVisible { page.show() }
            case .seekEnded:
                page.scrub.released(model: model)
                page.show()
            case .seekCancelled:
                page.scrub.cancelled(model: model)
            case .brightnessBegan:
                scratch.brightness = levels.brightness ?? 0.5
            case .brightness(let delta):
                let value = min(max(scratch.brightness + delta, 0), 1)
                levels.setBrightness(value)
                page.flash(PlayerHUD(icon: "sun.max.fill", text: percent(value), level: value))
            case .volumeBegan:
                let system = levels.systemVolume
                scratch.usesSystemVolume = system != nil
                scratch.volume = system ?? (model.isMuted ? 0 : min(model.volume, 100) / 100)
            case .volume(let delta):
                let value = min(max(scratch.volume + delta, 0), 1)
                if scratch.usesSystemVolume {
                    levels.setSystemVolume(value)
                } else {
                    setPlayerVolume(value * 100)
                }
                page.flash(volumeHUD(value))
            case .revealUnlock:
                page.revealUnlock()
            }
        }
    }
    #else
    private func scrolled(_ x: Double, _ y: Double) {
        guard !showsError else { return }
        if abs(y) > abs(x) {
            changeVolume(by: y * 0.3)
        } else if x != 0 {
            let width = max(NSApp.keyWindow?.frame.width ?? 1000, 1)
            page.scrub.scrolled(dx: x, width: width, model: model)
            page.show()
        }
    }

    private func pointerMoved(to location: CGPoint) {
        // A view that lays itself out again reports the pointer without a move.
        guard scratch.pointer != location else { return }
        scratch.pointer = location
        guard !page.controlsVisible || Date().timeIntervalSince(scratch.pointerSeen) > 0.4 else { return }
        scratch.pointerSeen = Date()
        page.show()
    }
    #endif

    private var fullscreen: Bool {
        #if os(macOS)
        NSApp.keyWindow?.styleMask.contains(.fullScreen) == true
        #else
        false
        #endif
    }

    private func press(_ key: PlayerKey) {
        guard !page.locked,
              let command = PlayerCommand.of(
                key, panelOpen: page.panel != nil, infoOpen: page.infoOpen, fullscreen: fullscreen)
        else { return }
        switch command {
        case .closePanel:
            page.closePanel()
            return
        case .closeInfo:
            page.infoOpen = false
            return
        case .exitFullscreen, .fullscreen:
            #if os(macOS)
            NSApp.keyWindow?.toggleFullScreen(nil)
            #endif
            return
        default:
            break
        }
        if command == .next {
            if model.hasList, model.queue?.hasNext == true {
                model.next()
                page.show()
            }
            return
        }
        guard !showsError else { return }
        switch command {
        case .playPause:
            model.togglePlayPause()
            page.show()
        case .back:
            model.skip(by: -10_000)
            page.show()
        case .forward:
            model.skip(by: 30_000)
            page.show()
        case .volumeUp: changeVolume(by: 5)
        case .volumeDown: changeVolume(by: -5)
        case .mute:
            let muted = !model.isMuted
            model.setMuted(muted)
            page.flash(volumeHUD(muted ? 0 : min(model.volume, 100) / 100))
        case .nextSubtitle:
            let tracks = model.tracks.filter { $0.type == .subtitle }
            let next = PlayerCommand.subtitle(after: model.activeSubtitleTrackId, in: tracks.map(\.id))
            model.selectSubtitleTrack(next)
            let name = tracks.first { $0.id == next }
                .map { PlayerTrackNames.subtitle(.init($0, hidesFileName: playsFromServer), locale: locale).name } ?? text("sub.off")
            page.say(String(format: text("sub.toast"), name))
        case .slower, .faster:
            let rate = SpeedScale.step(from: model.speed, up: command == .faster)
            model.setSpeed(rate)
            page.flash(PlayerHUD(icon: "gauge.with.needle", text: SpeedScale.label(rate) + "×"))
        case .togglePanel:
            if page.panel == nil { page.open(.tabs(.subtitles)) } else { page.closePanel() }
        case .previousFrame: page.stepFrame(model, backward: true, locale: locale)
        case .nextFrame: page.stepFrame(model, backward: false, locale: locale)
        case .loop: page.pressLoop(model, .cycle, locale: locale)
        case .toggleInfo: page.toggleInfo()
        case .next, .closeInfo, .closePanel, .exitFullscreen, .fullscreen:
            break
        }
    }

    private func changeVolume(by amount: Double) {
        let value = min(max((model.isMuted ? 0 : model.volume) + amount, 0), 100)
        setPlayerVolume(value)
        page.flash(volumeHUD(value / 100))
    }

    private func setPlayerVolume(_ value: Double) {
        if model.isMuted { model.setMuted(false) }
        model.setVolume(value)
    }

    private func percent(_ share: Double) -> String { "\(Int((share * 100).rounded()))%" }

    private func volumeHUD(_ share: Double) -> PlayerHUD {
        PlayerHUD(
            icon: share == 0 ? "speaker.slash.fill" : "speaker.wave.2.fill", text: percent(share), level: share)
    }

    // MARK: - Controls

    private var showsError: Bool {
        !model.isDownloading && model.status == .error
    }

    private var waiting: Bool {
        #if DEBUG
        // Buffering with a picture, which a local file does not stay in.
        if PlayerPageState.argument("-veloxFakeBuffering"), model.durationMs != nil { return true }
        #endif
        return model.isDownloading || model.status == .loading || model.status == .buffering
            // The connection first: waiting for data changes with every seek,
            // and only matters here once the source is in trouble.
            || (model.connection != .ok && model.isWaitingForData)
    }

    /// The source is gone and playback has stopped for want of data. Reads the
    /// position only then, so that playing does not redraw the page.
    private var isStalled: Bool {
        #if DEBUG
        if PlayerPageState.argumentValue("-veloxFakeLink") == "stalled" { return true }
        #endif
        guard model.connection != .ok, model.status != .error, model.isWaitingForData else { return false }
        return true
    }

    private var controlsShown: Bool {
        if page.hideControlsForTest || page.locked { return false }
        return page.controlsVisible || showsError || isStalled
    }

    private var hideDelay: Double? {
        #if os(macOS)
        let pointer = true
        #else
        let pointer = false
        #endif
        return PlayerChromeConditions(
            playing: !model.paused && model.status != .ended, scrubbing: model.position.isScrubbing,
            panelOpen: page.panel != nil, failed: showsError, waiting: waiting || isStalled,
            voiceOver: voiceOver
        ).autoHideDelay(pointer: pointer)
    }

    private struct HidingTimer: Equatable {
        var delay: Double?
        var interaction: Int
        var visible: Bool
    }

    private func hideAfterDelay() async {
        guard page.controlsVisible, !page.keepControls, let hideDelay else { return }
        try? await Task.sleep(for: .seconds(hideDelay))
        guard !Task.isCancelled else { return }
        page.hide()
        #if os(macOS)
        // The pointer comes back with the next move of the mouse.
        if NSApp.isActive, NSApp.keyWindow != nil { NSCursor.setHiddenUntilMouseMoves(true) }
        #endif
    }

    private func chromeShown(upright: Bool) -> Bool {
        // Held upright, the panel covers the lower part; the controls give way.
        controlsShown && !(upright && page.panel != nil)
    }

    private func hasTransport(stalled: Bool) -> Bool {
        !showsError && !stalled && !model.isDownloading
    }

    /// Rewind, play and forward: once there is a picture, and also while it
    /// buffers. Not while the progress bar is dragged.
    private func showsKeys(_ kind: PlayerLayoutKind, tall: Bool, taken: Bool, stalled: Bool) -> Bool {
        chromeShown(upright: tall) && hasTransport(stalled: stalled) && !showsNothingYet && !taken && kind != .mac
            && !(page.infoOpen && infoLayout(kind).cardHidesMiddleKeys)
            // Under the progress bar of an upright phone, the time bubble is clear of them.
            && (kind == .phoneUpright || !model.position.isScrubbing)
    }

    @ViewBuilder private func chrome(
        _ kind: PlayerLayoutKind, tall: Bool, safe: EdgeInsets, taken: Double, stalled: Bool, words: UprightWords,
        shade: [Gradient.Stop]
    ) -> some View {
        let shown = chromeShown(upright: tall)
        let transport = hasTransport(stalled: stalled)
        ZStack {
            if shown, kind == .phoneUpright {
                // It would dim the words of a lost link, which has no controls below.
                if !stalled { PlayerUprightShade(stops: shade).allowsHitTesting(false) }
            } else if shown, taken == 0 {
                LinearGradient(stops: shade, startPoint: .top, endPoint: .bottom)
                    .allowsHitTesting(false)
            }
            if shown {
                PlayerControls(
                    model: model, page: page, layout: kind, safe: safe, taken: taken, details: details,
                    words: words, showsTransport: transport,
                    showsKeys: showsKeys(kind, tall: tall, taken: taken > 0, stalled: stalled),
                    busy: waiting && spinning, onClose: close, locale: locale)
            }
        }
        .animation(.easeInOut(duration: 0.2), value: shown)
    }

    private func infoLayout(_ kind: PlayerLayoutKind) -> PlayerInfoPlace.Layout {
        switch kind {
        case .phoneSideways: .phoneSideways
        case .phoneUpright: .phoneUpright
        case .pad: .pad
        case .mac: .mac
        }
    }

    /// Where the title bar starts, as `PlayerControls` has it.
    private func headerTop(_ kind: PlayerLayoutKind, safe: EdgeInsets) -> Double {
        switch kind {
        case .phoneSideways: max(14, safe.top)
        case .phoneUpright: UprightLayout.topInset(safe: safe.top)
        case .pad: max(36, safe.top + 8)
        case .mac: max(24, safe.top + 8)
        }
    }

    /// Where the volume pill and messages are, lying down and on the Mac.
    private func messageTop(_ kind: PlayerLayoutKind, safe: EdgeInsets) -> Double {
        let header = headerTop(kind, safe: safe)
        return switch kind {
        case .phoneSideways: controlsShown ? header + 58 : 18
        case .pad: controlsShown ? header + 54 : max(54, safe.top + 8)
        case .mac: controlsShown ? header + 72 : max(54, safe.top + 8)
        case .phoneUpright: UprightLayout.headerBottom(safeTop: safe.top) + 8
        }
    }

    private func close() {
        onClose()
    }

    // MARK: - Coming and going

    private func appeared() {
        page.show()
        #if os(iOS)
        levels.attach()
        StatusBarStyleStore.shared.playerStyle = .lightContent
        let video = model.video
        let known = PlayerTurning.isUpright(
            width: video.shape.width, height: video.shape.height, rotation: video.rotation)
        PlayerOrientation.shared.playerOpened(videoIsUpright: known ?? app?.knownUpright)
        #endif
    }

    private func left() {
        page.scrub.cancelled(model: model)
        model.setSubtitlesHidden(false)
        model.layerHost.setStage(.full, picture: .zero, container: .zero, duration: 0)
        model.placeSubtitles(belowPicture: false, pictureOnTop: false, scalePercent: 100)
        #if os(iOS)
        levels.detach()
        StatusBarStyleStore.shared.playerStyle = nil
        PlayerOrientation.shared.playerClosed()
        #endif
    }

    #if DEBUG
    /// `-veloxScrub 0.4` holds the progress bar there, as a finger would.
    private func holdScrubForScreenshot() async {
        guard model.durationMs != nil,
              let share = PlayerPageState.argumentValue("-veloxScrub").flatMap(Double.init) else { return }
        // Taken up again for a while: a page still turning drops the drag along
        // with the bar it replaces.
        for _ in 0..<4 {
            holdBar(at: share)
            try? await Task.sleep(for: .seconds(1))
        }
    }

    private func holdBar(at share: Double) {
        let bar = page.scrub.bar
        let length = max(bar.width - 12, 1)
        page.scrub.barMoved(x: share * length, lift: 0, length: length, finger: nil, model: model)
    }

    /// `-veloxScrubSweep` drags along the progress bar, to count what is drawn
    /// meanwhile with `-veloxBodyCount`.
    private func sweepForDrawCount() async {
        guard PlayerPageState.argument("-veloxScrubSweep"), model.durationMs != nil else { return }
        try? await Task.sleep(for: .seconds(0.3))
        PlayerDrawCount.note("sweepStart")
        for step in 1...30 {
            holdBar(at: Double(step) / 40)
            try? await Task.sleep(for: .milliseconds(20))
        }
        PlayerDrawCount.note("sweepEnd")
        page.scrub.released(model: model)
    }

    /// `-veloxPreviewTiming` asks for pictures all over the film, one after
    /// another, and prints how long each took to reach the page.
    private func timePreviews() async {
        guard PlayerPageState.argument("-veloxPreviewTiming"), let duration = model.durationMs else { return }
        try? await Task.sleep(for: .seconds(1))
        let clock = ContinuousClock()
        var times: [Double] = []
        var missed = 0
        model.previewBegan()
        for step in 0..<60 {
            // Far apart, and back and forth, as a quick drag goes.
            let share = Double((step * 37) % 101) / 101
            let before = model.preview.picture
            let start = clock.now
            model.previewMoved(to: UInt64(share * Double(duration)))
            while model.preview.picture === before, clock.now - start < .seconds(2) {
                try? await Task.sleep(for: .milliseconds(1))
            }
            if model.preview.picture === before {
                missed += 1
            } else {
                let taken = (clock.now - start).components
                times.append(Double(taken.seconds) * 1000 + Double(taken.attoseconds) / 1e15)
            }
            try? await Task.sleep(for: .milliseconds(150))
        }
        model.previewEnded()
        times.sort()
        guard !times.isEmpty else { return NSLog("velox-preview-timing none, missed %d", missed) }
        NSLog(
            "velox-preview-timing n=%d median=%.1f p95=%.1f max=%.1f missed=%d",
            times.count, times[times.count / 2], times[min(times.count * 95 / 100, times.count - 1)],
            times[times.count - 1], missed)
    }

    #if os(iOS)
    /// `-veloxBrightnessProbe` changes the brightness, closes the page and
    /// prints the screen's brightness before, during and after.
    private func probeBrightness() async {
        guard PlayerPageState.argument("-veloxBrightnessProbe") else { return }
        try? await Task.sleep(for: .seconds(2))
        guard let screen = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first?.screen
        else { return }
        NSLog("velox-brightness before %.3f", screen.brightness)
        levels.setBrightness(0.9)
        NSLog("velox-brightness changed %.3f", screen.brightness)
        // Outlives the page.
        Task {
            try? await Task.sleep(for: .seconds(2))
            NSLog("velox-brightness closed %.3f", screen.brightness)
        }
        try? await Task.sleep(for: .seconds(0.3))
        close()
    }
    #endif
    #endif

    // MARK: - Waiting and failing

    private var showsNothingYet: Bool {
        model.durationMs == nil && (model.status == .loading || model.status == .error)
    }

    /// A file of a source that had loaded and then failed.
    private var brokeWhilePlaying: Bool {
        model.sourceFile != nil && model.sourceFailure == nil && model.openError == nil
            && model.status == .error
    }

    /// The player only knows that the stream broke; the source knows why.
    private func askSource() async {
        sourceError = nil
        guard brokeWhilePlaying, let file = model.sourceFile, let client = app?.sources.client else { return }
        do {
            try await client.reconnect(source: file.sourceId)
        } catch {
            if !Task.isCancelled { sourceError = SourceError.from(error) }
        }
    }

    private var sourceProblem: PlaybackProblem? {
        if let failure = model.sourceFailure { return PlaybackProblem(SourceError(failure)) }
        if let error = model.openError { return PlaybackProblem(error.category) }
        return sourceError.flatMap(PlaybackProblem.init)
    }

    private var sourceStrings: SourcesStrings { SourcesStrings(locale: locale) }

    private var lostTitle: String {
        String(format: text("lost.title"), PlayerInfoText.spaced(sourceName, in: locale))
    }

    private var playsFromServer: Bool {
        model.sourceFile.map { app?.sources.isServer($0.sourceId) == true } ?? false
    }

    private var sourceName: String {
        model.sourceFile
            .flatMap { app?.sources.store.state.source($0.sourceId) }
            .map(sourceStrings.sourceName) ?? model.title ?? ""
    }

    @ViewBuilder private func status(
        stalled: Bool, keys: Bool, covered: EdgeInsets, picture: CGRect?, bottom: Double
    ) -> some View {
        if model.isDownloading {
            downloadingPage(covered: covered)
        } else if showsError {
            if let problem = sourceProblem {
                let file = model.sourceFile
                let onServer = file.map { app?.sources.isServer($0.sourceId) == true } ?? false
                let name = (onServer ? nil : file?.path.split(separator: "/").last.map(String.init))
                    ?? model.title ?? ""
                sourceErrorPage(problem, source: file == nil ? "" : sourceName, name: name) { model.retry() }
            } else {
                errorPage
            }
        } else if stalled, let picture {
            PlayerUprightLost(
                title: lostTitle, message: text("lost.text"),
                picture: picture, bottom: bottom
            ) {
                ProgressView().controlSize(.large).tint(VeloxPalette.dark.lamp)
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("playerLost")
        } else if stalled {
            PlayerNoticePage(
                title: lostTitle, message: text("lost.text"),
                titleIdentifier: "playerLostTitle", messageIdentifier: "playerLostText", covered: covered
            ) {
                ProgressView().controlSize(.large).tint(VeloxPalette.dark.lamp)
            } extra: {
                EmptyView()
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("playerLost")
        } else if waiting, spinning, !keys {
            PlayerSpinner(text: page.sayingNetwork ? nil : model.isConnecting
                ? sourceStrings("play.connecting")
                : L10n.string("player.loading", locale: locale))
                .padding(covered)
                .allowsHitTesting(false)
        }
    }

    private func downloadingPage(covered: EdgeInsets) -> some View {
        PlayerNoticePage(title: L10n.string("player.downloading", locale: locale), message: nil,
                         titleIdentifier: "playerDownloadingTitle", covered: covered) {
            ProgressView().controlSize(.large).tint(VeloxPalette.dark.lamp)
        } extra: {
            Button(L10n.string("player.cancel", locale: locale)) {
                model.cancelDownload()
                close()
            }
            .buttonStyle(PlayerPageButtonStyle())
            .padding(.top, 10)
            .accessibilityIdentifier("playerCancelDownload")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerDownloading")
    }

    private func sourceErrorPage(
        _ problem: PlaybackProblem, source: String, name: String, retry: @escaping () -> Void
    ) -> some View {
        let strings = sourceStrings
        func line(_ line: PlaybackProblem.Line) -> String {
            switch line.argument {
            case .none: strings(line.key)
            case .sourceName: strings(line.key, source)
            case .fileName: strings(line.key, name)
            }
        }
        return PlayerNoticePage(title: line(problem.title), message: line(problem.text)) {
            errorMark
        } extra: {
            HStack(spacing: 12) {
                Button(L10n.string("player.close", locale: locale), action: close)
                    .buttonStyle(PlayerPageButtonStyle())
                    .accessibilityIdentifier("playerErrorClose")
                if problem.canRetry { retryButton(retry) }
                nextButton
            }
            .padding(.top, 10)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerError")
    }

    private var errorMark: some View {
        Image(systemName: "exclamationmark.triangle")
            .font(.system(size: 34, weight: .medium))
            .foregroundStyle(VeloxPalette.dark.lamp)
    }

    private func retryButton(_ retry: @escaping () -> Void) -> some View {
        Button(L10n.string("common.retry", locale: locale)) {
            retry()
            page.show()
        }
        .buttonStyle(PlayerPageButtonStyle(main: true))
        .accessibilityIdentifier("playerRetry")
    }

    /// Past an item of a list that does not open.
    @ViewBuilder private var nextButton: some View {
        if model.hasList, model.queue?.hasNext == true {
            Button(model.nextTitle(locale)) {
                model.next()
                page.show()
            }
            .buttonStyle(PlayerPageButtonStyle())
            .accessibilityIdentifier("playerErrorNext")
        }
    }

    private var errorPage: some View {
        PlayerNoticePage(
            title: L10n.string("player.error.title", locale: locale),
            message: model.errorInfo.map { errorSummary(for: $0.category) }
        ) {
            errorMark
        } extra: {
            // A source's detail would show the address the file streams from.
            let detail = model.openRequest == nil ? model.errorInfo?.detail ?? "" : ""
            if !detail.isEmpty, showErrorDetails {
                Text(verbatim: detail)
                    .playerFont(12)
                    .foregroundStyle(VeloxPalette.dark.dimText)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("playerErrorDetail")
                Button(L10n.string(copiedErrorDetail ? "player.error.copied" : "player.error.copy", locale: locale)) {
                    copyToPasteboard(detail)
                    copiedErrorDetail = true
                }
                .buttonStyle(PlayerPageButtonStyle())
                .accessibilityIdentifier("playerErrorCopy")
            }
            HStack(spacing: 12) {
                if !detail.isEmpty {
                    Button(L10n.string("player.error.details", locale: locale)) { showErrorDetails.toggle() }
                        .buttonStyle(PlayerPageButtonStyle())
                        .accessibilityAddTraits(showErrorDetails ? .isSelected : [])
                        .accessibilityIdentifier("playerErrorDetails")
                }
                retryButton { model.retry() }
                nextButton
            }
            .padding(.top, 10)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("playerError")
    }

    private func errorSummary(for category: PlayerErrorCategory) -> String {
        let key: String
        switch category {
        case .fileNotFound: key = "player.error.notFound"
        case .permissionDenied: key = "player.error.permissionDenied"
        case .unsupportedFormat: key = "player.error.unsupportedFormat"
        case .damagedFile: key = "player.error.damagedFile"
        case .openFailed: key = "player.error.openFailed"
        case .other: key = "player.error.other"
        }
        return L10n.string(key, locale: locale)
    }

    private func copyToPasteboard(_ text: String) {
        #if os(iOS)
        UIPasteboard.general.string = text
        #else
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}

private extension View {
    /// Hides the home indicator at all times, and the status bar along with the
    /// controls.
    @ViewBuilder
    func playerSystemChrome(statusBarHidden: Bool) -> some View {
        #if os(iOS)
        self
            .statusBarHidden(statusBarHidden)
            .persistentSystemOverlays(.hidden)
        #else
        self
        #endif
    }
}
