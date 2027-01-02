import SwiftUI
import VeloxPlayer

enum PlayerLayoutKind: Equatable {
    case phoneSideways, phoneUpright, pad, mac
}

/// Sizes follow the text size, up to where each part still has room.
private struct PlayerFont: ViewModifier {
    let size: Double
    let weight: Font.Weight
    @ScaledMetric(relativeTo: .body) private var scale = 1.0

    func body(content: Content) -> some View {
        content.font(.system(size: size * scale, weight: weight))
    }
}

extension View {
    func playerFont(_ size: Double, weight: Font.Weight = .regular) -> some View {
        modifier(PlayerFont(size: size, weight: weight))
    }

    /// The pill behind a button of the player.
    func playerGlassCircle() -> some View {
        veloxGlassPill()
    }
}

extension View {
    /// A soft dark behind white marks that have no disc of their own, so that
    /// they can be made out over a bright picture.
    func playerLift(_ lifted: Bool = true) -> some View {
        shadow(color: .black.opacity(lifted ? 0.55 : 0), radius: 3, y: 1)
    }
}

struct PlayerPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.opacity(configuration.isPressed ? 0.6 : 1)
    }
}

/// A button showing only a symbol.
struct PlayerIconButton: View {
    let icon: String
    let label: String
    let identifier: String
    var size = 19.0
    var diameter = 44.0
    var glass = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Group {
                if glass {
                    symbol.playerGlassCircle()
                } else {
                    symbol
                }
            }
            .contentShape(Circle())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(identifier)
    }

    private var symbol: some View {
        Image(systemName: icon)
            .font(.system(size: size, weight: .medium))
            .foregroundStyle(.white)
            .playerLift(!glass)
            .frame(width: diameter, height: diameter)
    }
}

/// A spinner drawn by SwiftUI alone. With the system's `ProgressView`, a UIKit
/// view, on the middle button, taps went through to the picture.
private struct PlayerButtonSpinner: View {
    var body: some View {
        TimelineView(.animation) { context in
            Circle()
                .trim(from: 0, to: 0.7)
                .stroke(VeloxPalette.dark.lamp, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                .rotationEffect(.degrees(context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1) * 360))
        }
        .frame(width: 30, height: 30)
        .playerSpinnerMark()
    }
}

/// Play, pause or replay; reads nothing that changes while the film runs.
struct PlayerPlayButton: View {
    let model: PlayerModel
    let page: PlayerPageState
    let locale: Locale
    var size: Double
    var diameter: Double
    var filled = false
    /// Buffering: a spinner stands in for the symbol; the button still works.
    var busy = false

    var body: some View {
        let ended = model.status == .ended
        Button {
            if ended { model.play() } else { model.togglePlayPause() }
            page.show()
        } label: {
            Group {
                if busy {
                    PlayerButtonSpinner()
                } else {
                    Image(systemName: ended ? "arrow.counterclockwise" : model.paused ? "play.fill" : "pause.fill")
                        .font(.system(size: size, weight: .semibold))
                        .contentTransition(.symbolEffect(.replace))
                        .foregroundStyle(.white)
                }
            }
                .playerLift(!filled)
                .frame(width: diameter, height: diameter)
                .background {
                    // Waiting takes the disc away too: the line about the network sits there.
                    if filled && !busy { Circle().fill(.ultraThinMaterial).overlay(Circle().fill(.white.opacity(0.08))) }
                }
                .contentShape(Circle())
        }
        .buttonStyle(PlayerPressStyle())
        .accessibilityLabel(Text(verbatim: L10n.string(
            ended ? "player.replay" : model.paused ? "player.play" : "player.pause", locale: locale)))
        .accessibilityValue(Text(verbatim: busy ? L10n.string("player.loading", locale: locale) : ""))
        .accessibilityIdentifier("playerPlayPause")
    }
}

