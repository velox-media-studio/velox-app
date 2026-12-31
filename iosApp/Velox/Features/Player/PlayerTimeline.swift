import SwiftUI
import VeloxPlayer

/// The progress bar and the two times under it. It alone reads the position, so
/// the updates during playback draw nothing else.
///
/// It is not a system slider: when something takes the drag away from one, it
/// never reports the end, and the time stays where it was left.
struct PlayerTimeline: View {
    let model: PlayerModel
    let page: PlayerPageState
    let locale: Locale
    /// Brings the times in from the ends of the view.
    var timeInset = 0.0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// True while a finger is on the bar. SwiftUI puts it back however the
    /// gesture stops, also when it reports no end.
    @GestureState private var isTouching = false
    @State private var hoverX: Double?

    /// Room at either end for the knob.
    private let inset = 6.0
    private let bubbleWidth = 220.0

    var body: some View {
        let _ = PlayerDrawCount.note("timeline")
        let duration = model.durationMs ?? 0
        let shown = model.position.shownMs
        VStack(spacing: 0) {
            bar(duration: duration, shown: shown)
            HStack {
                time(VeloxFormat.clock(milliseconds: shown), identifier: "playerCurrentTime")
                Spacer()
                time(
                    "-" + VeloxFormat.clock(milliseconds: duration > shown ? duration - shown : 0),
                    identifier: "playerDuration")
            }
            .padding(.top, -10)
            .padding(.horizontal, timeInset)
        }
        // Time runs from left to right in every language.
        .environment(\.layoutDirection, .leftToRight)
    }

    private func time(_ text: String, identifier: String) -> some View {
        Text(verbatim: text)
            .playerFont(13)
            .monospacedDigit()
            .foregroundStyle(Color(hex: 0xDEDBD4))
            .accessibilityIdentifier(identifier)
    }

