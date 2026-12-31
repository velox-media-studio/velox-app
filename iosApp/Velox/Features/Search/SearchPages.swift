import SwiftUI

/// Everything a person is in.
struct SearchPersonPage: View {
    let person: SearchPerson
    let model: SearchModel
    @State private var works: [SearchMedia]?
    @State private var failed = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let text = SearchText(locale: locale)
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                HStack(spacing: 14) {
                    LibraryImage(ref: person.avatar, palette: palette, aspect: 1) {
                        ZStack {
                            palette.raisedSurface
                            Image(systemName: "person.fill")
                                .font(.system(size: 28))
                                .foregroundStyle(palette.dimText)
                        }
                    }
                    .frame(width: 72, height: 72)
                    .clipShape(Circle())
                    .accessibilityHidden(true)
                    Text(verbatim: person.name)
                        .veloxFont(.displayPhone)
                        .foregroundStyle(palette.text)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("personName")
                }
                if failed {
                    LibraryMessageView(
                        symbol: "exclamationmark.triangle", title: text("failed.title"),
                        actionTitle: text("retry"), identifier: "personFailed", palette: palette
                    ) {
                        Task { await load() }
                    }
                } else if let works {
                    if works.isEmpty {
                        Text(verbatim: text("person.empty"))
                            .veloxFont(.body)
                            .foregroundStyle(palette.dimText)
                    } else {
                        LazyVGrid(
                            columns: [GridItem(.adaptive(minimum: typeSize.isAccessibilitySize ? 150 : 108), spacing: 12, alignment: .top)],
                            alignment: .leading, spacing: 18
                        ) {
                            ForEach(works) { item in
                                SearchPosterCard(item: item, width: typeSize.isAccessibilitySize ? 150 : 108) {
                                    model.path.append(item.mediaType == .movie ? .movie(item.mediaId) : .show(item.mediaId, episode: nil))
                                }
                            }
                        }
                    }
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
            }
            .searchPagePadding()
            .searchPushedTop()
        }
        .background(palette.background.ignoresSafeArea())
        .modifier(SearchPushedPage())
        .task { if works == nil { await load() } }
    }

    private func load() async {
        failed = false
        do {
            works = try await model.client.personWorks(id: person.id)
        } catch {
            failed = true
        }
    }
}

/// The whole of one group.
struct SearchGroupPageView: View {
    let section: SearchSection
    let model: SearchModel
    let open: (SearchTarget) -> Void
    let menu: (SearchTarget) -> SearchFileMenu
    @State private var page: SearchGroupPage?
    @State private var failed = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let text = SearchText(locale: locale)
        let title = section == .here ? text.format("here", model.answeredScopeName ?? "") : text(section.rawValue)
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                SearchHeading(title: title).padding(.bottom, 10)
                if failed {
                    LibraryMessageView(
                        symbol: "exclamationmark.triangle", title: text("failed.title"),
                        actionTitle: text("retry"), identifier: "groupFailed", palette: palette
                    ) {
                        Task { await load() }
                    }
                } else if let page {
                    ForEach(page.rows) { row in
                        SearchRowView(row: row, open: open, menu: menu(row.target))
                        SearchDivider()
                    }
                    if page.truncated {
                        Text(verbatim: text("truncated"))
                            .veloxFont(.caption)
                            .foregroundStyle(palette.dimText)
                            .padding(.top, 14)
                            .accessibilityIdentifier("searchTruncated")
                    }
                } else {
                    ProgressView().frame(maxWidth: .infinity)
                }
            }
            .searchPagePadding()
            .searchPushedTop()
        }
        .background(palette.background.ignoresSafeArea())
        .modifier(SearchPushedPage())
        .task { if page == nil { await load() } }
    }

    private func load() async {
        failed = false
        do {
            page = try await model.more(section)
        } catch is CancellationError {
        } catch {
            failed = true
        }
    }
}

/// A page over the results: Escape goes back, and the Mac gets the same back
/// button as the title pages. iPhone and iPad keep the system's.
private struct SearchPushedPage: ViewModifier {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    func body(content: Content) -> some View {
        content
            #if os(macOS)
            .navigationBarBackButtonHidden(true)
            .toolbar {
                VeloxBackToolbarItem(button: VeloxBackButton(
                    color: VeloxPalette.palette(for: colorScheme).text, darkScrim: false, isCompact: false
                ) { dismiss() })
            }
            #endif
            .background {
                Button("a11y.back") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .opacity(0)
                    .accessibilityHidden(true)
            }
    }
}