/// Everything on top of the picture while the controls show.
struct PlayerControls: View {
    let model: PlayerModel
    let page: PlayerPageState
    let layout: PlayerLayoutKind
    let safe: EdgeInsets
    /// The width the panel takes from the right.
    let taken: Double
    let details: PlayerDetailsStore
    /// The words over the progress bar of a phone held upright.
    let words: UprightWords
    let showsTransport: Bool
    /// The three keys in the middle are up.
    let showsKeys: Bool
    /// Waited for long enough to show a spinner.
    let busy: Bool
    let onClose: () -> Void
    let locale: Locale

    private var side: Double {
        switch layout {
        case .phoneSideways: 58
        case .phoneUpright: 14
        case .pad: 36
        case .mac: 24
        }
    }

    /// Only the phone has glass behind its round buttons.
    private var isPhone: Bool { layout == .phoneSideways || layout == .phoneUpright }

    private var leading: Double { max(side, safe.leading) }
    private var trailing: Double { taken > 0 ? taken + 10 : max(side, safe.trailing) }

    private var top: Double {
        switch layout {
        case .phoneSideways: max(14, safe.top)
        case .phoneUpright: UprightLayout.topInset(safe: safe.top)
        case .pad: max(36, safe.top + 8)
        case .mac: max(24, safe.top + 8)
        }
    }

    private var bottom: Double {
        switch layout {
        case .phoneSideways: max(18, safe.bottom)
        case .phoneUpright: UprightLayout.bottomInset(safe: safe.bottom)
        case .pad: max(28, safe.bottom + 8)
        case .mac: 16
        }
    }

