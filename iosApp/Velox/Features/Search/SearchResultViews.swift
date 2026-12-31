import SwiftUI

/// The menu of a found video file; empty for everything else.
struct SearchFileMenu {
    let text: SearchText
    var show: (() -> Void)?
    var openPage: (() -> Void)?

    @ViewBuilder
    var items: some View {
        if let show {
            Button(action: show) { Label { Text(verbatim: text("show")) } icon: { Image(systemName: "folder") } }
        }
        if let openPage {
            Button(action: openPage) { Label { Text(verbatim: text("openPage")) } icon: { Image(systemName: "film") } }
        }
    }
}

private extension View {
    @ViewBuilder
    func searchMenu(_ menu: SearchFileMenu) -> some View {
        if menu.show == nil {
            self
        } else {
            contextMenu { menu.items }
        }
    }
}

// MARK: - Recent searches

struct SearchRecentView: View {
    let model: SearchModel
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var text: SearchText { SearchText(locale: locale) }

    var body: some View {
        ScrollView {
            if model.recent.isEmpty {
                Text(verbatim: text("hint"))
                    .veloxFont(.body)
                    .foregroundStyle(palette.dimText)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 420)
                    .padding(.horizontal, 32)
                    .padding(.top, 48)
                    .frame(maxWidth: .infinity)
                    .accessibilityIdentifier("searchHint")
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    HStack(alignment: .firstTextBaseline) {
                        SearchHeading(title: text("recent"))
                        Spacer(minLength: 8)
                        Button(action: model.clearRecent) {
                            Text(verbatim: text("clearAll"))
                                .veloxFont(.body)
                                .foregroundStyle(palette.lampText)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("searchClearAll")
                    }
                    SearchBox {
                        ForEach(model.recent, id: \.self) { word in
                            row(word)
                            if word != model.recent.last { SearchDivider() }
                        }
                    }
                }
                .searchPagePadding()
            }
        }
        .scrollDismissesKeyboard(.immediately)
    }

    private func row(_ word: String) -> some View {
        HStack(spacing: 0) {
            Button {
                model.use(word)
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "clock")
                        .foregroundStyle(palette.dimText)
                        .frame(width: 24)
                        .accessibilityHidden(true)
                    Text(verbatim: word)
                        .veloxFont(.rowTitle)
                        .foregroundStyle(palette.text)
                        .multilineTextAlignment(.leading)
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 10)
                .padding(.leading, 14)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("searchRecent")
            Button {
                model.remove(word)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.dimText)
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text(verbatim: text.format("delete", word)))
        }
    }
}

// MARK: - Results

struct SearchResultsView: View {
    let model: SearchModel
    let results: SearchResults
    let open: (SearchTarget) -> Void
    let menu: (SearchTarget) -> SearchFileMenu

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var width: CGFloat = 0

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var text: SearchText { SearchText(locale: locale) }

