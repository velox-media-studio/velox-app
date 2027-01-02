import SwiftUI
import VeloxPlayer

/// The space the whole player page measures in.
let playerSpace = "player"

/// A drag on the progress bar, a sideways swipe or a pointer resting on the bar.
/// The model holds the place; this holds what only the page draws.
@MainActor
@Observable
final class PlayerScrubState {
    enum Source { case bar, swipe, hover }

    /// The small picture after the finger lifted: on its way to filling the
    /// picture's place, or fading where it is.
    struct Landing: Identifiable {
        let id: Int
        let image: CGImage
        let from: CGRect
        let fills: Bool
    }

    /// What the drag had on screen at one moment.
    private struct Seen {
        let fraction: Double
        let snapped: Bool
        let level: Int
        let frame: PreviewFrame<CGImage>?
    }

    private(set) var source: Source?
    private(set) var originMs: UInt64 = 0
    /// Where a resting pointer is, from 0 to 1.
    private(set) var hoverFraction = 0.0
    private(set) var snapped = false
    private(set) var level = 0
    private(set) var finger: CGPoint?
    /// The progress bar in the player's space.
    var bar = CGRect.zero
    var landing: Landing?
    /// Where the small picture was last drawn, and on which side of the finger.
    @ObservationIgnored var pictureFrame = CGRect.zero
    @ObservationIgnored var side = 0
    @ObservationIgnored private var drag: ScrubDrag?
    @ObservationIgnored private var fraction = 0.0
    @ObservationIgnored private var requested: UInt64?
    @ObservationIgnored private var scrolled = 0.0
    @ObservationIgnored private var scrollStop: Task<Void, Never>?
    @ObservationIgnored private var landings = 0
    @ObservationIgnored private var lift = LiftFilter<Seen>()
    /// The length of the track, or the width swiped over.
    @ObservationIgnored private var span = 0.0

    /// A finger or the trackpad is moving the place.
    var active: Bool { source == .bar || source == .swipe }

    /// `x` along a track `length` long, `lift` points above its middle.
    func barMoved(x: Double, lift: Double, length: Double, finger: CGPoint?, model: PlayerModel) {
        guard let duration = model.durationMs, duration > 0 else { return }
        if source != .bar {
            begin(.bar, model: model)
            drag = ScrubDrag(origin: Double(originMs) / Double(duration))
        }
        note(x: x, y: lift, model: model)
        span = length
        drag?.move(x: x, lift: lift, length: length)
        guard let drag else { return }
        self.finger = finger
        level = drag.level
        move(to: drag.fraction, snapped: drag.snapped, model: model)
    }

    /// The picture's gesture says where it would go, `offsetMs` from its start.
    func swipeMoved(targetMs: UInt64, offsetMs: Int64, width: Double, model: PlayerModel) {
        guard let duration = model.durationMs, duration > 0 else { return }
        let origin = UInt64(max(Int64(clamping: targetMs) - offsetMs, 0))
        if source != .swipe { begin(.swipe, model: model) }
        originMs = origin
        // The gesture's own scale, back to points, for the sticking.
        let points = Double(offsetMs) / min(Double(duration) * 0.4, 600_000) * width
        swipe(dx: points, width: width, duration: duration, model: model)
    }