    var body: some View {
        let _ = PlayerDrawCount.note("controls")
        Group {
            if layout == .phoneUpright {
                upright
            } else {
                wideScreen
            }
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .animation(.easeInOut(duration: 0.2), value: dragging)
    }

    /// The buttons at the top and in the middle give way to a drag.
    private var dragging: Bool {
        layout != .mac && page.scrub.active && model.position.isScrubbing
    }

    private var wideScreen: some View {
        ZStack {
            // Left out rather than made transparent: after a spell at opacity 0
            // the middle key went on passing taps through to the picture.
            if showsKeys {
                transport
                    .offset(y: layout == .pad ? -5 : -17)
                    .transition(.opacity)
            }
            VStack(spacing: 0) {
                if !dragging { header.transition(.opacity) }
                Spacer(minLength: 0)
                if showsTransport {
                    PlayerTimeline(model: model, page: page, locale: locale)
                        // Above the buttons, so that the bubble is not cut.
                        .zIndex(1)
                    actions.padding(.top, 4)
                }
            }
            .padding(.top, top)
            .padding(.bottom, bottom)
            .padding(.leading, leading)
            .padding(.trailing, trailing)
        }
    }

    /// Everything but the two round buttons at the top is within reach of a thumb.
    private var upright: some View {
        VStack(spacing: 0) {
            if !dragging { header.padding(.horizontal, side).transition(.opacity) }
            Spacer(minLength: 0)
            if showsTransport {
                VStack(spacing: UprightMetrics.gap) {
                    PlayerUprightHeading(words: words, hidden: model.position.isScrubbing) {
                        PlayerTagRow(
                            model: model, page: page, store: details, locale: locale, reach: (top: 18, bottom: 8))
                    } trailing: {
                        turnButton
                    }
                        .padding(.horizontal, UprightMetrics.side)
                    PlayerTimeline(model: model, page: page, locale: locale, timeInset: 6)
                        .padding(.horizontal, UprightMetrics.side - 6)
                        .zIndex(1)
                    // Room for the keys also before there is a picture.
                    ZStack {
                        if showsKeys { uprightKeys }
                    }
                    .frame(height: UprightMetrics.keys)
                    actions
                        .padding(UprightMetrics.barPadding)
                        .veloxGlass(cornerRadius: 20)
                        .padding(.horizontal, 10)
                }
            }
        }
        .padding(.top, top)
        .padding(.bottom, bottom)
    }

    @ViewBuilder private var turnButton: some View {
        #if os(iOS)
        PlayerIconButton(
            icon: "rectangle.portrait.rotate",
            label: L10n.string(layout == .phoneUpright ? "turn.sideways" : "turn.upright", locale: locale, table: "Player"),
            identifier: "playerTurn", glass: true
        ) {
            PlayerOrientation.shared.turn()
            page.show()
        }
        #endif
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 12) {
            PlayerIconButton(
                icon: layout == .mac ? "chevron.left" : "xmark",
                label: L10n.string("player.close", locale: locale), identifier: "playerClose",
                glass: isPhone, action: onClose)
            if layout != .phoneUpright {
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: model.title ?? "")
                        .playerFont(16, weight: .semibold)
                        .foregroundStyle(.white)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("playerTitle")
                    PlayerTagRow(model: model, page: page, store: details, locale: locale)
                        .padding(.top, 3)
                        .lineLimit(1)
                }
                .shadow(color: .black.opacity(0.5), radius: 2)
                // Ahead of the spacer, so that the badges get all the room there is.
                .layoutPriority(1)
            }
            Spacer(minLength: 8)
            if layout == .phoneSideways, showsTransport, taken == 0 { turnButton }
            if layout != .mac, showsTransport {
                PlayerIconButton(
                    icon: "lock", label: L10n.string("lock", locale: locale, table: "Player"),
                    identifier: "playerLock", glass: isPhone
                ) { page.lock() }
            }
        }
    }

    private var transport: some View {
        HStack(spacing: 56) {
            PlayerIconButton(
                icon: "gobackward.10", label: L10n.string("player.rewind10", locale: locale),
                identifier: "playerRewind10", size: 30, diameter: 64, glass: isPhone
            ) { skip(-10_000) }
            PlayerPlayButton(model: model, page: page, locale: locale, size: 32, diameter: 76, filled: true, busy: busy)
            PlayerIconButton(
                icon: "goforward.30", label: L10n.string("forward30", locale: locale, table: "Player"),
                identifier: "playerForward30", size: 30, diameter: 64, glass: isPhone
            ) { skip(30_000) }
        }
        .environment(\.layoutDirection, .leftToRight)
    }

    private var uprightKeys: some View {
        HStack(spacing: 36) {
            PlayerIconButton(
                icon: "gobackward.10", label: L10n.string("player.rewind10", locale: locale),
                identifier: "playerRewind10", size: 30, diameter: 54
            ) { skip(-10_000) }
            PlayerPlayButton(model: model, page: page, locale: locale, size: 32, diameter: 76, filled: true, busy: busy)
            PlayerIconButton(
                icon: "goforward.30", label: L10n.string("forward30", locale: locale, table: "Player"),
                identifier: "playerForward30", size: 30, diameter: 54
            ) { skip(30_000) }
        }
        .environment(\.layoutDirection, .leftToRight)
    }

    private func skip(_ milliseconds: Int64) {
        model.skip(by: milliseconds)
        page.show()
    }

    // MARK: - The row under the progress bar

    private struct Action {
        var icon: String
        var text: String
        var identifier: String
        var run: Run
        var isOn = false
        var showsText = true
        var isEnabled = true
    }

    private enum Run {
        case open(PlayerPanelKind)
        case now(@MainActor () -> Void)
    }

    private var actionList: [Action] {
        func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }
        let subtitles: Bool
        let settings: Bool
        if case .tabs(let tab) = page.panel {
            subtitles = PanelMemory.isTracks(tab.page)
            settings = !subtitles
        } else {
            subtitles = false
            settings = false
        }
        var list = [
            Action(
                icon: "captions.bubble", text: text("subtitlesAndAudio"), identifier: "playerSubtitlesAudio",
                run: .open(page.tracksPanel), isOn: subtitles),
            Action(
                icon: "gauge.with.needle",
                text: String(format: text("speed.button"), SpeedScale.label(model.speed)),
                identifier: "playerSpeed", run: .open(.speed), isOn: page.panel == .speed),
            Action(
                icon: "slider.horizontal.3", text: text("more"), identifier: "playerMore",
                run: .open(page.morePanel(hasList: !model.listSections.isEmpty)), isOn: settings, showsText: layout == .phoneUpright),
        ]
        // The Mac has none in the design.
        if layout != .mac {
            let fit = model.picture.general.fit
            list.insert(
                Action(
                    icon: "aspectratio", text: text("picture.fit.\(fit.rawValue)"), identifier: "playerFit",
                    run: .now { page.cycleFit(model, locale: locale) }),
                at: 2)
        }
        if model.hasList {
            // Stays when nothing follows, so that the others keep their places.
            list.insert(
                Action(
                    icon: "forward.end.fill", text: model.nextTitle(locale), identifier: "playerNext",
                    run: .now { model.next() }, isEnabled: model.queue?.hasNext == true),
                at: 1)
        }
        return list
    }

    private var actions: some View {
        // A folder's list arrives after the file has started.
        rows.animation(.easeInOut(duration: 0.25), value: model.hasList)
    }

    @ViewBuilder private var rows: some View {
        switch layout {
        case .phoneUpright:
            HStack(spacing: 0) {
                ForEach(actionList, id: \.identifier) { action in
                    button(action, corner: 17) {
                        VStack(spacing: 3) {
                            Image(systemName: action.icon).font(.system(size: 21)).frame(height: 24)
                            Text(verbatim: action.text).playerFont(11.5, weight: .medium)
                                .lineLimit(2).multilineTextAlignment(.center)
                                .minimumScaleFactor(0.8)
                        }
                        .padding(.horizontal, 2)
                        .frame(maxWidth: .infinity, minHeight: UprightMetrics.buttonHeight)
                    }
                }
            }
        case .mac:
            HStack(spacing: 4) {
                PlayerPlayButton(model: model, page: page, locale: locale, size: 20, diameter: 44)
                PlayerIconButton(
                    icon: "gobackward.10", label: L10n.string("player.rewind10", locale: locale),
                    identifier: "playerRewind10", size: 20
                ) { skip(-10_000) }
                PlayerIconButton(
                    icon: "goforward.30", label: L10n.string("forward30", locale: locale, table: "Player"),
                    identifier: "playerForward30", size: 20
                ) { skip(30_000) }
                PlayerVolumeControl(model: model, locale: locale)
                Spacer(minLength: 8)
                ViewThatFits(in: .horizontal) {
                    row(words: true)
                    row(words: false)
                }
                #if os(macOS)
                PlayerIconButton(
                    icon: "arrow.up.left.and.arrow.down.right",
                    label: L10n.string("fullscreen", locale: locale, table: "Player"),
                    identifier: "playerFullscreen", size: 18
                ) { NSApp.keyWindow?.toggleFullScreen(nil) }
                #endif
            }
            .padding(.horizontal, -10)
        case .phoneSideways, .pad:
            HStack {
                // Without room for the words, the symbols alone.
                ViewThatFits(in: .horizontal) {
                    row(words: true)
                    row(words: false)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, layout == .pad ? -12 : 0)
        }
    }

    @ViewBuilder private func row(words: Bool) -> some View {
        let content = HStack(spacing: 4) {
            ForEach(actionList, id: \.identifier) { wide($0, words: words) }
        }
        if layout == .phoneSideways {
            content.veloxGlassPill()
        } else {
            content
        }
    }

    private func wide(_ action: Action, words: Bool = true) -> some View {
        button(action) {
            HStack(spacing: 7) {
                Image(systemName: action.icon).font(.system(size: 18))
                if words, action.showsText {
                    Text(verbatim: action.text).playerFont(14, weight: .medium).lineLimit(1).fixedSize()
                }
            }
            .padding(.horizontal, 12)
            .frame(minWidth: 44, minHeight: 44)
        }
    }

    /// Lit and touched within a capsule, or a rectangle with `corner`.
    private func button<Label: View>(
        _ action: Action, corner: Double? = nil, @ViewBuilder label: () -> Label
    ) -> some View {
        let shape = corner.map { AnyShape(RoundedRectangle(cornerRadius: $0, style: .continuous)) }
            ?? AnyShape(Capsule())
        return Button {
            switch action.run {
            case .open(let kind): page.open(kind)
            case .now(let perform):
                perform()
                page.show()
            }
        } label: {
            label()
                .foregroundStyle(.white.opacity(action.isEnabled ? 1 : 0.35))
                .playerLift(layout != .phoneSideways)
                .background(action.isOn ? Color.white.opacity(0.17) : .clear, in: shape)
                .contentShape(shape)
        }
        .buttonStyle(PlayerPressStyle())
        .disabled(!action.isEnabled)
        .accessibilityLabel(Text(verbatim: action.text))
        .accessibilityAddTraits(action.isOn ? .isSelected : [])
        .accessibilityIdentifier(action.identifier)
    }
}