    /// Wide enough for the lists to stand side by side.
    private var twoColumns: Bool { width >= 680 && !typeSize.isAccessibilitySize }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if !results.here.items.isEmpty { list(.here) }
                    if let best = results.best { bestCard(best) }
                    if !results.media.items.isEmpty { mediaRow }
                    lists
                }
                .searchPagePadding()
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("searchResults")
            }
            .scrollDismissesKeyboard(.immediately)
            .onGeometryChange(for: CGFloat.self, of: \.size.width) { width = $0 }
            .onChange(of: model.selection) { _, selection in
                if let selection { proxy.scrollTo(selection) }
            }
        }
    }

    @ViewBuilder
    private var lists: some View {
        let lower = results.sections.filter { [.episodes, .files, .people].contains($0) }
        if twoColumns {
            HStack(alignment: .top, spacing: 29) {
                ForEach(0..<2, id: \.self) { column in
                    VStack(alignment: .leading, spacing: 22) {
                        ForEach(Array(lower.enumerated()).filter { $0.offset % 2 == column }, id: \.element) {
                            list($0.element)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .topLeading)
                }
            }
        } else {
            ForEach(lower, id: \.self) { list($0) }
        }
    }

    private func heading(_ section: SearchSection) -> String {
        section == .here
            ? text.format("here", model.answeredScopeName ?? "")
            : text(section.rawValue)
    }

    private func list(_ section: SearchSection) -> some View {
        let targets = results.targets(in: section)
        return VStack(alignment: .leading, spacing: 10) {
            SearchHeading(title: heading(section))
            SearchBox {
                ForEach(targets, id: \.key) { target in
                    let row = SearchRow(section: section, target: target)
                    SearchRowView(row: row, selected: model.selection == row.id, open: open, menu: menu(target))
                        .id(row.id)
                    if target != targets.last || results.hasMore(section) { SearchDivider() }
                }
                if results.hasMore(section) { moreRow(section) }
            }
        }
    }

    private func moreRow(_ section: SearchSection) -> some View {
        Button {
            model.record()
            model.path.append(.group(section))
        } label: {
            HStack {
                Text(verbatim: text("more"))
                    .veloxFont(.rowTitle)
                    .foregroundStyle(palette.lampText)
                Spacer()
                Image(systemName: "chevron.right")
                    .foregroundStyle(palette.dimText)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("searchMore-\(section.rawValue)")
    }

    private func bestCard(_ item: SearchMedia) -> some View {
        let row = SearchRow(section: .best, target: .media(item))
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
            : AnyLayout(HStackLayout(spacing: 16))
        return Button {
            open(row.target)
        } label: {
            layout {
                SearchPoster(item: item, width: 96)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(verbatim: text.title(item))
                            .veloxFont(.searchBest)
                            .foregroundStyle(palette.text)
                        if !item.available { SearchOfflineMark() }
                    }
                    ForEach([text.facts(item), item.matchedPerson, text.state(item)].compactMap { $0 }, id: \.self) {
                        Text(verbatim: $0)
                            .veloxFont(.caption)
                            .foregroundStyle(palette.dimText)
                    }
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
            }
            .padding(6)
            .background(
                model.selection == row.id ? palette.onFill : .clear,
                in: RoundedRectangle(cornerRadius: VeloxRadius.card, style: .continuous))
            .padding(-6)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .id(row.id)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("searchBest")
    }

    private var mediaRow: some View {
        VStack(alignment: .leading, spacing: 10) {
            SearchHeading(title: text("media"))
            ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(alignment: .top, spacing: 12) {
                        ForEach(results.media.items) { item in
                            let row = SearchRow(section: .media, target: .media(item))
                            SearchPosterCard(item: item, width: 110, selected: model.selection == row.id) {
                                open(row.target)
                            }
                            .id(row.id)
                        }
                        if results.media.hasMore {
                            Button {
                                model.record()
                                model.path.append(.group(.media))
                            } label: {
                                Text(verbatim: text("more"))
                                    .veloxFont(.rowTitle)
                                    .foregroundStyle(palette.lampText)
                                    .frame(width: 110, height: 165)
                                    .background(
                                        palette.surface,
                                        in: RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous))
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("searchMore-media")
                        }
                    }
                }
                .onChange(of: model.selection) { _, selection in
                    if let selection, selection.hasPrefix("media/") { proxy.scrollTo(selection) }
                }
            }
        }
    }
}

extension VeloxFontSpec {
    static let searchBest = VeloxFontSpec(size: 19, weight: .semibold, design: .default, relativeTo: .headline)
}

// MARK: - Parts

struct SearchHeading: View {
    let title: String
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Text(verbatim: title)
            .veloxFont(.sectionTitle)
            .foregroundStyle(VeloxPalette.palette(for: colorScheme).text)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The rounded panel a list of rows sits in.
struct SearchBox<Content: View>: View {
    @ViewBuilder let content: Content
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        VStack(spacing: 0) { content }
            .background(VeloxPalette.palette(for: colorScheme).surface)
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

struct SearchDivider: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        Rectangle()
            .fill(VeloxPalette.palette(for: colorScheme).hairline)
            .frame(height: 0.5)
            .padding(.leading, 14)
    }
}

/// The hollow dot of a source that is offline.
struct SearchOfflineMark: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    var body: some View {
        SourceDot(online: false, palette: .palette(for: colorScheme))
            .accessibilityElement()
            .accessibilityHidden(false)
            .accessibilityLabel(Text(verbatim: SearchText(locale: locale)("offline")))
    }
}

