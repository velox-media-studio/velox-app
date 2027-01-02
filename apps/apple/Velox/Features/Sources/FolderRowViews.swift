// The pieces of a folder listing: thumbnail, shortened name, row, table row
// and grid card.
import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// Sizes taken from the prototype.
enum FolderLayout: Equatable {
    case phone, pad, mac

    var rowHeight: CGFloat {
        switch self {
        case .phone: 74
        case .pad: 62
        case .mac: 48
        }
    }

    var thumbWidth: CGFloat {
        switch self {
        case .phone: 88
        case .pad: 72
        case .mac: 54
        }
    }

    /// Size, date and length columns of the table.
    var columns: (size: CGFloat, date: CGFloat, length: CGFloat, spacing: CGFloat) {
        self == .mac ? (62, 80, 78, 11) : (78, 92, 92, 14)
    }

    var nameSize: CGFloat { self == .mac ? 13.5 : 15 }
    var detailSize: CGFloat { self == .mac ? 11.5 : 12 }
}

extension View {
    /// A system font of the prototype's size that still follows Dynamic Type.
    func sourceFont(_ size: CGFloat, _ weight: Font.Weight = .regular, style: Font.TextStyle = .body) -> some View {
        veloxFont(VeloxFontSpec(size: size, weight: weight, design: .default, relativeTo: style))
    }
}

/// A long name shortened in the middle: the episode number and the extension
/// are always readable.
struct FileNameText: View {
    let name: String
    var wraps = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if wraps {
            Text(verbatim: FileNameParts.wrappable(name))
                .fixedSize(horizontal: false, vertical: true)
        } else {
            let parts = FileNameParts(name)
            FileNameLayout(headMinimum: parts.key.isEmpty ? 0 : 30) {
                ForEach(Array([parts.head, parts.key, parts.tail, parts.ext].enumerated()), id: \.offset) { _, part in
                    Text(verbatim: part).lineLimit(1).truncationMode(.tail)
                }
            }
        }
    }
}

/// Head, episode number, tail and extension on one line. The number and the
/// extension keep their width; the tail gives way first, then the head. A
/// shortened part is followed by a small gap, so its dots do not run into what
/// comes next.
struct FileNameLayout: Layout {
    var headMinimum: CGFloat
    private static let tailMinimum: CGFloat = 18
    private static let gap: CGFloat = 1.5

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let widths = widths(in: proposal.width, subviews: subviews)
        return CGSize(
            width: widths.reduce(0) { $0 + $1.used + $1.gap },
            height: subviews.map { $0.sizeThatFits(.unspecified).height }.max() ?? 0
        )
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        for (subview, width) in zip(subviews, widths(in: bounds.width, subviews: subviews)) {
            subview.place(
                at: CGPoint(x: x, y: bounds.minY), proposal: ProposedViewSize(width: width.used, height: nil)
            )
            x += width.used + width.gap
        }
    }

    private func widths(in available: CGFloat?, subviews: Subviews) -> [(used: CGFloat, gap: CGFloat)] {
        let ideal = subviews.map { $0.sizeThatFits(.unspecified).width }
        var result = ideal.map { (used: $0, gap: CGFloat(0)) }
        // Half a point of slack: the width handed back may be rounded.
        guard ideal.count == 4, let available, ideal.reduce(0, +) > available + 0.5 else { return result }
        func shorten(_ index: Int, to width: CGFloat) {
            guard width < ideal[index] else { return }
            let used = subviews[index].sizeThatFits(ProposedViewSize(width: max(0, width), height: nil)).width
            result[index] = (used, Self.gap)
        }
        let room = available - ideal[1] - ideal[3]
        let tail = min(ideal[2], Self.tailMinimum)
        shorten(0, to: max(min(headMinimum, ideal[0]), room - tail - 2 * Self.gap))
        shorten(2, to: room - result[0].used - result[0].gap - Self.gap)
        return result
    }
}

struct FolderThumb: View {
    let entry: FolderEntry
    let palette: VeloxPalette
    var radius: CGFloat = 8
    var dimmed = false
    var iconScale: CGFloat = 1

