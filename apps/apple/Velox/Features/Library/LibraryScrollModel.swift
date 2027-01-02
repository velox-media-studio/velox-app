import SwiftUI
import Observation

/// Where the page is scrolled. Kept apart from the page's own state so that
/// scrolling redraws the scrubber and nothing else.
@MainActor
@Observable
final class LibraryScrollModel {
    var fraction: CGFloat = 0
    var label = ""
    var scrubberShown = false
    var dragging = false {
        didSet { if oldValue && !dragging { scheduleHide() } }
    }
    var pinned = false
    /// The wall is taller than the window.
    var isLong = false
    var scrolledAway = false
    var visibleRange: Range<Int> = 0..<0

    @ObservationIgnored var offset: CGFloat = 0
    @ObservationIgnored var viewport: CGFloat = 0
    @ObservationIgnored var content: CGFloat = 0
    @ObservationIgnored var insetBottom: CGFloat = 0
    @ObservationIgnored var insetTop: CGFloat = 0
    /// The wall's distance from the top of the scrolled content.
    @ObservationIgnored var wallTop: CGFloat = 0
    @ObservationIgnored var idle = true
    @ObservationIgnored var rest = WallRest()
    @ObservationIgnored private var hiding: Task<Void, Never>?

    var maximumOffset: CGFloat { max(0, content + insetTop + insetBottom - viewport) }

    func reveal() {
        guard isLong else { return }
        hiding?.cancel()
        scrubberShown = true
    }

    func scheduleHide() {
        hiding?.cancel()
        hiding = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(1500))
            guard !Task.isCancelled, let self, !self.dragging, !self.pinned else { return }
            self.scrubberShown = false
        }
    }
}

/// What one look at the scroll view says.
struct LibraryScrollSample: Equatable {
    var offset: CGFloat
    var viewport: CGFloat
    var content: CGFloat
    var insetTop: CGFloat
    var insetBottom: CGFloat

    init(_ geometry: ScrollGeometry) {
        offset = geometry.contentOffset.y + geometry.contentInsets.top
        viewport = geometry.containerSize.height
        content = geometry.contentSize.height
        insetTop = geometry.contentInsets.top
        insetBottom = geometry.contentInsets.bottom
    }
}

struct LibraryScrubberHost: View {
    @Bindable var scroll: LibraryScrollModel
    let barInset: CGFloat
    let text: LibraryText
    let palette: VeloxPalette
    let drag: (CGFloat) -> Void
    let step: (Int) -> Void

    var body: some View {
        LibraryScrubber(
            fraction: scroll.fraction,
            label: scroll.label,
            barInset: barInset,
            shown: scroll.scrubberShown && scroll.isLong,
            text: text,
            palette: palette,
            dragging: $scroll.dragging,
            pinned: scroll.pinned,
            drag: drag,
            step: step
        )
        #if os(macOS)
        .background(alignment: .trailing) {
            // The pointer near the right edge brings the handle up.
            Color.clear
                .frame(width: 44)
                .contentShape(Rectangle())
                .onHover { inside in
                    if inside { scroll.reveal() } else { scroll.scheduleHide() }
                }
        }
        #endif
    }
}
