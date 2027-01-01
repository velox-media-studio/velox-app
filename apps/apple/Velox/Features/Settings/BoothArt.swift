// The picture behind the first-run page: a projector, its beam and the rows of
// seats. Drawn as shapes, so that it is sharp at any size and screen scale.
import SwiftUI

struct BoothArt: View {
    /// Where the picture is kept when it is wider than the space, 0 to 1.
    var focus: CGFloat

    var body: some View {
        Canvas { context, size in
            let scale = max(size.width / 1600, size.height / 1000)
            context.translateBy(
                x: (size.width - 1600 * scale) * focus, y: (size.height - 1000 * scale) / 2)
            context.scaleBy(x: scale, y: scale)
            Self.draw(in: &context)
        }
        .accessibilityHidden(true)
    }

    private static func draw(in context: inout GraphicsContext) {
        fill(
            &context, Path(CGRect(x: 0, y: 0, width: 1600, height: 1000)),
            [stop(0x1B1314, 0), stop(0x0B0808, 1)], from: .zero, to: CGPoint(x: 0, y: 1000))
        fill(
            &context, polygon([(150, 226), (470, 292), (470, 640), (150, 722)]),
            [stop(0xFFF3D9, 0), stop(0xE2B779, 1)], from: CGPoint(x: 0, y: 226), to: CGPoint(x: 0, y: 722))

        var beam = context
        beam.opacity = 0.86
        fill(
            &beam, polygon([(1092, 136), (1102, 166), (470, 640), (470, 292)]),
            [stop(0xFFE9C4, 0, 0.12), stop(0xFFE0AE, 0.7, 0.42), stop(0xFFF1D6, 1, 0.98)],
            from: CGPoint(x: 470, y: 136), to: CGPoint(x: 1027.8, y: -248.8))

        context.fill(
            circle(1097, 151, 120),
            with: .radialGradient(
                Gradient(stops: [stop(0xFFF8E8, 0), stop(0xFFE2AD, 0.2, 0.9), stop(0xFFD08A, 1, 0)]),
                center: CGPoint(x: 1097, y: 151), startRadius: 0, endRadius: 120))
        context.fill(
            Path(roundedRect: CGRect(x: 1076, y: 130, width: 42, height: 42), cornerRadius: 4),
            with: .color(Color(hex: 0xFFF6E2)))

        // Dust in the beam, scattered the same way every time.
        var random = Scatter(seed: 44)
        for _ in 0..<70 {
            let along = random.next()
            let x = (1097 - along * 620).rounded()
            let y = (151 + along * 316 + (random.next() - 0.5) * 2 * along * 165).rounded()
            let radius = 1 + random.next() * 2.4
            let opacity = 0.2 + random.next() * 0.6
            context.fill(circle(x, y, radius), with: .color(Color(hex: 0xFFF3D6).opacity(opacity)))
        }

        for (row, color) in [0x33201F, 0x251716, 0x160E0E].enumerated() {
            for seat in 0..<18 {
                let rect = CGRect(x: seat * 98 - 50 + (row % 2) * 49, y: 748 + row * 80, width: 86, height: 150)
                context.fill(
                    Path(roundedRect: rect, cornerRadius: 28, style: .circular),
                    with: .color(Color(hex: UInt32(color))))
            }
        }
        let head = Color(hex: 0x0D0808)
        context.fill(circle(792, 742, 30), with: .color(head))
        context.fill(Path(ellipseIn: CGRect(x: 730, y: 766, width: 124, height: 80)), with: .color(head))
    }

    private static func stop(_ hex: UInt32, _ location: CGFloat, _ opacity: Double = 1) -> Gradient.Stop {
        Gradient.Stop(color: Color(hex: hex).opacity(opacity), location: location)
    }

    private static func fill(
        _ context: inout GraphicsContext, _ path: Path, _ stops: [Gradient.Stop], from: CGPoint, to: CGPoint
    ) {
        context.fill(path, with: .linearGradient(Gradient(stops: stops), startPoint: from, endPoint: to))
    }

    private static func polygon(_ points: [(Int, Int)]) -> Path {
        Path { path in
            path.addLines(points.map { CGPoint(x: $0.0, y: $0.1) })
            path.closeSubpath()
        }
    }

    private static func circle(_ x: Double, _ y: Double, _ radius: Double) -> Path {
        Path(ellipseIn: CGRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2))
    }

    /// A small repeatable random number generator, 0 up to 1.
    private struct Scatter {
        var seed: UInt32

        mutating func next() -> Double {
            seed &+= 0x6D2B_79F5
            var t = (seed ^ (seed >> 15)) &* (1 | seed)
            t = (t &+ ((t ^ (t >> 7)) &* (61 | t))) ^ t
            return Double(t ^ (t >> 14)) / 4_294_967_296
        }
    }
}
