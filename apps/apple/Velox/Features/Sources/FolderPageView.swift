// One folder: header, caption, offline banner, table header, the listing, the
// Mac preview and the pages that say why there is nothing to show.
import SwiftUI

struct FolderPageView: View {
    let folder: FolderRef
    let session: SourcesSession

    @State private var page: FolderPageState
    @State private var width: CGFloat = 0
    /// Tells this view apart from another one showing the same page.
    @State private var viewer = UUID()
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// - Parameter state: what a page kept from an earlier visit.
    init(folder: FolderRef, session: SourcesSession, state: FolderPageState? = nil) {
        self.folder = folder
        self.session = session
        _page = State(initialValue: state ?? FolderPageState(client: session.client, folder: folder))
    }

    private var model: FolderModel { page.model }
    private var selection: String? { page.selection }

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var strings: SourcesStrings { session.strings }
    private var mode: FolderViewMode { session.preferences.mode(for: folder.sourceId) }
    private var route: SourceRoute { .folder(folder) }

    private var layout: FolderLayout {
        #if os(macOS)
        .mac
        #else
        session.usesStack ? .phone : .pad
        #endif
    }

    private var showsPreview: Bool { layout == .mac && width >= 1000 - 220 && mode == .list && message == nil }

    var body: some View {
        VStack(spacing: 0) {
            if layout == .phone { phoneHeader } else { wideHeader }
            if message == nil, !model.showsSkeleton, layout == .phone || model.snapshot?.truncated == true { caption }
            if message == nil, model.problem != nil { banner }
            if layout != .phone, message == nil, mode == .list, !typeSize.isAccessibilitySize, !model.showsSkeleton {
                tableHeader.padding(.trailing, showsPreview ? 270 : 0)
            }
            HStack(spacing: 0) {
                content.frame(maxWidth: .infinity, maxHeight: .infinity)
                if showsPreview { preview }
            }
        }
        .background(palette.background)
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        // On iPad and Mac a page that comes back shows what it had and reads again.
        .onAppear {
            model.appear(
                order: session.order, showAll: session.showAll, revision: session.store.revision,
                refresh: !session.usesStack, viewer: viewer
            )
        }
        .onDisappear { model.disappear(viewer: viewer) }
        .onChange(of: model.snapshot, initial: true) {
            guard session.isServer(folder.sourceId), let entries = model.snapshot?.entries else { return }
            session.names.learn(entries, source: folder.sourceId)
        }
        .task(id: session.isServer(folder.sourceId)) { await session.resolveNames(folder) }
        // Again when the problem changes: the reason is known only after a read failed.
        .task(id: "\(String(describing: model.problem)) \(model.phase != .loading)") { await session.checkServer(folder.sourceId) }
        .onChange(of: session.order) { model.settingsChanged(order: session.order, showAll: session.showAll) }
        .onChange(of: session.showAll) { model.settingsChanged(order: session.order, showAll: session.showAll) }
        .onChange(of: session.store.revision) { model.libraryChanged(session.store.revision) }
    }

    // MARK: Header

    private var title: some View {
        HStack(spacing: 5) {
            Text(verbatim: session.title(of: route))
                .sourceFont(20, .bold, style: .title3)
                .foregroundStyle(palette.text)
                .lineLimit(1)
                .truncationMode(.middle)
            Image(systemName: "chevron.down")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(palette.dimText)
        }
        .padding(.horizontal, 8)
        .frame(minHeight: 44)
        .contentShape(Rectangle())
    }

    private var phoneHeader: some View {
        HStack(spacing: 4) {
                GlassIconButton(systemName: "chevron.left", accessibilityKey: "a11y.back", palette: palette) {
                    session.goUp()
                }
                .accessibilityIdentifier("sourceBack")
                Menu {
                    jumpItems
                } label: {
                    title
                }
                .accessibilityLabel(Text(verbatim: strings.joined([session.title(of: route), strings("jumpHint")])))
                .accessibilityIdentifier("sourceTitle")
                if model.isReading, !model.showsSkeleton { ProgressView().controlSize(.small) }
                Spacer(minLength: 0)
                if message == nil, !model.showsSkeleton {
                    Menu { optionItems } label: { glassIcon("ellipsis") }
                        .accessibilityLabel(Text(verbatim: strings("options")))
                        .accessibilityIdentifier("sourceOptions")
                }
            }
        .padding(.horizontal, 16)
        .padding(.vertical, 2)
        .frame(minHeight: 52)
    }