/// One line of a list: an episode, a file, a person, or a title in a long list.
struct SearchRowView: View {
    let row: SearchRow
    var selected = false
    let open: (SearchTarget) -> Void
    let menu: SearchFileMenu

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .body) private var iconWidth: CGFloat = 24

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var text: SearchText { SearchText(locale: locale) }

    private var facts: (symbol: String, title: String, detail: String, available: Bool) {
        switch row.target {
        case .media(let item):
            ("film", text.title(item), [text.facts(item), item.matchedPerson].compactMap { $0 }.joined(separator: " · "), item.available)
        case .episode(let item):
            ("film", item.title, text.episodeLine(item), item.available)
        case .file(let file):
            (file.isDirectory ? "folder" : "film", file.name, text.location(file), file.available)
        case .person(let person):
            ("person", person.name, text.format("credits", String(person.workCount)), true)
        }
    }

    var body: some View {
        let facts = facts
        Button {
            open(row.target)
        } label: {
            HStack(spacing: 12) {
                Image(systemName: facts.symbol)
                    .foregroundStyle(palette.dimText)
                    .frame(width: iconWidth)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: facts.title)
                        .veloxFont(.rowTitle)
                        .foregroundStyle(palette.text)
                    Text(verbatim: facts.detail)
                        .veloxFont(.tiny)
                        .foregroundStyle(palette.dimText)
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                if !facts.available { SearchOfflineMark() }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .frame(minHeight: 44)
            .background(selected ? palette.onFill : .clear)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .searchMenu(menu)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
        .accessibilityIdentifier("searchRow-\(row.section.rawValue)")
    }
}

/// A poster with how far it was watched.
struct SearchPoster: View {
    let item: SearchMedia
    let width: CGFloat
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        LibraryImage(ref: item.poster, palette: palette, aspect: 2 / 3) {
            ZStack {
                palette.raisedSurface
                Text(verbatim: SearchText(locale: locale).title(item))
                    .font(.system(size: width * 0.14, weight: .semibold))
                    .foregroundStyle(palette.text)
                    .multilineTextAlignment(.center)
                    .padding(6)
            }
        }
        .overlay(alignment: .bottom) {
            if let progress = item.progress, progress.positionMs > 0, !item.watched {
                ProgressBeam(fraction: progress.ratio, palette: palette)
            }
        }
        .frame(width: width, height: width * WallLayout.posterRatio)
        .clipShape(RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous))
        .accessibilityHidden(true)
    }
}

/// A poster with its title, for the row of titles and a person's page.
struct SearchPosterCard: View {
    let item: SearchMedia
    let width: CGFloat
    var selected = false
    let action: () -> Void
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let text = SearchText(locale: locale)
        Button(action: action) {
            VStack(alignment: .leading, spacing: 3) {
                SearchPoster(item: item, width: width)
                    .overlay {
                        if selected {
                            RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous)
                                .strokeBorder(palette.lampText, lineWidth: 3)
                        }
                    }
                HStack(alignment: .firstTextBaseline, spacing: 2) {
                    Text(verbatim: text.title(item))
                        .veloxFont(.caption)
                        .foregroundStyle(palette.text)
                        .lineLimit(2)
                    if !item.available { SearchOfflineMark() }
                }
                Text(verbatim: item.matchedPerson ?? item.year.map(String.init) ?? "")
                    .veloxFont(.tiny)
                    .foregroundStyle(palette.dimText)
                    .lineLimit(2)
            }
            .multilineTextAlignment(.leading)
            .frame(width: width, alignment: .topLeading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("searchPoster")
    }
}

extension View {
    /// A pushed page on the Mac has no bar of its own to keep it off the top.
    func searchPushedTop() -> some View {
        #if os(macOS)
        padding(.top, 40)
        #else
        self
        #endif
    }

    /// The margins of a list on the search page, held to a readable width.
    func searchPagePadding() -> some View {
        modifier(SearchPagePadding())
    }
}

private struct SearchPagePadding: ViewModifier {
    @Environment(\.horizontalSizeClass) private var sizeClass

    func body(content: Content) -> some View {
        #if os(macOS)
        let side: CGFloat = 32
        #else
        let side: CGFloat = sizeClass == .compact ? 20 : 40
        #endif
        content
            .padding(.horizontal, side)
            .padding(.top, 8)
            .padding(.bottom, 40)
            .frame(maxWidth: VeloxMetrics.maxContentWidth, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
