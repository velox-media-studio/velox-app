// The pieces of a folder listing: thumbnail, shortened name, row, table row
// and grid card.
import CoreText
import ImageIO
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

/// A file name on as many lines as it may use, shortened only when they cannot
/// hold it: the episode number and the extension are always readable.
struct FileNameText: View {
    let name: String
    /// The prototype's size, weight and text style.
    var size: CGFloat
    var weight: FileNameFit.Weight = .medium
    /// The width the name gets, worked out by whoever lays the row out.
    var width: CGFloat?
    var lines = 2
    /// All of it, on any number of lines.
    var wraps = false
    @ScaledMetric(relativeTo: .body) private var scale: CGFloat = 1

    var body: some View {
        let points = size * scale
        Group {
            if wraps {
                Text(verbatim: FileNameParts.wrappable(name))
            } else if let width, width > 0 {
                Text(verbatim: FileNameFit.text(name, size: points, weight: weight, width: width, lines: lines))
                    .lineLimit(lines)
            } else {
                Text(verbatim: FileNameParts.wrappable(name)).lineLimit(lines)
            }
        }
        .truncationMode(.middle)
        .multilineTextAlignment(.leading)
        .font(Font(FileNameFit.font(size: points, weight: weight)))
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// A file name that gets whatever width is left of its row. For the few places
/// outside the folder lists, which pass the width down instead.
struct FittedFileName: View {
    let name: String
    var size: CGFloat
    var weight: FileNameFit.Weight = .medium
    @State private var width: CGFloat = 0
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        FileNameText(name: name, size: size, weight: weight, width: width, wraps: typeSize.isAccessibilitySize)
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
            .accessibilityLabel(Text(verbatim: name))
    }
}

/// Breaks and shortens names by measuring them with the font they are drawn in.
/// The lines are handed to the view as they were measured.
@MainActor
enum FileNameFit {
    enum Weight: Hashable {
        case medium, semibold
    }

    private static let cache: NSCache<NSString, NSString> = {
        let cache = NSCache<NSString, NSString>()
        cache.countLimit = 2000
        return cache
    }()

    static func font(size: CGFloat, weight: Weight) -> CTFont {
        #if os(macOS)
        NSFont.systemFont(ofSize: size, weight: weight == .medium ? .medium : .semibold) as CTFont
        #else
        UIFont.systemFont(ofSize: size, weight: weight == .medium ? .medium : .semibold) as CTFont
        #endif
    }

    static func text(_ name: String, size: CGFloat, weight: Weight, width: CGFloat, lines: Int) -> String {
        // A point to spare, so that the view does not break a line again.
        let room = (width - 1).rounded(.down)
        let key = "\(size)/\(weight)/\(room)/\(lines)/\(name)" as NSString
        if let known = cache.object(forKey: key) { return known as String }
        let font = font(size: size, weight: weight)
        let parts = FileNameParts(name)
        var chosen: [String] = []
        let shortened = parts.shortened { candidate in
            let broken = broken(FileNameParts.wrappable(candidate), font: font, width: room, limit: lines)
            return broken.count <= lines && (broken.last?.hasSuffix(parts.ext) ?? true)
        }
        chosen = broken(FileNameParts.wrappable(shortened), font: font, width: room, limit: lines)
        let result = chosen.joined(separator: "\n")
        cache.setObject(result as NSString, forKey: key)
        return result
    }