    var body: some View {
        Color.clear
            .aspectRatio(16.0 / 9.0, contentMode: .fit)
            .overlay { picture }
            .background(palette.surface)
            .overlay(alignment: .bottom) {
                if let fraction = entry.progressFraction { ProgressLine(fraction: fraction, palette: palette) }
            }
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .opacity(dimmed ? 0.45 : entry.isFolder || entry.isPlayable ? 1 : 0.62)
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private var picture: some View {
        if entry.isFolder {
            icon("folder", size: 24, color: palette.lampText)
        } else if entry.isAudio {
            icon("music.note", size: 22, color: palette.faintText)
        } else if entry.category != .video {
            icon("doc", size: 22, color: palette.faintText)
        } else {
            switch entry.thumbnail {
            case .asset(let name, let focusX, let zoom):
                GeometryReader { proxy in
                    Image(name)
                        .resizable()
                        .aspectRatio(contentMode: .fill)
                        .frame(width: proxy.size.width * zoom, height: proxy.size.height * zoom)
                        .offset(x: -proxy.size.width * (zoom - 1) * focusX, y: -proxy.size.height * (zoom - 1) * 0.45)
                        .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
                        .clipped()
                }
            case .file(let url):
                FileThumbnail(url: url) { icon("film", size: 22, color: palette.faintText) }
            case nil:
                icon("film", size: 22, color: palette.faintText)
            }
        }
    }

    private func icon(_ name: String, size: CGFloat, color: Color) -> some View {
        Image(systemName: name)
            .font(.system(size: size * 0.82 * iconScale))
            .foregroundStyle(color)
    }
}

/// An image file read off the main thread.
private struct FileThumbnail<Placeholder: View>: View {
    let url: URL
    @ViewBuilder let placeholder: () -> Placeholder
    @State private var image: CGImage?

    var body: some View {
        ZStack {
            if let image {
                Image(decorative: image, scale: 1).resizable().aspectRatio(contentMode: .fill)
            } else {
                placeholder()
            }
        }
        .task(id: url) { image = await readThumbnail(url) }
    }
}

@concurrent
private nonisolated func readThumbnail(_ url: URL) async -> CGImage? {
    #if os(macOS)
    return NSImage(contentsOf: url)?.cgImage(forProposedRect: nil, context: nil, hints: nil)
    #else
    return UIImage(contentsOfFile: url.path)?.cgImage
    #endif
}

struct ProgressLine: View {
    let fraction: Double
    let palette: VeloxPalette

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Color.white.opacity(0.24)
                palette.lamp.frame(width: proxy.size.width * fraction)
            }
        }
        .frame(height: 3)
    }
}

struct BadgeRow: View {
    let badges: [String]
    let palette: VeloxPalette

    var body: some View {
        ForEach(badges, id: \.self) { badge in
            Text(verbatim: badge)
                .sourceFont(10.5, .semibold, style: .caption2)
                .foregroundStyle(palette.dimText)
                .padding(.horizontal, 5)
                .frame(minHeight: 15)
                .overlay(RoundedRectangle(cornerRadius: 4).strokeBorder(palette.faintText, lineWidth: 1))
                .fixedSize()
        }
    }
}

/// What every row and card needs to draw one entry.
struct EntryInfo {
    let entry: FolderEntry
    let summary: FolderSummary?
    let badges: [String]
    let strings: SourcesStrings
    let stale: Bool

    var seen: Bool { !entry.isFolder && entry.isSeen }

    /// A list has room for the resolution and the dynamic range.
    var quality: [QualityBadge] {
        entry.isFolder ? [] : QualityBadgeRules.compact(entry.badges)
    }

    var folderDetail: String {
        strings.joined([strings.summary(summary), entry.inLibrary == true ? strings("inLibrary") : ""])
    }

    var videoDetail: String {
        strings.joined([strings.size(entry), entry.resumeMs == nil ? strings.duration(entry) : ""])
    }
}