/// Mute and the volume slider of the Mac's bottom row.
struct PlayerVolumeControl: View {
    let model: PlayerModel
    let locale: Locale

    var body: some View {
        let shown = model.isMuted ? 0 : min(model.volume, 100)
        HStack(spacing: 2) {
            PlayerIconButton(
                icon: model.isMuted || model.volume == 0 ? "speaker.slash.fill" : "speaker.wave.2.fill",
                label: L10n.string(model.isMuted ? "unmute" : "mute", locale: locale, table: "Player"),
                identifier: "playerMute", size: 17
            ) { model.setMuted(!model.isMuted) }
            PlayerTrackSlider(
                value: shown / 100, label: L10n.string("volume", locale: locale, table: "Player"),
                valueText: "\(Int(shown.rounded()))%", step: 0.05
            ) { share in
                if model.isMuted { model.setMuted(false) }
                model.setVolume(share * 100)
            }
            .frame(width: 90)
            .playerLift()
            .accessibilityIdentifier("playerVolume")
        }
    }
}

/// A thin slider from 0 to 1 on a dark background.
struct PlayerTrackSlider: View {
    let value: Double
    let label: String
    let valueText: String
    let step: Double
    /// Where the colour starts from: the left end, or a middle value.
    var origin = 0.0
    /// How far a finger goes before the value follows; more leaves a swipe up
    /// or down to the list the slider is in.
    var minimumDrag = 0.0
    let change: (Double) -> Void