    private func bar(duration: UInt64, shown: UInt64) -> some View {
        let isDragging = model.position.isScrubbing
        let starts = model.chapters.map(\.startMs)
        let played = share(shown, of: duration)
        let buffered = share(model.position.bufferedMs ?? 0, of: duration)
        let loopStart = duration > 0 ? model.loopStartMs : nil
        let loopEnd = duration > 0 ? model.loopEndMs : nil
        return GeometryReader { geometry in
            let width = geometry.size.width
            let length = max(width - inset * 2, 0)
            let thick = isDragging || hoverX != nil
            let pointed: UInt64? = isDragging ? shown : hoverX.map { x in
                UInt64(Scrub.fraction(atX: x, width: width, inset: inset) * Double(duration))
            }
            ZStack(alignment: .leading) {
                ZStack(alignment: .leading) {
                    Color.white.opacity(0.2)
                    Color.white.opacity(0.26).frame(width: length * buffered)
                    LinearGradient(
                        colors: [VeloxPalette.dark.lamp.opacity(0.45), VeloxPalette.dark.lamp],
                        startPoint: .leading, endPoint: .trailing)
                        .frame(width: length * played)
                    if let pointed, let span = ChapterMarks.span(at: pointed, starts: starts, durationMs: duration) {
                        Color.white.opacity(0.22)
                            .frame(width: length * (span.upperBound - span.lowerBound))
                            .offset(x: length * span.lowerBound)
                    }
                }
                .frame(width: length, height: thick ? 9 : 4)
                .clipShape(Capsule())
                .mask(ChapterGaps(shares: ChapterMarks.gaps(starts: starts, durationMs: duration))
                    .fill(style: FillStyle(eoFill: true)))
                .offset(x: inset)
                if let loopStart {
                    PlayerLoopMarks(
                        a: inset + length * share(loopStart, of: duration),
                        b: loopEnd.map { inset + length * share($0, of: duration) },
                        barWidth: width, height: geometry.size.height, thickness: thick ? 9 : 4)
                }
                Circle()
                    .fill(Color(hex: 0xFFF4DF))
                    .frame(width: 12, height: 12)
                    .background(Circle().fill(VeloxPalette.dark.lamp.opacity(0.2)).padding(-5))
                    .shadow(color: VeloxPalette.dark.lamp.opacity(0.6), radius: 9)
                    .scaleEffect(isDragging ? 1.6 : hoverX != nil ? 1.25 : 1)
                    .offset(x: inset + length * played - 6)
                    .opacity(duration > 0 ? 1 : 0)
            }
            .frame(width: width, height: geometry.size.height, alignment: .leading)
            .animation(reduceMotion ? nil : .spring(response: 0.25, dampingFraction: 0.65), value: thick)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($isTouching) { _, touching, _ in touching = true }
                    .onChanged { drag in
                        model.scrubMoved(to: Scrub.fraction(atX: drag.location.x, width: width, inset: inset))
                    }
                    .onEnded { drag in
                        model.scrubEnded(at: Scrub.fraction(atX: drag.location.x, width: width, inset: inset))
                        page.show()
                    }
            )
            .onContinuousHover { phase in
                if case .active(let location) = phase, duration > 0 { hoverX = location.x } else { hoverX = nil }
            }
            .overlay(alignment: .bottomLeading) {
                if let pointed {
                    bubble(at: pointed, starts: starts)
                        .frame(width: bubbleWidth)
                        .offset(x: ChapterMarks.bubbleCenter(
                            x: inset + length * share(pointed, of: duration),
                            barWidth: width, bubbleWidth: bubbleWidth) - bubbleWidth / 2,
                            // Above the tags of a loop.
                            y: loopStart == nil ? -34 : -54)
                        .allowsHitTesting(false)
                }
            }
        }
        .frame(height: 44)
        .disabled(duration == 0)
        .onChange(of: isTouching) { _, touching in
            if !touching { model.scrubCancelled() }
            page.show()
        }
        .onDisappear { model.scrubCancelled() }
        .accessibilityElement()
        .accessibilityLabel(Text(verbatim: L10n.string("player.progress", locale: locale)))
        .accessibilityValue(Text(verbatim: spokenValue(shown: shown, duration: duration)))
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: model.skip(by: 10_000)
            case .decrement: model.skip(by: -10_000)
            @unknown default: break
            }
            page.show()
        }
        .accessibilityIdentifier("playerProgress")
    }

    private func spokenValue(shown: UInt64, duration: UInt64) -> String {
        var value = String(
            format: L10n.template("player.progressValue", locale: locale),
            VeloxFormat.clock(milliseconds: shown), VeloxFormat.clock(milliseconds: duration))
        if let start = model.loopStartMs, let end = model.loopEndMs {
            let range = String(
                format: L10n.string("loop.range", locale: locale, table: "Player"),
                VeloxFormat.clock(milliseconds: start), VeloxFormat.clock(milliseconds: end))
            value += ", " + range
        }
        return value
    }

    private func bubble(at milliseconds: UInt64, starts: [UInt64]) -> some View {
        var text = Text(verbatim: VeloxFormat.clock(milliseconds: milliseconds)).bold()
        if let index = ChapterMarks.index(at: milliseconds, starts: starts) {
            let title = ChapterMarks.title(
                number: index + 1, name: model.chapters[index].title,
                template: L10n.string("chapter", locale: locale, table: "Player"))
            text = Text("\(text)  \(Text(verbatim: title))")
        }
        return text
            .playerFont(14)
            .monospacedDigit()
            .lineLimit(1)
            .foregroundStyle(.white)
            .shadow(color: .black, radius: 2, y: 1)
            .accessibilityIdentifier("playerBubble")
    }

    private func share(_ milliseconds: UInt64, of duration: UInt64) -> Double {
        duration == 0 ? 0 : min(Double(milliseconds) / Double(duration), 1)
    }
}

/// Everything but a narrow slit at each chapter's start.
private nonisolated struct ChapterGaps: Shape {
    let shares: [Double]

    func path(in rect: CGRect) -> Path {
        var path = Path(rect.insetBy(dx: 0, dy: -1))
        for share in shares {
            path.addRect(CGRect(
                x: rect.minX + rect.width * share - 1.5, y: rect.minY - 1, width: 3, height: rect.height + 2))
        }
        return path
    }
}
