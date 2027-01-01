import SwiftUI
import VeloxPlayer

/// The A-B loop on the progress bar: the stretch between the points and a tag
/// on each. It takes no touches, so dragging works as without it.
struct PlayerLoopMarks: View {
    /// Where the points are, from the left edge; `b` may be unset.
    let a: Double
    let b: Double?
    let barWidth: Double
    let height: Double
    /// How thick the bar is now.
    let thickness: Double

    private static let green = Color(hex: 0x8FD6A5)
    private static let tagHeight = 17.0

    var body: some View {
        let centres = LoopTags.centres(a: a, b: b, barWidth: barWidth)
        let middle = height / 2
        ZStack(alignment: .topLeading) {
            if let b, b > a {
                let shape = RoundedRectangle(cornerRadius: 4)
                shape.fill(Self.green.opacity(0.3))
                    .overlay(shape.strokeBorder(Self.green.opacity(0.65), lineWidth: 1))
                    .frame(width: b - a, height: thickness + 10)
                    .offset(x: a, y: middle - thickness / 2 - 5)
            }
            tag("A", centre: centres.a, point: a, middle: middle)
            if let b, let centre = centres.b {
                tag("B", centre: centre, point: b, middle: middle)
            }
        }
        .frame(width: barWidth, height: height, alignment: .topLeading)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    @ViewBuilder private func tag(_ name: String, centre: Double, point: Double, middle: Double) -> some View {
        // The stem reaches the bar at the point, also when the tag made room.
        let stem = min(max(point, centre - 7), centre + 7)
        let top = middle - 12 - Self.tagHeight
        Self.green
            .frame(width: 2, height: 12)
            .offset(x: stem - 1, y: middle - 13)
        Text(verbatim: name)
            .font(.system(size: 11, weight: .bold))
            .foregroundStyle(Color(hex: 0x0B2013))
            .frame(width: LoopTags.width, height: Self.tagHeight)
            .background(Self.green, in: RoundedRectangle(cornerRadius: 6))
            .offset(x: centre - LoopTags.width / 2, y: top)
    }
}
