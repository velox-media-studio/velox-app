import SwiftUI

enum LibraryMenu: String, Identifiable {
    case sort, year, genre
    var id: String { rawValue }
}

/// Categories, filters and sorting.
struct LibraryFilterBar: View {
    let overview: LibraryOverview
    let query: WallQuery
    let metrics: LibraryMetrics
    /// The sort button sits among the chips while the title is not shown.
    let showsSort: Bool
    let text: LibraryText
    let palette: VeloxPalette
    @Binding var menu: LibraryMenu?
    let change: (WallQuery) -> Void

    @ScaledMetric(relativeTo: .subheadline) private var chipText: CGFloat = 14
    @ScaledMetric(relativeTo: .caption) private var countText: CGFloat = 12

    var body: some View {
        switch metrics.device {
        case .phone:
            VStack(alignment: .leading, spacing: 8) {
                row { categories }
                row {
                    if showsSort { sortChip }
                    filters
                }
            }
        case .pad, .mac:
            if metrics.portraitPad {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 8) {
                        row { categories }
                        if showsSort { LibrarySortButton(query: query, text: text, palette: palette, menu: $menu, change: change) }
                    }
                    row { filters }
                }
            } else {
                HStack(spacing: 8) {
                    HStack(spacing: 8) { categories }
                        .fixedSize(horizontal: true, vertical: false)
                    Rectangle().fill(palette.hairline).frame(width: 0.5, height: 36)
                        .padding(.horizontal, 2)
                    row { filters }
                    if showsSort { LibrarySortButton(query: query, text: text, palette: palette, menu: $menu, change: change) }
                }
            }
        }
    }

    private func row(@ViewBuilder _ content: () -> some View) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) { content() }
                .padding(.horizontal, metrics.isPhone ? metrics.leading : 0)
        }
        .padding(.horizontal, metrics.isPhone ? -metrics.leading : 0)
        .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder
    private var categories: some View {
        ForEach(WallCategory.allCases, id: \.self) { category in
            let selected = query.category == category
            chip(selected: selected, identifier: "libraryCategory-\(category.rawValue)") {
                var next = query
                next.category = category
                change(next)
            } label: {
                Text(verbatim: text.category(category))
                Text(verbatim: "\(overview.count(category))")
                    .font(.system(size: countText))
                    .opacity(0.7)
            }
        }
    }

    @ViewBuilder
    private var filters: some View {
        toggle("flt.unwatched", \.unwatched, id: "unwatched")
        toggle("flt.long", \.longUnwatched, id: "long")
        toggle("flt.4k", \.uhd4K, id: "4k")
        toggle("flt.hdr", \.hdr, id: "hdr")
        pick(.year, value: query.year.map { text.format("flt.yearValue", $0) }, placeholder: text("flt.year"))
        pick(.genre, value: query.genre, placeholder: text("flt.genre"))
    }

    private func toggle(_ key: String, _ path: WritableKeyPath<WallQuery, Bool>, id: String) -> some View {
        chip(selected: query[keyPath: path], identifier: "libraryFilter-\(id)") {
            var next = query
            next[keyPath: path].toggle()
            change(next)
        } label: {
            Text(verbatim: text(key))
        }
    }

    private func pick(_ kind: LibraryMenu, value: String?, placeholder: String) -> some View {
        chip(selected: value != nil, identifier: "libraryFilter-\(kind.rawValue)") {
            menu = kind
        } label: {
            Text(verbatim: value ?? placeholder)
            Image(systemName: "chevron.down")
                .font(.system(size: countText * 0.85, weight: .semibold))
        }
        .libraryMenu(kind, menu: $menu, overview: overview, query: query, text: text, palette: palette, change: change)
    }

    private var sortChip: some View {
        chip(selected: false, identifier: "librarySort", tinted: query.sort != .addedAt || query.direction != .descending) {
            menu = .sort
        } label: {
            Image(systemName: "arrow.up.arrow.down")
        }
        .accessibilityLabel(Text(verbatim: text("sort")))
        .libraryMenu(.sort, menu: $menu, overview: overview, query: query, text: text, palette: palette, change: change)
    }

    private func chip(
        selected: Bool,
        identifier: String,
        tinted: Bool = false,
        action: @escaping () -> Void,
        @ViewBuilder label: () -> some View
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 6) { label() }
                .font(.system(size: chipText, weight: selected ? .semibold : .regular))
                .foregroundStyle(selected ? palette.background : tinted ? palette.lampText : palette.text)
                .lineLimit(1)
                .fixedSize()
                .padding(.horizontal, 15)
                .padding(.vertical, 4)
                .frame(minHeight: 36)
                .background(selected ? palette.text : palette.raisedSurface, in: Capsule())
                // Drawn 36 high, touched 44 high.
                .padding(.vertical, 4)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.vertical, -4)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier(identifier)
    }
}