    /// A trackpad has no lift to wait for: resting this long ends it.
    func scrolled(dx: Double, width: Double, model: PlayerModel) {
        guard let duration = model.durationMs, duration > 0 else { return }
        if source != .swipe { begin(.swipe, model: model) }
        scrolled += dx
        swipe(dx: scrolled, width: width, duration: duration, model: model)
        scrollStop?.cancel()
        scrollStop = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(600))
            guard !Task.isCancelled else { return }
            self?.released(model: model)
        }
    }

    /// A pointer over the bar with no button down; nil once it has left.
    func hovered(_ fraction: Double?, model: PlayerModel) {
        guard !active else { return }
        guard let fraction, let duration = model.durationMs, duration > 0 else {
            if source == .hover { finish(model: model) }
            return
        }
        if source != .hover { begin(.hover, model: model) }
        hoverFraction = fraction
        request(UInt64(fraction * Double(duration)), model: model)
    }

    func released(model: PlayerModel) {
        guard active else { return }
        // A trackpad has no finger to lift.
        let slipped = scrolled == 0 ? lift.lifted(at: Self.now) : nil
        let seen = slipped ?? current(model)
        if seen.snapped {
            model.scrubCancelled()
        } else if let duration = model.durationMs {
            let msPerPoint = source == .swipe
                ? SwipeSeek.msPerPoint(width: span, durationMs: duration)
                : span > 0 ? Double(duration) / span * ScrubDrag.speed(level: seen.level) : 0
            let fills = model.scrubEnded(
                at: seen.fraction, pictureMs: seen.frame?.timeMs, originMs: originMs, msPerPoint: msPerPoint)
            if let image = seen.frame?.image, fills ? model.awaitingSeekPicture : !pictureFrame.isEmpty {
                landings += 1
                landing = Landing(id: landings, image: image, from: pictureFrame, fills: fills)
            }
        } else {
            model.scrubCancelled()
        }
        finish(model: model)
    }

    private static var now: Double { ProcessInfo.processInfo.systemUptime }

    private func current(_ model: PlayerModel) -> Seen {
        Seen(fraction: fraction, snapped: snapped, level: level, frame: model.preview.frame)
    }

    private func note(x: Double, y: Double, model: PlayerModel) {
        lift.moved(at: Self.now, x: x, y: y, before: current(model))
    }

    /// The film's own picture is up, or will not come: the small one goes,
    /// however far it has grown.
    func fadeLanding() {
        withAnimation(.linear(duration: PlayerLandingPicture.fade)) { landing = nil }
    }

    /// The system took the gesture or the bar went away: nothing is sought.
    func cancelled(model: PlayerModel) {
        guard active else { return }
        model.scrubCancelled()
        finish(model: model)
    }

    private func begin(_ source: Source, model: PlayerModel) {
        // From resting to pressing keeps the picture that is up.
        if self.source == nil { model.previewBegan() }
        self.source = source
        // A pointer that only rests leaves the picture that is growing.
        if source != .hover { landing = nil }
        originMs = model.position.positionMs
        requested = nil
        scrolled = 0
        lift = LiftFilter()
        span = 0
        snapped = false
        level = 0
        side = 0
        finger = nil
        pictureFrame = .zero
    }

    private func swipe(dx: Double, width: Double, duration: UInt64, model: PlayerModel) {
        note(x: dx, y: 0, model: model)
        span = width
        let place = SwipeSeek.target(dx: dx, width: width, positionMs: originMs, durationMs: duration)
        move(to: Double(place.targetMs) / Double(duration), snapped: place.snapped, model: model)
    }

    private func move(to fraction: Double, snapped: Bool, model: PlayerModel) {
        self.fraction = fraction
        self.snapped = snapped
        model.scrubMoved(to: fraction)
        request(model.position.shownMs, model: model)
    }

    private func request(_ milliseconds: UInt64, model: PlayerModel) {
        guard milliseconds != requested else { return }
        requested = milliseconds
        model.previewMoved(to: milliseconds)
    }

    private func finish(model: PlayerModel) {
        source = nil
        drag = nil
        finger = nil
        scrollStop?.cancel()
        model.previewEnded()
    }
}

extension PlayerModel {
    /// A picture of the whole frame, without the bars cut from the film. The
    /// player hands out whole frames.
    fileprivate func cut(_ image: CGImage) -> CGImage {
        guard picture.general.cropBars, case .found(let bars) = bars else { return image }
        return image.cropping(to: bars.crop(width: image.width, height: image.height)) ?? image
    }
}

/// A picture of the film in a box, turned as the viewer turned the picture.
private struct PlayerFramePicture: View {
    let image: CGImage
    let rotation: Int
    let size: CGSize
    var stretched = false

    var body: some View {
        let fitted = PreviewPlacement.fitted(
            width: Double(image.width), height: Double(image.height), rotation: rotation,
            boxWidth: size.width, boxHeight: size.height, stretched: stretched)
        ZStack {
            Color.black
            Image(decorative: image, scale: 1)
                .resizable()
                .frame(width: fitted.width, height: fitted.height)
                .rotationEffect(.degrees(Double(rotation)))
        }
        .frame(width: size.width, height: size.height)
    }
}

/// The small picture, the time and the chapter of the place being looked at.
struct PlayerScrubPreview: View {
    let model: PlayerModel
    let scrub: PlayerScrubState
    let kind: PlayerLayoutKind
    let size: CGSize
    /// Where the film is drawn; a swipe stands in the middle of it.
    let pictureRect: CGRect
    let locale: Locale

    private var device: PreviewPlacement.Device {
        switch kind {
        case .pad: .pad
        case .mac: .desk
        case .phoneSideways, .phoneUpright: .phone
        }
    }

    var body: some View {
        // A drag the model let go of, as when the film changes, shows nothing.
        if let source = scrub.source, source == .hover || model.position.isScrubbing,
           let duration = model.durationMs, duration > 0 {
            if source == .swipe {
                block(at: model.position.shownMs, duration: duration, swiping: true)
                    .position(x: pictureRect.midX, y: pictureRect.midY)
            } else {
                overBar(source: source, duration: duration)
            }
        }
    }

    private func overBar(source: PlayerScrubState.Source, duration: UInt64) -> some View {
        let milliseconds = source == .hover
            ? UInt64(scrub.hoverFraction * Double(duration)) : model.position.shownMs
        let place = PreviewPlacement.place(
            PreviewPlacement.Input(
                device: device, upright: kind == .phoneUpright, width: size.width, height: size.height,
                // The track ends short of the bar, by the knob's room.
                barMinX: scrub.bar.minX + 6, barWidth: max(scrub.bar.width - 12, 0),
                barBottom: scrub.bar.midY + 2, fraction: Double(milliseconds) / Double(duration),
                finger: source == .bar ? scrub.finger.map { .init(x: $0.x, y: $0.y) } : nil,
                hasMarks: model.loopStartMs != nil, captionHeight: scrub.level > 0 ? 40 : 24,
                hasPicture: model.preview.picture != nil),
            previous: scrub.side)
        scrub.side = place.side
        let width = device.pictureWidth
        return block(at: milliseconds, duration: duration, swiping: false)
            .frame(width: width, height: max(place.bottom, 0), alignment: .bottom)
            .offset(x: place.centerX - width / 2)
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .animation(.easeOut(duration: 0.18), value: place.side)
    }

