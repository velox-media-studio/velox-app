import SwiftUI
#if os(iOS)
import UIKit
#endif

/// What the search page asks the rest of the app to do.
struct SearchActions {
    var openFolder: (FolderRef) -> Void = { _ in }
    /// Plays a found video; returns the message to show when it cannot.
    var play: (SearchFile) async -> String? = { _ in nil }
    var showInSources: (SearchFile) -> Void = { _ in }
    var addSource: () -> Void = {}
    /// Whether the library holds less than the sources do.
    var partialLibrary: () async -> PartialLibrary? = { nil }
    var chooseFolders: (UInt64) -> Void = { _ in }
    /// Escape on an empty field.
    var leave: () -> Void = {}
}

/// The search tab: one field, what was searched before, and the results.
struct SearchScreen<Detail: View>: View {
    @Bindable var model: SearchModel
    let hasSources: Bool
    var updates: () -> AsyncStream<LibraryUpdate> = { AsyncStream { $0.finish() } }
    let actions: SearchActions
    /// Movie, show and player pages.
    @ViewBuilder let detail: (SearchRoute) -> Detail

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Environment(AppModel.self) private var app
    @FocusState private var focused: Bool
    @State private var toast: ToastMessage?
    @State private var partial: PartialLibrary?
    @ScaledMetric(relativeTo: .body) private var fieldHeight: CGFloat = Self.isMac ? 38 : 46
    @ScaledMetric(relativeTo: .body) private var fieldText: CGFloat = Self.isMac ? 15 : 16

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var text: SearchText { SearchText(locale: locale) }

    private static var isMac: Bool {
        #if os(macOS)
        true
        #else
        false
        #endif
    }

    /// A phone takes the field the system draws; iPad and Mac draw their own.
    private var usesSystemField: Bool {
        #if os(macOS)
        false
        #else
        UIDevice.current.userInterfaceIdiom == .phone
        #endif
    }

    var body: some View {
        NavigationStack(path: $model.path) {
            root
                .navigationDestination(for: SearchRoute.self) { route in
                    switch route {
                    case .person(let person):
                        SearchPersonPage(person: person, model: model)
                    case .group(let section):
                        SearchGroupPageView(section: section, model: model, open: open, menu: menu)
                    case .movie, .show, .player:
                        detail(route)
                    }
                }
        }
        .veloxToast($toast, palette: palette)
        .task {
            for await update in updates() {
                // Progress alone is not worth asking again; the end of a scan is.
                if case .scan(.some) = update { continue }
                model.refresh()
            }
        }
        .onChange(of: model.path.isEmpty) { _, empty in
            if empty { model.refresh() }
        }
        .onChange(of: app.playerPresented) { _, playing in
            if !playing { model.refresh() }
        }
    }

    @ViewBuilder
    private var root: some View {
        #if os(iOS)
        if usesSystemField {
            content
                .searchable(text: $model.text, prompt: Text(verbatim: text("placeholder")))
                .searchFocused($focused)
                .onSubmit(of: .search, submit)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .navigationTitle(Text(verbatim: text("title")))
                .toolbarTitleDisplayMode(.inline)
                // The page keeps its name for VoiceOver without showing it.
                .toolbar(removing: .title)
                .accessibilityElement(children: .contain)
                .accessibilityLabel(Text(verbatim: text("title")))
                .overlay(alignment: .top) {
                    if model.isSlow {
                        ProgressView()
                            .padding(.top, 8)
                            .accessibilityLabel(Text(verbatim: text("loading")))
                    }
                }
                .onChange(of: model.focusRequests) { focused = true }
                .task {
                    // Picking the tab is asking to type. Not every iOS does
                    // this by itself.
                    guard model.isIdle, model.path.isEmpty else { return }
                    try? await Task.sleep(for: .milliseconds(350))
                    focused = true
                }
        } else {
            fielded.hiddenNavigationBar()
        }
        #else
        fielded
        #endif
    }

    private var fielded: some View {
        VStack(spacing: 0) {
            field
                .padding(.horizontal, Self.isMac ? 32 : 40)
                .padding(.top, Self.isMac ? 46 : 16)
                .padding(.bottom, 12)
            content
        }
        .background(palette.background.ignoresSafeArea())
        #if os(macOS)
        .ignoresSafeArea(edges: .top)
        #endif
        .task {
            // The field has to be on screen before it can take the cursor.
            try? await Task.sleep(for: .milliseconds(150))
            focused = true
        }
        .onChange(of: model.focusRequests) { focused = true }
    }