/// Phone row: thumbnail, name and two lines.
struct PhoneRow: View {
    let info: EntryInfo
    let palette: VeloxPalette
    var fixedHeight: CGFloat?
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var check: CGFloat = 17

    var body: some View {
        let entry = info.entry
        HStack(spacing: 12) {
            FolderThumb(entry: entry, palette: palette, dimmed: info.stale)
                .frame(width: FolderLayout.phone.thumbWidth)
            VStack(alignment: .leading, spacing: 0) {
                FileNameText(name: entry.name, wraps: typeSize.isAccessibilitySize && fixedHeight == nil)
                    .sourceFont(15, .medium)
                    .foregroundStyle(info.seen ? palette.dimText : palette.text)
                if entry.isFolder {
                    line(info.folderDetail)
                } else {
                    if let title = info.strings.note(entry) { line(title) }
                    detailLine
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if entry.isFolder {
                Image(systemName: "chevron.right")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.faintText)
                    .frame(width: check)
            } else if info.seen {
                Image(systemName: "checkmark")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.faintText)
                    .frame(width: check)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, fixedHeight == nil ? 6 : 0)
        .frame(minHeight: fixedHeight ?? FolderLayout.phone.rowHeight)
        .frame(height: fixedHeight)
        .clipped()
    }

    private func line(_ text: String) -> some View {
        Text(verbatim: text)
            .sourceFont(12, style: .caption)
            .foregroundStyle(palette.dimText)
            .lineLimit(typeSize.isAccessibilitySize && fixedHeight == nil ? nil : 1)
            .frame(minHeight: 17.4)
    }

    private var detailLine: some View {
        FlowLayout(spacing: 5) {
            if !info.quality.isEmpty {
                QualityBadges(badges: info.quality, size: .small, palette: palette)
                    .frame(minHeight: 17.4)
            }
            // One text, so that the comma between them keeps its full width.
            if info.entry.resumeMs != nil {
                let size = Text(verbatim: info.strings("list.separator", info.videoDetail, ""))
                let resume = Text(verbatim: info.strings.resume(info.entry)).foregroundStyle(palette.lampText)
                Text("\(size)\(resume)")
                    .sourceFont(12, style: .caption)
                    .foregroundStyle(palette.dimText)
                    .lineLimit(1)
                    .frame(minHeight: 17.4)
            } else {
                line(info.videoDetail)
            }
            BadgeRow(badges: info.badges, palette: palette)
        }
    }
}

/// iPad and Mac row, in the table's columns.
struct TableRow: View {
    let info: EntryInfo
    let palette: VeloxPalette
    let layout: FolderLayout
    var selected = false
    var fixedHeight: CGFloat?
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let entry = info.entry
        let columns = layout.columns
        let large = typeSize.isAccessibilitySize
        HStack(spacing: columns.spacing) {
            FolderThumb(
                entry: entry, palette: palette, radius: layout == .mac ? 5 : 8, dimmed: info.stale
            )
            .frame(width: layout.thumbWidth)
            VStack(alignment: .leading, spacing: 0) {
                FileNameText(name: entry.name, wraps: large && fixedHeight == nil)
                    .sourceFont(layout.nameSize, .medium)
                    .foregroundStyle(info.seen ? palette.dimText : palette.text)
                secondLine
                if large {
                    cell([info.strings.size(entry), date, length].filter { !$0.isEmpty }.joined(separator: "  "))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if !large {
                cell(entry.isFolder ? "" : info.strings.size(entry)).frame(width: columns.size, alignment: .leading)
                cell(date).frame(width: columns.date, alignment: .leading)
                cell(length).frame(width: columns.length, alignment: .leading)
            }
            ZStack {
                if entry.isFolder {
                    Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold))
                } else if info.seen {
                    Image(systemName: "checkmark").font(.system(size: 13, weight: .medium))
                }
            }
            .foregroundStyle(palette.faintText)
            .frame(width: 18)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, fixedHeight == nil ? 4 : 0)
        .frame(minHeight: fixedHeight ?? layout.rowHeight)
        .frame(height: fixedHeight)
        .background(
            selected ? palette.hover : .clear,
            in: RoundedRectangle(cornerRadius: layout == .mac ? 8 : 14, style: .continuous)
        )
        .clipped()
    }