    private func block(at milliseconds: UInt64, duration: UInt64, swiping: Bool) -> some View {
        let width = device.pictureWidth
        return VStack(spacing: 6) {
            if let image = model.preview.picture {
                PlayerFramePicture(
                    image: model.cut(image), rotation: model.picture.shape.rotation,
                    size: CGSize(width: width, height: device.pictureHeight))
                    .clipShape(RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(.white.opacity(0.8), lineWidth: 1.5))
                    .shadow(color: .black.opacity(0.6), radius: 20, y: 14)
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(playerSpace)) } action: {
                        scrub.pictureFrame = $0
                    }
            }
            caption(at: milliseconds, swiping: swiping)
        }
        .frame(width: width)
        .allowsHitTesting(false)
    }

    private func caption(at milliseconds: UInt64, swiping: Bool) -> some View {
        let dragging = scrub.active
        let note = Color(hex: 0xFFD9A0)
        var line = Text(verbatim: VeloxFormat.clock(milliseconds: milliseconds))
            .font(.system(size: swiping ? 22 : 14, weight: .bold))
        if dragging, scrub.snapped {
            line = Text("\(line)  \(Text(verbatim: text("scrub.original")))")
        } else if swiping {
            let offset = Int64(clamping: milliseconds) - Int64(clamping: scrub.originMs)
            let change = (offset < 0 ? "−" : "+") + VeloxFormat.clock(milliseconds: offset.magnitude)
            line = Text("\(line)  \(Text(verbatim: change).font(.system(size: 15)).foregroundStyle(note))")
        } else if let index = ChapterMarks.index(at: milliseconds, starts: model.chapters.map(\.startMs)),
                  !model.preview.unavailable {
            let title = ChapterMarks.title(
                number: index + 1, name: model.chapters[index].title,
                template: L10n.string("chapter", locale: locale, table: "Player"))
            line = Text("\(line)  \(Text(verbatim: title))")
        }
        let speed = dragging ? ["", "1/2", "1/4", "1/10"][scrub.level] : ""
        return VStack(spacing: 0) {
            line
                .font(.system(size: 14))
                .lineLimit(1)
                .accessibilityIdentifier("playerBubble")
            if !speed.isEmpty {
                Text(verbatim: String(format: text("scrub.speed"), speed))
                    .font(.system(size: 12))
                    .foregroundStyle(note)
                    .accessibilityIdentifier("playerScrubSpeed")
            }
        }
        .monospacedDigit()
        .foregroundStyle(.white)
        .padding(.horizontal, 10)
        .padding(.vertical, 2)
        .background(.black.opacity(0.65), in: RoundedRectangle(cornerRadius: 12))
        .fixedSize()
    }

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }
}

/// After the finger lifts. When playback starts at the small picture's frame it
/// grows over the film and stays until the film's own is up; otherwise it fades
/// where it was.
struct PlayerLandingPicture: View {
    let model: PlayerModel
    let scrub: PlayerScrubState
    let landing: PlayerScrubState.Landing
    let rect: CGRect
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var grown = false
    @State private var faded = false

    static let fade = 0.15

    var body: some View {
        let still = landing.fills && (reduceMotion || landing.from.isEmpty)
        let full = landing.fills && (grown || still)
        let shown = full ? rect : landing.from
        PlayerFramePicture(
            image: model.cut(landing.image), rotation: model.picture.shape.rotation, size: shown.size,
            stretched: landing.fills && model.picture.general.fit == .stretch)
            .clipShape(RoundedRectangle(cornerRadius: full ? 0 : 14))
            .position(x: shown.midX, y: shown.midY)
            .opacity(faded ? 0 : 1)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
            .onAppear {
                guard landing.fills else {
                    withAnimation(.linear(duration: Self.fade)) { faded = true }
                    return
                }
                guard !still else { return }
                withAnimation(.timingCurve(0.3, 0, 0.2, 1, duration: 0.25)) { grown = true }
            }
            // In case no state ever says the seek is done.
            .task {
                if !landing.fills {
                    try? await Task.sleep(for: .seconds(Self.fade))
                    if !Task.isCancelled { scrub.landing = nil }
                    return
                }
                try? await Task.sleep(for: .seconds(3))
                while !Task.isCancelled, model.seeking || model.isWaitingForData {
                    try? await Task.sleep(for: .milliseconds(500))
                }
                if !Task.isCancelled { scrub.fadeLanding() }
            }
    }
}