    var body: some View {
        GeometryReader { geometry in
            let length = max(geometry.size.width - 16, 1)
            ZStack(alignment: .leading) {
                Capsule().fill(.white.opacity(0.2)).frame(height: 5)
                Capsule().fill(VeloxPalette.dark.lamp)
                    .frame(width: origin == 0 ? 8 + length * value : length * abs(value - origin), height: 5)
                    .offset(x: origin == 0 ? 0 : 8 + length * min(value, origin))
                Circle().fill(.white).frame(width: 16, height: 16)
                    .shadow(color: .black.opacity(0.4), radius: 3, y: 1)
                    .offset(x: length * value)
            }
            .frame(maxHeight: .infinity)
            .contentShape(Rectangle())
            .gesture(DragGesture(minimumDistance: minimumDrag).onChanged { drag in
                // In a list, a swipe up or down is the list's.
                let across = abs(drag.translation.width) >= abs(drag.translation.height)
                guard minimumDrag == 0 || across else { return }
                change(min(max((drag.location.x - 8) / length, 0), 1))
            })
        }
        .frame(height: 44)
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityElement()
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityValue(Text(verbatim: valueText))
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: change(min(value + step, 1))
            case .decrement: change(max(value - step, 0))
            @unknown default: break
            }
        }
    }
}