    private var date: String { info.entry.modifiedAtEpochSec.map { SourceFormat.isoDate($0) } ?? "" }

    private var length: String {
        if info.entry.isFolder {
            guard let summary = info.summary, !summary.locked, summary.videoCount + summary.folderCount > 0
            else { return "" }
            var first = summary
            if first.folderCount > 0 { first.videoCount = 0 }
            return info.strings.summary(first)
        }
        return info.strings.duration(info.entry)
    }

    private func cell(_ text: String) -> some View {
        Text(verbatim: text)
            .sourceFont(layout == .mac ? 12 : 13, style: .footnote)
            .monospacedDigit()
            .foregroundStyle(palette.dimText)
            .lineLimit(1)
    }

    @ViewBuilder
    private var secondLine: some View {
        let entry = info.entry
        if entry.isFolder {
            if info.summary?.locked == true {
                small(info.strings("count.noAccess"))
            } else if entry.inLibrary == true {
                small(info.strings("inLibrary"))
            }
        } else if info.strings.note(entry) != nil || entry.resumeMs != nil || !info.badges.isEmpty || !info.quality.isEmpty {
            HStack(spacing: 5) {
                QualityBadges(badges: info.quality, size: .small, palette: palette).fixedSize()
                if let title = info.strings.note(entry) { small(title).padding(.trailing, 3) }
                if entry.resumeMs != nil {
                    Text(verbatim: info.strings.resume(entry))
                        .sourceFont(layout.detailSize, style: .caption)
                        .foregroundStyle(palette.lampText)
                        .lineLimit(1)
                        .fixedSize()
                }
                BadgeRow(badges: info.badges, palette: palette)
            }
        }
    }

    private func small(_ text: String) -> some View {
        Text(verbatim: text)
            .sourceFont(layout.detailSize, style: .caption)
            .foregroundStyle(palette.dimText)
            .lineLimit(1)
    }
}

/// Grid card.
struct FolderCard: View {
    let info: EntryInfo
    let palette: VeloxPalette
    let layout: FolderLayout
    var selected = false
    var fixedHeight: CGFloat?
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let entry = info.entry
        VStack(alignment: .leading, spacing: 0) {
            FolderThumb(entry: entry, palette: palette, radius: 12, dimmed: info.stale)
                .overlay {
                    if selected {
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.lampFill, lineWidth: 2.5)
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if info.seen {
                        Image(systemName: "checkmark")
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(Color(hex: 0xF3F1EC))
                            .frame(width: 24, height: 24)
                            .background(Color(hex: 0x0A0A0C).opacity(0.72), in: Circle())
                            .padding(7)
                    }
                }
                .padding(.bottom, 7)
            FileNameText(name: entry.name, wraps: typeSize.isAccessibilitySize && fixedHeight == nil)
                .sourceFont(13.5, .medium)
                .foregroundStyle(info.seen ? palette.dimText : palette.text)
                .frame(minHeight: 19)
            HStack(spacing: 5) {
                QualityBadges(badges: info.quality, size: .small, palette: palette).fixedSize()
                Text(verbatim: detail)
                    .sourceFont(12, style: .caption)
                    .foregroundStyle(palette.dimText)
                    .lineLimit(1)
                if layout != .phone { BadgeRow(badges: info.badges, palette: palette) }
            }
            .frame(minHeight: 17)
        }
        .frame(height: fixedHeight, alignment: .top)
        .frame(maxWidth: .infinity, alignment: .leading)
        .clipped()
    }

    private var detail: String {
        if info.entry.isFolder { return info.strings.summary(info.summary) }
        if info.entry.isDisc { return info.strings("disc.note") }
        if info.entry.resumeMs != nil { return info.strings.resume(info.entry) }
        return info.strings.joined([info.strings.size(info.entry), info.strings.duration(info.entry)])
    }
}
