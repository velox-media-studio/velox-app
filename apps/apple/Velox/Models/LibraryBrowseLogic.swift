import Foundation

// MARK: - When playback stopped

/// How the small line above the hero names the moment playback stopped.
nonisolated enum StoppedWhen: Hashable, Sendable {
    case today
    /// Yesterday from 18:00 on.
    case lastNight
    case yesterday
    /// Two to six days ago; 1 is Sunday.
    case weekday(Int)
    case date(month: Int, day: Int)

    static func of(_ stopped: Date, now: Date, calendar: Calendar) -> StoppedWhen {
        let from = calendar.startOfDay(for: stopped)
        let to = calendar.startOfDay(for: now)
        let days = calendar.dateComponents([.day], from: from, to: to).day ?? 0
        let parts = calendar.dateComponents([.month, .day, .hour, .weekday], from: stopped)
        switch days {
        case ...0: return .today
        case 1: return (parts.hour ?? 0) >= 18 ? .lastNight : .yesterday
        case 2...6: return .weekday(parts.weekday ?? 1)
        default: return .date(month: parts.month ?? 1, day: parts.day ?? 1)
        }
    }
}

// MARK: - Hero

/// What goes above the wall: the big picture and the row under it.
nonisolated struct ContinueSplit: Hashable, Sendable {
    var hero: ContinueItem?
    var heroImage: ImageRef?
    var others: [ContinueItem]

    /// The stopped frame, else the episode still, else the backdrop. Without
    /// any of them there is no big picture and the item leads the row instead.
    init(_ items: [ContinueItem]) {
        guard let first = items.first,
              let image = first.pauseFrame ?? first.still ?? first.backdrop
        else {
            hero = nil
            heroImage = nil
            others = items
            return
        }
        hero = first
        heroImage = image
        others = Array(items.dropFirst())
    }
}

// MARK: - Wall geometry

nonisolated enum WallDevice: Hashable, Sendable {
    case phone, pad, mac
}

/// Where every poster of the wall goes.
nonisolated struct WallLayout: Hashable, Sendable {
    var columns: Int
    var width: CGFloat
    var spacingX: CGFloat
    var spacingY: CGFloat
    /// Height of the title and year under a poster; zero when they are hidden.
    var captionHeight: CGFloat

    static let posterRatio: CGFloat = 1.5
    /// The narrowest poster a window of free size is filled with.
    static let minimumFreeWidth: CGFloat = 112
    /// A Mac window keeps posters between this and about 150.
    static let minimumMacWidth: CGFloat = 118

    static func columns(device: WallDevice, contentWidth: CGFloat, landscape: Bool) -> Int {
        let gap = spacing(device: device).x
        switch device {
        // A phone turned sideways or a narrow iPad window is filled by width.
        case .phone where contentWidth < 560: return 3
        case .pad where contentWidth >= 620: return landscape ? 6 : 5
        case .mac: return max(3, Int((contentWidth + gap) / (minimumMacWidth + gap)))
        default: return max(3, Int((contentWidth + gap) / (minimumFreeWidth + gap)))
        }
    }

    static func spacing(device: WallDevice) -> (x: CGFloat, y: CGFloat) {
        device == .phone ? (10, 10) : (16, 22)
    }

    init(device: WallDevice, contentWidth: CGFloat, landscape: Bool, captionHeight: CGFloat = 0) {
        let gap = Self.spacing(device: device)
        columns = Self.columns(device: device, contentWidth: contentWidth, landscape: landscape)
        spacingX = gap.x
        spacingY = gap.y
        width = max(1, (contentWidth - gap.x * CGFloat(columns - 1)) / CGFloat(columns))
        self.captionHeight = captionHeight
    }

    var posterHeight: CGFloat { width * Self.posterRatio }
    var rowStride: CGFloat { posterHeight + captionHeight + spacingY }

    func rows(for count: Int) -> Int {
        (count + columns - 1) / columns
    }

    func height(for count: Int) -> CGFloat {
        count == 0 ? 0 : CGFloat(rows(for: count)) * rowStride - spacingY
    }

    func origin(of index: Int) -> CGPoint {
        CGPoint(
            x: CGFloat(index % columns) * (width + spacingX),
            y: CGFloat(index / columns) * rowStride
        )
    }

    /// The posters to build when `offset` points of the grid have scrolled past
    /// the top of a viewport `viewport` points tall, with a row or two spare.
    func visible(offset: CGFloat, viewport: CGFloat, count: Int, spareRows: Int = 1) -> Range<Int> {
        guard count > 0, rowStride > 0, viewport > 0 else { return 0..<0 }
        let first = max(0, Int((offset / rowStride).rounded(.down)) - spareRows)
        let last = max(0, Int(((offset + viewport) / rowStride).rounded(.up)) + spareRows)
        let lower = min(count, first * columns)
        return lower..<max(lower, min(count, last * columns))
    }

    /// The first poster of the row that counts as the top one.
    func topIndex(offset: CGFloat, count: Int) -> Int {
        guard count > 0, rowStride > 0 else { return 0 }
        let row = Int(((offset + rowStride * 0.35) / rowStride).rounded(.down))
        return min(max(0, row * columns), count - 1)
    }
}

// MARK: - Sections

nonisolated enum WallSectioning {
    /// Runs of equal labels over items already in wall order.
    static func sections(for items: [WallItem], sort: WallSort, calendar: Calendar) -> [WallSection] {
        var result: [WallSection] = []
        for (index, item) in items.enumerated() {
            let label = label(for: item, sort: sort, calendar: calendar)
            if result.last?.label != label {
                result.append(WallSection(label: label, startIndex: index))
            }
        }
        return result
    }

    static func label(for item: WallItem, sort: WallSort, calendar: Calendar) -> WallSectionLabel {
        switch sort {
        case .title:
            let first = item.indexLetter.uppercased().first
            guard let first, first.isASCII, first.isLetter else { return .letter("#") }
            return .letter(String(first))
        case .year:
            return .year(item.year.map(Int.init))
        case .addedAt:
            let parts = calendar.dateComponents(
                [.year, .month], from: Date(timeIntervalSince1970: TimeInterval(item.addedAtEpochSec))
            )
            return .month(year: parts.year ?? 1970, month: parts.month ?? 1)
        case .rating:
            return .rating(item.rating.map { ($0 * 10).rounded() / 10 })
        }
    }

    /// The label of the section holding `index`.
    static func label(at index: Int, in sections: [WallSection]) -> WallSectionLabel? {
        var low = 0
        var high = sections.count
        while low < high {
            let middle = (low + high) / 2
            if sections[middle].startIndex <= index {
                low = middle + 1
            } else {
                high = middle
            }
        }
        return low == 0 ? sections.first?.label : sections[low - 1].label
    }
}