/// The round sort button next to the title.
struct LibrarySortButton: View {
    let query: WallQuery
    let text: LibraryText
    let palette: VeloxPalette
    @Binding var menu: LibraryMenu?
    let change: (WallQuery) -> Void

    var body: some View {
        Button {
            menu = .sort
        } label: {
            Image(systemName: "arrow.up.arrow.down")
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(query.sort != .addedAt || query.direction != .descending ? palette.lampText : palette.text)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: text("sort")))
        .accessibilityIdentifier("librarySort")
        .libraryMenu(.sort, menu: $menu, overview: LibraryOverview(hasSources: true), query: query,
                     text: text, palette: palette, change: change)
    }
}

extension View {
    /// A sheet on the phone, a popover beside its button elsewhere.
    func libraryMenu(
        _ kind: LibraryMenu,
        menu: Binding<LibraryMenu?>,
        overview: LibraryOverview,
        query: WallQuery,
        text: LibraryText,
        palette: VeloxPalette,
        change: @escaping (WallQuery) -> Void
    ) -> some View {
        popover(isPresented: Binding(
            get: { menu.wrappedValue == kind },
            set: { if !$0 && menu.wrappedValue == kind { menu.wrappedValue = nil } }
        )) {
            LibraryMenuList(kind: kind, overview: overview, query: query, text: text, palette: palette) { next in
                menu.wrappedValue = nil
                change(next)
            }
        }
    }
}

struct LibraryMenuList: View {
    let kind: LibraryMenu
    let overview: LibraryOverview
    let query: WallQuery
    let text: LibraryText
    let palette: VeloxPalette
    let choose: (WallQuery) -> Void

    @Environment(\.horizontalSizeClass) private var sizeClass
    @ScaledMetric(relativeTo: .body) private var rowText: CGFloat = 15
    @ScaledMetric(relativeTo: .body) private var rowHeight: CGFloat = 50

    private struct Row: Identifiable {
        let id: String
        let title: String
        let selected: Bool
        let query: WallQuery
    }

    private var rows: [Row] {
        switch kind {
        case .sort:
            return WallSort.allCases.map { sort in
                var next = query
                // Choosing the current sorting again turns it around.
                next.direction = query.sort == sort ? query.direction.reversed : sort.defaultDirection
                next.sort = sort
                return Row(id: sort.rawValue, title: text.sortRow(sort, query: query),
                           selected: query.sort == sort, query: next)
            }
        case .year:
            var all = query
            all.year = nil
            return [Row(id: "all", title: text("flt.allYears"), selected: query.year == nil, query: all)]
                + overview.years.map { entry in
                    var next = query
                    next.year = entry.year
                    return Row(id: "\(entry.year)", title: text.format("flt.yearValue", entry.year),
                               selected: query.year == entry.year, query: next)
                }
        case .genre:
            var all = query
            all.genre = nil
            return [Row(id: "all", title: text("flt.allGenres"), selected: query.genre == nil, query: all)]
                + overview.genres.map { entry in
                    var next = query
                    next.genre = entry.genre
                    return Row(id: entry.genre, title: entry.genre,
                               selected: query.genre == entry.genre, query: next)
                }
        }
    }

    private var heading: String {
        switch kind {
        case .sort: text("sort")
        case .year: text("flt.year")
        case .genre: text("flt.genre")
        }
    }

    var body: some View {
        let rows = rows
        let height = min(720, CGFloat(rows.count) * rowHeight + 72)
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: heading)
                .font(.system(size: rowText + 2, weight: .semibold))
                .foregroundStyle(palette.text)
                .padding(.horizontal, 22)
                .padding(.top, 20)
                .padding(.bottom, 10)
                .accessibilityAddTraits(.isHeader)
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(rows) { row in
                        Button {
                            choose(row.query)
                        } label: {
                            HStack {
                                Text(verbatim: row.title)
                                    .font(.system(size: rowText, weight: .medium))
                                    .foregroundStyle(palette.text)
                                Spacer(minLength: 12)
                                if row.selected {
                                    Image(systemName: "checkmark")
                                        .font(.system(size: rowText, weight: .semibold))
                                        .foregroundStyle(palette.lampText)
                                }
                            }
                            .padding(.horizontal, 16)
                            .frame(minHeight: rowHeight)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(row.selected ? .isSelected : [])
                        .accessibilityIdentifier("libraryMenu-\(row.id)")
                        if row.id != rows.last?.id {
                            Divider().padding(.leading, 16)
                        }
                    }
                }
                .background(palette.sheet2.opacity(sizeClass == .compact ? 0.6 : 0),
                            in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                .padding(.horizontal, 12)
                .padding(.bottom, 12)
            }
        }
        .frame(minWidth: 270, idealWidth: 270)
        .frame(idealHeight: height)
        .presentationDetents([.height(height)])
    }
}