    private func glassIcon(_ name: String) -> some View {
        Image(systemName: name)
            .font(.system(size: 18, weight: .semibold))
            .foregroundStyle(palette.text)
            .frame(width: 44, height: 44)
            .contentShape(Circle())
            .veloxGlass(cornerRadius: 22)
    }

    private var wideHeader: some View {
        HStack(spacing: 4) {
            historyButton("chevron.left", key: "historyBack", enabled: session.history.canGoBack, shortcut: "[") {
                session.history.back()
            }
            historyButton("chevron.right", key: "historyForward", enabled: session.history.canGoForward, shortcut: "]") {
                session.history.forward()
            }
            crumbs
            if model.isReading, !model.showsSkeleton { ProgressView().controlSize(.small) }
            Spacer(minLength: 8)
            if message == nil {
                modeSwitch
                Menu { optionItems } label: {
                    SortIcon.image

                        .foregroundStyle(palette.text)
                        .frame(width: controlSize, height: controlSize)
                        .contentShape(Rectangle())
                }
                .menuIndicator(.hidden)
                .buttonStyle(.plain)
                .fixedSize()
                .accessibilityLabel(Text(verbatim: strings("options")))
                .accessibilityIdentifier("sourceOptions")
            }
        }
        .padding(.leading, layout == .mac ? 12 : 14)
        .padding(.trailing, layout == .mac ? 18 : 26)
        .padding(.vertical, layout == .mac ? 2 : 4)
        .frame(minHeight: layout == .mac ? 46 : 52)
        // The window's title bar area, as the sidebar leaves it.
        .padding(.top, layout == .mac ? 39 : 0)
    }

    private var controlSize: CGFloat { layout == .mac ? 34 : 44 }