    /// The lines of `text`, stopping at one more than `limit`.
    private static func broken(_ text: String, font: CTFont, width: CGFloat, limit: Int) -> [String] {
        let string = NSAttributedString(
            string: text, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font]
        )
        let setter = CTTypesetterCreateWithAttributedString(string)
        let whole = text as NSString
        var lines: [String] = []
        var start = 0
        while start < whole.length, lines.count <= limit {
            let count = max(1, CTTypesetterSuggestLineBreak(setter, start, Double(width)))
            let line = whole.substring(with: NSRange(location: start, length: min(count, whole.length - start)))
            lines.append(line.trimmingCharacters(in: CharacterSet.whitespaces.union(["\u{200B}"])))
            start += count
        }
        return lines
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
                if !entry.isEmptyFile, let fraction = entry.progressFraction { ProgressLine(fraction: fraction, palette: palette) }
            }
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .opacity(dimmed ? 0.45 : entry.isFolder || (entry.isPlayable && !entry.isEmptyFile) ? 1 : 0.62)
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private var picture: some View {
        if entry.isEmptyFile {
            icon("exclamationmark.triangle", size: 22, color: palette.faintText)
        } else if entry.isFolder {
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

@MainActor
private enum FileThumbnailCache {
    private static let cache: NSCache<NSURL, CGImage> = {
        let cache = NSCache<NSURL, CGImage>()
        cache.countLimit = 256
        cache.totalCostLimit = 32 * 1024 * 1024
        return cache
    }()

    static func image(for url: URL) -> CGImage? {
        cache.object(forKey: url as NSURL)
    }

    static func store(_ image: CGImage, for url: URL) {
        cache.setObject(image, forKey: url as NSURL, cost: image.bytesPerRow * image.height)
    }
}

/// An image file decoded off the main thread and kept in a bounded memory cache.
private struct FileThumbnail<Placeholder: View>: View {
    let url: URL
    @ViewBuilder let placeholder: () -> Placeholder
    @State private var loaded: (url: URL, image: CGImage)?

    private var image: CGImage? {
        FileThumbnailCache.image(for: url) ?? (loaded?.url == url ? loaded?.image : nil)
    }

    var body: some View {
        ZStack {
            if let image {
                Image(decorative: image, scale: 1).resizable().aspectRatio(contentMode: .fill)
            } else {
                placeholder()
            }
        }
        .task(id: url) {
            guard FileThumbnailCache.image(for: url) == nil else { return }
            if let decoded = await readThumbnail(url) {
                FileThumbnailCache.store(decoded, for: url)
                loaded = (url, decoded)
            }
        }
    }
}

@concurrent
private nonisolated func readThumbnail(_ url: URL, maxPixelSize: Int = 540) async -> CGImage? {
    let sourceOptions = [kCGImageSourceShouldCache: false] as CFDictionary
    guard let source = CGImageSourceCreateWithURL(url as CFURL, sourceOptions) else { return nil }
    let options = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
    ] as CFDictionary
    guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options) else { return nil }
    return ArtworkDecoding.drawable(image)
}

struct ProgressLine: View {
    let fraction: Double
    let palette: VeloxPalette

    var body: some View {
        ZStack(alignment: .leading) {
            Color.white.opacity(0.24)
            palette.lamp
                .scaleEffect(x: min(1, max(0, fraction)), y: 1, anchor: .leading)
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

    var seen: Bool { !entry.isFolder && !entry.isEmptyFile && entry.isSeen }

    /// A list has room for the resolution and the dynamic range.
    var quality: [QualityBadge] {
        if entry.isEmptyFile { return [] }
        return entry.isFolder ? [] : QualityBadgeRules.compact(entry.badges)
    }

    var folderDetail: String {
        strings.joined([strings.summary(summary), entry.inLibrary == true ? strings("inLibrary") : ""])
    }

    var videoDetail: String {
        if entry.isEmptyFile { return strings("emptyFile") }
        return strings.joined([strings.size(entry), entry.resumeMs == nil ? strings.duration(entry) : ""])
    }
}

/// Phone row: thumbnail, name and two lines.
struct PhoneRow: View {
    let info: EntryInfo
    let palette: VeloxPalette
    var fixedHeight: CGFloat?
    var nameWidth: CGFloat?
    var nameLines = 2
    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var check: CGFloat = 17

    var body: some View {
        let entry = info.entry
        HStack(spacing: 12) {
            FolderThumb(entry: entry, palette: palette, dimmed: info.stale)
                .frame(width: FolderLayout.phone.thumbWidth)
            VStack(alignment: .leading, spacing: 0) {
                FileNameText(
                    name: entry.name, size: 15, width: nameWidth, lines: nameLines,
                    wraps: typeSize.isAccessibilitySize && fixedHeight == nil
                )
                    .foregroundStyle(info.seen ? palette.dimText : palette.text)
                if entry.isFolder {
                    line(info.folderDetail)
                } else {
                    if !entry.isEmptyFile, let title = info.strings.note(entry) { line(title) }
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
            if info.entry.resumeMs != nil, !info.entry.isEmptyFile {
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
    var nameWidth: CGFloat?
    var nameLines = 2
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
                FileNameText(
                    name: entry.name, size: layout.nameSize, width: nameWidth, lines: nameLines,
                    wraps: large && fixedHeight == nil
                )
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
        return info.entry.isEmptyFile ? "" : info.strings.duration(info.entry)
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
        } else if entry.isEmptyFile {
            small(info.strings("emptyFile"))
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
    var nameWidth: CGFloat?
    var nameLines = 2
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
            FileNameText(
                name: entry.name, size: 13.5, width: nameWidth, lines: nameLines,
                wraps: typeSize.isAccessibilitySize && fixedHeight == nil
            )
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
        if info.entry.isEmptyFile { return info.strings("emptyFile") }
        if info.entry.resumeMs != nil { return info.strings.resume(info.entry) }
        return info.strings.joined([info.strings.size(info.entry), info.strings.duration(info.entry)])
    }
}
