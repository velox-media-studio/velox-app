import SwiftUI

/// The wall. Only the posters in `scroll.visibleRange` exist; the rest of the height is
/// empty space, so thousands of titles cost no more than a screenful.
struct LibraryWallView: View {
    let store: LibraryBrowseStore
    let layout: WallLayout
    let scroll: LibraryScrollModel
    let showsCaption: Bool
    let text: LibraryText
    let palette: VeloxPalette
    let namespace: Namespace.ID

    var body: some View {
        let total = store.total ?? 0
        Color.clear
            .frame(height: layout.height(for: total))
            .frame(maxWidth: .infinity)
            .overlay(alignment: .topLeading) {
                ZStack(alignment: .topLeading) {
                    ForEach(scroll.visibleRange.clamped(to: 0..<total), id: \.self) { slot in
                        let origin = layout.origin(of: slot)
                        cell(slot)
                            .frame(width: layout.width, height: layout.rowStride - layout.spacingY, alignment: .top)
                            .offset(x: origin.x, y: origin.y)
                    }
                }
            }
    }

    @ViewBuilder
    private func cell(_ slot: Int) -> some View {
        if let item = store.item(at: slot) {
            LibraryPosterCell(
                item: item, layout: layout, showsCaption: showsCaption, sort: store.query.sort,
                text: text, palette: palette, namespace: namespace
            )
            .equatable()
            .accessibilitySortPriority(Double(-slot))
        } else {
            PosterPlaceholder(palette: palette, width: layout.width)
                #if DEBUG && os(iOS)
                .background {
                    if PictureStress.isRunning { BlankMark() }
                }
                #endif
        }
    }
}

struct LibraryPosterCell: View, Equatable {
    let item: WallItem
    let layout: WallLayout
    let showsCaption: Bool
    let sort: WallSort
    let text: LibraryText
    let palette: VeloxPalette
    let namespace: Namespace.ID

    @ScaledMetric(relativeTo: .body) private var titleSize: CGFloat = 15
    @ScaledMetric(relativeTo: .footnote) private var yearSize: CGFloat = 13

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        MainActor.assumeIsolated {
            lhs.item == rhs.item
                && lhs.layout == rhs.layout
                && lhs.showsCaption == rhs.showsCaption
                && lhs.sort == rhs.sort
                && lhs.text.locale == rhs.text.locale
                && lhs.palette.isLight == rhs.palette.isLight
                && lhs.namespace == rhs.namespace
        }
    }

    var body: some View {
        NavigationLink(value: LibraryView.route(item.key)) {
            VStack(alignment: .leading, spacing: 0) {
                LibraryPosterFace(item: item, text: text, palette: palette, width: layout.width)
                    .veloxZoomSource(id: item.id, namespace: namespace)
                if showsCaption {
                    Text(verbatim: text.title(item.title, original: item.originalTitle))
                        .font(.system(size: titleSize, weight: .semibold))
                        .foregroundStyle(palette.text)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .padding(.top, 9)
                    Text(verbatim: text.caption(item, sort: sort))
                        .font(.system(size: yearSize))
                        .foregroundStyle(palette.dimText)
                        .lineLimit(1)
                }
            }
            .contentShape(Rectangle())
            #if os(macOS)
            .modifier(HoverRing(width: layout.width))
            #endif
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: text.posterSentence(item)))
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("wallPoster")
    }
}

#if os(macOS)
private struct HoverRing: ViewModifier {
    let width: CGFloat
    @State private var hovering = false

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .top) {
                RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous)
                    .strokeBorder(.white.opacity(hovering ? 0.8 : 0), lineWidth: 2)
                    .frame(width: width, height: width * WallLayout.posterRatio)
                    .allowsHitTesting(false)
            }
            .onHover { hovering = $0 }
    }
}
#endif

/// The handle at the trailing edge for crossing a long wall.
struct LibraryScrubber: View {
    static let grabHeight: CGFloat = 56

    /// Where the wall is, from 0 to 1.
    let fraction: CGFloat
    let label: String
    /// Distance from the trailing edge to the drawn bar.
    let barInset: CGFloat
    let shown: Bool
    let text: LibraryText
    let palette: VeloxPalette
    @Binding var dragging: Bool
    /// Keeps the bubble up without a finger, for screenshots.
    var pinned = false
    let drag: (CGFloat) -> Void
    let step: (Int) -> Void

    @State private var grab: CGFloat = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        GeometryReader { proxy in
            let track = max(1, proxy.size.height - Self.grabHeight)
            let top = min(1, max(0, fraction)) * track
            let active = dragging || pinned
            ZStack(alignment: .topTrailing) {
                Capsule.veloxCapsule
                    .fill(palette.text)
                    .frame(width: active ? 9 : 6, height: Self.grabHeight - 8)
                    .shadow(color: .black.opacity(0.3), radius: 4, y: 2)
                    .padding(.trailing, barInset)
                    .frame(width: 44, height: Self.grabHeight, alignment: .trailing)
                    .contentShape(Rectangle())
                    .gesture(
                        DragGesture(minimumDistance: 0, coordinateSpace: .named("libraryScrubber"))
                            .onChanged { value in
                                if !dragging {
                                    dragging = true
                                    grab = value.startLocation.y - top
                                }
                                drag(min(1, max(0, (value.location.y - grab) / track)))
                            }
                            .onEnded { _ in dragging = false }
                    )
                    .offset(y: top)
                    .accessibilityElement()
                    .accessibilityLabel(Text(verbatim: text("a11y.scrubber")))
                    .accessibilityValue(Text(verbatim: label))
                    .accessibilityAdjustableAction { direction in
                        step(direction == .increment ? 1 : -1)
                    }
                    .accessibilityIdentifier("libraryScrubber")
                Text(verbatim: label)
                    .font(.system(size: 17, weight: .semibold).monospacedDigit())
                    .foregroundStyle(palette.background)
                    .padding(.horizontal, 17)
                    .padding(.vertical, 10)
                    .frame(minWidth: 44)
                    .background(palette.text, in: .veloxCapsule)
                    .shadow(color: .black.opacity(0.3), radius: 11, y: 6)
                    .fixedSize()
                    .scaleEffect(active || reduceMotion ? 1 : 0.85, anchor: .trailing)
                    .opacity(active ? 1 : 0)
                    .frame(height: Self.grabHeight)
                    .offset(x: -(barInset + 24), y: top)
                    .allowsHitTesting(false)
                    .accessibilityHidden(!active)
                    .accessibilityIdentifier("libraryScrubberBubble")
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
        }
        .coordinateSpace(.named("libraryScrubber"))
        .opacity(shown ? 1 : 0)
        .allowsHitTesting(shown)
        .animation(.easeOut(duration: shown ? 0.12 : 0.3), value: shown)
    }
}