    private func historyButton(
        _ icon: String, key: String, enabled: Bool, shortcut: KeyEquivalent, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(palette.text)
                .frame(width: controlSize, height: controlSize)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.3)
        .keyboardShortcut(shortcut, modifiers: .command)
        .accessibilityLabel(Text(verbatim: strings(key)))
        .accessibilityIdentifier("source-\(key)")
    }

    private var crumbs: some View {
        let chain = route.chain(isLocal: session.isLocal)
        return HStack(spacing: 0) {
            ForEach(Array(chain.enumerated()), id: \.offset) { index, step in
                let last = index == chain.count - 1
                if index > 0 {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 9, weight: .semibold))
                        .foregroundStyle(palette.faintText)
                        .accessibilityHidden(true)
                }
                Button {
                    session.open(step)
                } label: {
                    Text(verbatim: session.title(of: step))
                        .sourceFont(layout == .mac ? 14 : 15, last ? .semibold : .regular)
                        .foregroundStyle(last ? palette.text : palette.dimText)
                        .lineLimit(1)
                        .padding(.horizontal, 7)
                        .frame(minWidth: 36, minHeight: layout == .mac ? 30 : 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .layoutPriority(last ? 1 : 0)
                .accessibilityAddTraits(last ? .isSelected : [])
                .accessibilityIdentifier("sourceCrumb-\(index)")
            }
        }
    }

    @ViewBuilder
    private var jumpItems: some View {
        let chain = Array(route.chain(isLocal: session.isLocal).dropLast())
        Section(strings("jumpTo")) {
            ForEach(Array(chain.enumerated().reversed()), id: \.offset) { index, step in
                Button {
                    session.open(step)
                } label: {
                    Label(session.title(of: step), systemImage: index == 0 ? "externaldrive" : "folder")
                }
            }
            Button {
                session.open(.home)
            } label: {
                Label(strings("allSources"), systemImage: "externaldrive")
            }
        }
    }

    @ViewBuilder
    private var optionItems: some View {
        let order = session.order
        ForEach([FolderSortField.name, .modified, .size], id: \.self) { field in
            let key = field == .name ? "sort.name" : field == .modified ? "sort.date" : "sort.size"
            let text = order.field == field ? strings(key + (order.descending ? "Desc" : "Asc")) : strings(key)
            Toggle(text, isOn: Binding(get: { order.field == field }, set: { _ in session.preferences.sort(by: field) }))
        }
        Divider()
        Toggle(strings("view.list"), isOn: Binding(get: { mode == .list }, set: { _ in setMode(.list) }))
        Toggle(strings("view.grid"), isOn: Binding(get: { mode == .grid }, set: { _ in setMode(.grid) }))
        Divider()
        Toggle(strings("showAll"), isOn: Binding(get: { session.showAll }, set: { session.showAll = $0 }))
        if session.capabilities.pin {
            Button {
                session.togglePin(folder)
            } label: {
                Label(strings(session.isPinned(folder) ? "unpinThis" : "pinThis"), systemImage: "pin")
            }
        }
    }

    private func setMode(_ mode: FolderViewMode) { session.preferences.setMode(mode, for: folder.sourceId) }

    private var modeSwitch: some View {
        HStack(spacing: 0) {
            ForEach([FolderViewMode.list, .grid], id: \.self) { item in
                Button {
                    setMode(item)
                } label: {
                    Image(systemName: item == .list ? "list.bullet" : "square.grid.2x2")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(mode == item ? palette.text : palette.secondaryText)
                        .frame(width: layout == .mac ? 36 : 46, height: layout == .mac ? 28 : 44)
                        .background(
                            mode == item ? palette.segmentSelected : .clear,
                            in: RoundedRectangle(cornerRadius: layout == .mac ? 7 : 11, style: .continuous)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: strings(item == .list ? "view.list" : "view.grid")))
                .accessibilityAddTraits(mode == item ? .isSelected : [])
                .accessibilityIdentifier("sourceMode-\(item.rawValue)")
            }
        }
        .padding(layout == .mac ? 2 : 3)
        .background(palette.segmentBackground, in: RoundedRectangle(cornerRadius: layout == .mac ? 9 : 14, style: .continuous))
        .padding(.horizontal, 6)
    }

    // MARK: Under the header

    private var caption: some View {
        Text(verbatim: strings.contents(
            of: model.entries, showingAll: session.showAll, truncated: model.snapshot?.truncated == true
        ))
            .sourceFont(13, style: .footnote)
            .foregroundStyle(palette.dimText)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, layout == .phone ? 20 : 28)
            .padding(.bottom, 6)
            .accessibilityIdentifier("sourceCaption")
    }

    private var banner: some View {
        let source = session.store.state.source(folder.sourceId).map(strings.sourceName) ?? ""
        let date = SourceFormat.monthDay(model.snapshot?.readAtEpochSec ?? 0, locale: session.locale)
        let offline = model.isOffline
        return HStack(spacing: 12) {
            Image(systemName: offline ? "icloud" : "exclamationmark.icloud")
                .font(.system(size: 17))
                .foregroundStyle(palette.secondaryText)
                .accessibilityHidden(true)
            Group {
                let text = Text(verbatim: strings(offline ? "offline.text" : "refresh.failed", date))
                    .foregroundStyle(palette.secondaryText)
                if !offline {
                    text.sourceFont(14)
                } else {
                    let moved = session.serverFailures[folder.sourceId].flatMap { failure -> String? in
                        if case .addressChanged = failure { return "msg.moved" }
                        return nil
                    }
                    let title = Text(verbatim: strings(moved ?? "offline.title", source))
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.text)
                    if layout == .phone || typeSize.isAccessibilitySize {
                        VStack(alignment: .leading, spacing: 2) {
                            title.sourceFont(14, .semibold)
                            text.sourceFont(14)
                        }
                    } else {
                        // iPad and Mac have the room to say it in one line.
                        let comma = Text(verbatim: strings("list.separator", "", ""))
                            .foregroundStyle(palette.secondaryText)
                        Text("\(title)\(comma)\(text)").sourceFont(14)
                    }
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier(offline ? "sourceOfflineBanner" : "sourceStaleBanner")
            Spacer(minLength: 0)
            let signsIn = session.serverFailures[folder.sourceId].map {
                if case .addressChanged = $0 { true } else { false }
            } ?? false
            Button {
                if signsIn { session.signIn(for: model) } else { session.retry(model) }
            } label: {
                Text(verbatim: strings(signsIn ? "signInAgain" : "retry"))
                    .sourceFont(14, .semibold)
                    .foregroundStyle(palette.lampText)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("sourceRetry")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, layout == .phone ? 12 : 2)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .padding(.horizontal, layout == .phone ? 20 : 26)
        .padding(.top, layout == .phone ? 0 : 4)
        .padding(.bottom, 8)
    }

    private var tableHeader: some View {
        let columns = layout.columns
        return HStack(spacing: columns.spacing) {
            Color.clear.frame(width: layout.thumbWidth, height: 1)
            sortButton(.name, "column.name").frame(maxWidth: .infinity, alignment: .leading)
            sortButton(.size, "column.size").frame(width: columns.size, alignment: .leading)
            sortButton(.modified, "column.date").frame(width: columns.date, alignment: .leading)
            sortButton(.duration, "column.duration").frame(width: columns.length, alignment: .leading)
            Color.clear.frame(width: 18, height: 1)
        }
        .padding(.horizontal, layout == .mac ? 20 : 28)
        .frame(height: layout == .mac ? 32 : 44)
        .overlay(alignment: .bottom) { Rectangle().fill(palette.hairline).frame(height: 0.5) }
    }

    private func sortButton(_ field: FolderSortField, _ key: String) -> some View {
        let active = session.order.field == field
        return Button {
            session.preferences.sort(by: field)
        } label: {
            HStack(spacing: 3) {
                Text(verbatim: strings(key)).font(.system(size: 13, weight: active ? .semibold : .regular))
                if active {
                    Image(systemName: "chevron.down")
                        .font(.system(size: 8, weight: .bold))
                        .rotationEffect(.degrees(session.order.descending ? 180 : 0))
                }
            }
            .foregroundStyle(active ? palette.text : palette.dimText)
            .frame(minWidth: 44, minHeight: layout == .mac ? 28 : 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(active ? .isSelected : [])
        .accessibilityIdentifier("sourceSort-\(field.rawValue)")
    }

    // MARK: Content

    private var message: FolderMessage? {
        let source = session.store.state.source(folder.sourceId)
        let sourceName = source.map(strings.sourceName) ?? ""
        switch model.phase {
        case .loading:
            return nil
        case .failed(let error):
            return FolderMessage(error: error, folder: folder, source: source, session: session)
        case .loaded:
            switch model.problem {
            case .wrongPassword:
                return FolderMessage(error: .wrongPassword, folder: folder, source: source, session: session)
            case .permissionDenied:
                return FolderMessage(error: .permissionDenied(account: source?.username), folder: folder, source: source, session: session)
            case .notFound:
                return FolderMessage(error: .notFound, folder: folder, source: source, session: session)
            case .certificateChanged, .certificateUntrusted:
                return FolderMessage(
                    icon: "exclamationmark.shield", title: strings("msg.certificate", sourceName),
                    text: strings("msg.certificate.text"), actions: [.retry, .up]
                )
            default:
                break
            }
            guard let snapshot = model.snapshot, snapshot.complete, snapshot.entries.isEmpty else { return nil }
            if snapshot.hiddenOtherCount > 0 {
                return FolderMessage(
                    icon: "folder", title: strings("msg.empty"), text: strings.hiddenFiles(snapshot.hiddenOtherCount),
                    actions: [.showAll]
                )
            }
            return FolderMessage(icon: "folder", title: strings("msg.blank"), text: "", actions: [.up])
        }
    }

    @ViewBuilder
    private var content: some View {
        if let message {
            FolderMessageView(message: message, strings: strings, palette: palette, lift: layout == .phone ? 56 : 0) { action in
                switch action {
                case .retry: session.retry(model)
                case .up: session.goUp()
                case .showAll: session.showAll = true
                case .switchAccount: session.switchAccount(for: model)
                case .signIn: session.signIn(for: model)
                }
            }
        } else if model.showsSkeleton {
            FolderSkeleton(text: strings("loading", session.title(of: route)), palette: palette, layout: layout)
        } else {
            FolderListView(page: page, session: session, layout: layout, mode: mode)
        }
    }

    // MARK: Preview

    private var preview: some View {
        ScrollView {
            if let entry = model.entries.first(where: { $0.id == selection }) {
                FolderPreview(entry: entry, model: model, session: session, palette: palette)
            }
        }
        .frame(width: 270)
        .overlay(alignment: .leading) { Rectangle().fill(palette.hairline).frame(width: 0.5) }
        .accessibilityIdentifier("sourcePreview")
    }
}

/// The prototype's sort mark: an arrow down beside three lines, each shorter
/// than the one above. An image, because a Mac menu button shows nothing else.
private enum SortIcon {
    static let image = Image(size: CGSize(width: 24, height: 24)) { context in
        var path = Path()
        func line(_ points: (CGFloat, CGFloat)...) {
            path.addLines(points.map { CGPoint(x: $0.0, y: $0.1) })
        }
        line((7, 5), (7, 19))
        line((4, 16), (7, 19), (10, 16))
        line((13.5, 7), (20, 7))
        line((13.5, 12), (18.1, 12))
        line((13.5, 17), (16.1, 17))
        context.stroke(path, with: .foreground, style: StrokeStyle(lineWidth: 1.8, lineCap: .round, lineJoin: .round))
    }
}

/// The Mac's right-hand column about the selected entry.
struct FolderPreview: View {
    let entry: FolderEntry
    let model: FolderModel
    let session: SourcesSession
    let palette: VeloxPalette

    private var strings: SourcesStrings { session.strings }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            FolderThumb(entry: entry, palette: palette, radius: 12, iconScale: 1.9)
            Text(verbatim: FileNameParts.wrappable(entry.name))
                .sourceFont(14, .semibold)
                .foregroundStyle(palette.text)
                .padding(.top, 14)
            if !subtitle.isEmpty {
                Text(verbatim: subtitle)
                    .sourceFont(13, style: .footnote)
                    .foregroundStyle(palette.dimText)
                    .padding(.top, 3)
            }
            if !entry.isFolder {
                FileFactsList(rows: rows, palette: palette).padding(.top, 14)
            }
            if entry.isPlayable {
                HStack(spacing: 10) {
                    Button {
                        session.play(entry, in: model, resume: true)
                    } label: {
                        Label(strings(entry.resumeMs != nil ? "menu.resume" : "menu.play"), systemImage: "play.fill")
                            .sourceFont(14, .semibold)
                            .foregroundStyle(VeloxPalette.lampInk)
                            .padding(.horizontal, 15)
                            .frame(minHeight: 36)
                            .background(palette.lamp, in: Capsule(style: .circular))
                    }
                    .buttonStyle(.plain)
                    if session.capabilities.moviePage, let movie = entry.movieId {
                        Button {
                            session.onShowMovie(movie)
                        } label: {
                            Text(verbatim: strings("menu.moviePage"))
                                .sourceFont(14, .semibold)
                                .foregroundStyle(palette.text)
                                .padding(.horizontal, 15)
                                .frame(minHeight: 36)
                                .background(palette.raisedSurface, in: Capsule(style: .circular))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.top, 18)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(.horizontal, 18)
        .padding(.vertical, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var subtitle: String {
        if entry.isFolder { return strings.summary(model.summaries[entry.path]) }
        if let title = entry.title { return title }
        return strings(entry.isPlayable ? "preview.unmatched" : "preview.cannotPlay")
    }

    private var rows: [(label: String, value: String)] {
        let details = session.details(entry)
        let tags = strings.badges(entry, details: nil)
        return [
            ("info.size", strings.size(entry)),
            ("info.duration", strings.duration(entry)),
            ("info.picture", tags.isEmpty ? details?.video ?? "" : strings.joined(tags)),
            ("info.subtitle", details?.subtitle ?? ""),
            ("info.date", entry.modifiedAtEpochSec.map { SourceFormat.isoDate($0) } ?? ""),
            ("info.progress", entry.isSeen ? strings("watched") : strings.resume(entry)),
        ]
        .filter { !$0.1.isEmpty }
        .map { (strings($0.0), $0.1) }
    }
}