    private var field: some View {
        HStack(spacing: 10) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: fieldText + 1))
                .foregroundStyle(palette.dimText)
                .accessibilityHidden(true)
            TextField(text: $model.text, prompt: Text(verbatim: text("placeholder")).foregroundStyle(palette.dimText)) {
                Text(verbatim: text("title"))
            }
            .labelsHidden()
            .textFieldStyle(.plain)
            .font(.system(size: fieldText))
            .foregroundStyle(palette.text)
            .autocorrectionDisabled()
            .focused($focused)
            .submitLabel(.search)
            .onSubmit {
                if Self.isMac { focused = true }
                submit()
            }
            .onKeyPress(.downArrow) {
                model.move(by: 1)
                return .handled
            }
            .onKeyPress(.upArrow) {
                model.move(by: -1)
                return .handled
            }
            .onKeyPress(.escape) {
                escape()
                return .handled
            }
            #if os(macOS)
            .onExitCommand(perform: escape)
            #else
            .textInputAutocapitalization(.never)
            #endif
            .accessibilityIdentifier("searchField")
            if model.isSlow {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityLabel(Text(verbatim: text("loading")))
            }
            if !model.text.isEmpty {
                Button {
                    model.text = ""
                    focused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(palette.dimText)
                        .frame(width: 30, height: 30)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: text("clearField")))
                .accessibilityIdentifier("searchClear")
            }
        }
        .padding(.horizontal, 16)
        .frame(minHeight: fieldHeight)
        .background(palette.raisedSurface, in: RoundedRectangle(cornerRadius: Self.isMac ? 10 : 23, style: .continuous))
    }

    // MARK: States

    @ViewBuilder
    private var content: some View {
        Group {
            if !hasSources {
                message("externaldrive.badge.plus", text("nosource.title"), text("nosource.message"),
                        button: text("nosource.add"), id: "searchNoSource", action: actions.addSource)
            } else if model.isIdle {
                SearchRecentView(model: model)
            } else if model.failed {
                message("exclamationmark.triangle", text("failed.title"), nil,
                        button: text("retry"), id: "searchFailed", action: model.retry)
            } else if let results = model.results {
                if results.isEmpty {
                    message(
                        "magnifyingglass", text.format("none.title", model.answeredText),
                        partial.map { text("none.message") + "\n" + text.folders($0.folders) } ?? text("none.message"),
                        button: partial == nil ? nil : text("none.pick"), id: "searchNone"
                    ) {
                        if let partial { actions.chooseFolders(partial.source) }
                    }
                    .task(id: model.answeredText) { partial = await actions.partialLibrary() }
                } else {
                    SearchResultsView(model: model, results: results, open: open, menu: menu)
                }
            } else {
                Color.clear
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.background.ignoresSafeArea())
    }

    private func message(
        _ symbol: String, _ title: String, _ detail: String?, button: String?, id: String,
        action: @escaping () -> Void
    ) -> some View {
        ScrollView {
            LibraryMessageView(
                symbol: symbol, title: title, message: detail, actionTitle: button,
                identifier: id, palette: palette, action: action)
        }
    }

    // MARK: Actions

    /// On a touch screen the search key only puts the keyboard away, unless
    /// the arrow keys picked a row.
    private func submit() {
        if !Self.isMac, model.selection == nil { focused = false }
        Task {
            if let target = await model.submit(opensTop: Self.isMac) { open(target) }
        }
    }

    private func escape() {
        if model.escape() { actions.leave() }
    }

    private func open(_ target: SearchTarget) {
        model.record()
        switch target {
        case .media(let item):
            model.path.append(item.mediaType == .movie ? .movie(item.mediaId) : .show(item.mediaId, episode: nil))
        case .episode(let item):
            model.path.append(.show(item.showId, episode: item.id))
        case .person(let person):
            model.path.append(.person(person))
        case .file(let file):
            if file.isDirectory {
                actions.openFolder(FolderRef(sourceId: file.sourceId, path: file.location))
            } else {
                Task { toast = await actions.play(file).map { ToastMessage($0, kind: .problem) } }
            }
        }
    }

    /// Long press, or a right click, on a video file.
    private func menu(_ target: SearchTarget) -> SearchFileMenu {
        guard case .file(let file) = target, !file.isDirectory else {
            return SearchFileMenu(text: text)
        }
        return SearchFileMenu(
            text: text,
            show: {
                model.record()
                actions.showInSources(file)
            },
            openPage: file.owner.map { owner in
                {
                    model.record()
                    switch owner {
                    case .movie(let id, _): model.path.append(.movie(id))
                    case .episode(let id, let show, _, _, _, _):
                        model.path.append(.show(show, episode: id))
                    }
                }
            })
    }
}
