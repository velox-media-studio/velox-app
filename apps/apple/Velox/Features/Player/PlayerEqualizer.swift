import SwiftUI
import VeloxPlayer
#if os(iOS)
import UIKit
#endif

/// The ten points of the equalizer on their curve. A finger anywhere on it
/// holds the nearest point and takes along the ones it passes over.
struct PlayerEqualizer: View {
    let gains: [Double]
    let locale: Locale
    let change: ([Double]) -> Void

    /// The band the finger was at last.
    @State private var last: Int?
    /// Grows each time a point comes to zero, for the tap under the finger.
    @State private var snaps = 0
    @State private var size = CGSize.zero

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        VStack(spacing: 0) {
            curve
                .frame(height: 128)
                .onGeometryChange(for: CGSize.self) { $0.size } action: { size = $0 }
                .overlay { bands }
                .modifier(EqualizerTouch(moved: moved, ended: { last = nil }))
                .padding(.horizontal, 12)
                .padding(.top, 2)
            HStack(spacing: 0) {
                ForEach(SoundRules.bands, id: \.self) { band in
                    Text(verbatim: SoundRules.shortName(ofBand: band))
                        .font(.system(size: 11))
                        .foregroundStyle(VeloxPalette.dark.dimText)
                        .frame(maxWidth: .infinity)
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 10)
            .accessibilityHidden(true)
        }
        .environment(\.layoutDirection, .leftToRight)
        .sensoryFeedback(.impact(weight: .light), trigger: snaps)
    }

    private var curve: some View {
        let gains = gains
        return Canvas { context, size in
            let points = gains.indices.map { index in
                CGPoint(
                    x: SoundRules.share(ofBand: index) * size.width,
                    y: SoundRules.share(ofGain: gains[index]) * size.height)
            }
            guard let first = points.first, let end = points.last else { return }
            context.fill(
                Path(CGRect(x: 0, y: size.height / 2 - 0.5, width: size.width, height: 1)),
                with: .color(.white.opacity(0.12)))
            var line = Path()
            line.move(to: CGPoint(x: 0, y: first.y))
            line.addLine(to: first)
            let reach = size.width * 14 / 320
            for (from, to) in zip(points, points.dropFirst()) {
                line.addCurve(
                    to: to, control1: CGPoint(x: from.x + reach, y: from.y),
                    control2: CGPoint(x: to.x - reach, y: to.y))
            }
            line.addLine(to: CGPoint(x: size.width, y: end.y))
            var area = line
            area.addLine(to: CGPoint(x: size.width, y: size.height))
            area.addLine(to: CGPoint(x: 0, y: size.height))
            area.closeSubpath()
            context.fill(area, with: .color(Color(hex: 0xFFD9A0).opacity(0.13)))
            context.stroke(line, with: .color(VeloxPalette.dark.lamp), lineWidth: 2.5)
            context.addFilter(.shadow(color: Color(hex: 0xFFD9A0).opacity(0.6), radius: 5))
            for point in points {
                context.fill(
                    Path(ellipseIn: CGRect(x: point.x - 5.5, y: point.y - 5.5, width: 11, height: 11)),
                    with: .color(Color(hex: 0xFFF4DF)))
            }
        }
    }

    /// One element per point for VoiceOver.
    private var bands: some View {
        HStack(spacing: 0) {
            ForEach(Array(SoundRules.bands.enumerated()), id: \.element) { index, band in
                Color.clear
                    .accessibilityElement()
                    .accessibilityLabel(Text(verbatim: String(format: text("eq.band"), String(band))))
                    .accessibilityValue(Text(verbatim: spoken(gains.indices.contains(index) ? gains[index] : 0)))
                    .accessibilityAdjustableAction { direction in
                        guard gains.indices.contains(index) else { return }
                        var wanted = gains
                        wanted[index] = SoundRules.stepped(wanted[index], up: direction == .increment)
                        change(wanted)
                    }
                    .accessibilityIdentifier("playerEqBand-\(band)")
            }
        }
    }

    private func spoken(_ gain: Double) -> String {
        let amount = abs(gain).formatted(.number.locale(locale))
        return gain == 0 ? text("eq.zero") : String(format: text(gain > 0 ? "eq.up" : "eq.down"), amount)
    }

    private func moved(to point: CGPoint) {
        guard size.width > 0, size.height > 0 else { return }
        let band = SoundRules.band(atShare: point.x / size.width)
        let gain = SoundRules.gain(atShare: point.y / size.height)
        let wanted = SoundRules.dragged(gains, from: last, to: band, gain: gain)
        last = band
        if gain == 0, gains.indices.contains(band), gains[band] != 0 { snaps += 1 }
        if wanted != gains { change(wanted) }
    }
}

/// Follows a finger from the moment it is down, so that a drag begun on the
/// curve does not scroll the panel.
private struct EqualizerTouch: ViewModifier {
    let moved: (CGPoint) -> Void
    let ended: () -> Void

    func body(content: Content) -> some View {
        #if os(iOS)
        content.contentShape(Rectangle()).gesture(EqualizerPress(moved: moved, ended: ended))
        #else
        content.contentShape(Rectangle()).gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { moved($0.location) }
                .onEnded { _ in ended() })
        #endif
    }
}

#if os(iOS)
/// A press with no delay: once it has begun, the list around cannot start to
/// scroll.
private struct EqualizerPress: UIGestureRecognizerRepresentable {
    let moved: (CGPoint) -> Void
    let ended: () -> Void

    func makeUIGestureRecognizer(context: Context) -> UILongPressGestureRecognizer {
        let press = UILongPressGestureRecognizer()
        press.minimumPressDuration = 0
        press.allowableMovement = .greatestFiniteMagnitude
        return press
    }

    func handleUIGestureRecognizerAction(_ press: UILongPressGestureRecognizer, context: Context) {
        switch press.state {
        case .began, .changed: moved(context.converter.localLocation)
        default: ended()
        }
    }
}
#endif
