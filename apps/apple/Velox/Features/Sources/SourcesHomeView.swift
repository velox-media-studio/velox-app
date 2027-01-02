// "All sources": pinned folders and the source list, and the page that lists
// the local folders.
import SwiftUI

struct SourcesHomeView: View {
    let session: SourcesSession
    var openSettings: (() -> Void)? = nil
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var strings: SourcesStrings { session.strings }
    private var state: SourcesState { session.store.state }
    #if os(macOS)
    private let isMac = true
    #else
    private let isMac = false
    #endif

    var body: some View {
        GeometryReader { proxy in
            let compact = session.usesStack
            let horizontal: CGFloat = compact ? 20 : 40
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    header.padding(.bottom, 14)
                    if session.store.loaded, state.sources.isEmpty {
                        empty.frame(minHeight: max(300, proxy.size.height - 200))
                    } else {
                        if !session.store.pins.isEmpty { pins(width: proxy.size.width) }
                        sectionTitle(strings("sources"), top: session.store.pins.isEmpty ? 4 : 23)
                        list
                    }
                }
                .padding(.horizontal, horizontal)
                .padding(.top, compact ? 7 : isMac ? 44 : 28)
                .padding(.bottom, 32)
            }
        }
        .background(palette.background)
        .task(id: session.store.pins) {
            for pin in session.store.pins { await session.resolveNames(pin) }
        }
    }

    private var header: some View {
        HStack {
            Text(verbatim: strings("title"))
                .sourceFont(32, .bold, style: .largeTitle)
                .foregroundStyle(palette.text)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("sourcesTitle")
            Spacer(minLength: 8)
            Button {
                session.startAddingSource()
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 20, weight: .medium))
                    .foregroundStyle(palette.text)
                    .frame(width: 44, height: 44)
                    .contentShape(Circle())
                    .veloxGlass(cornerRadius: 22)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text(verbatim: strings("addSource")))
            .accessibilityIdentifier("sourcesAdd")
            if let openSettings {
                SettingsGearButton(label: SettingsStrings(locale: session.locale)("title"), action: openSettings)
            }
        }
        .frame(minHeight: 44)
    }

    private var empty: some View {
        VStack(spacing: 8) {
            Image(systemName: "externaldrive")
                .font(.system(size: 34))
                .foregroundStyle(palette.lampText)
                .padding(.bottom, 8)
                .accessibilityHidden(true)
            Text(verbatim: strings("noSources"))
                .sourceFont(20, .semibold, style: .title3)
                .foregroundStyle(palette.text)
                .accessibilityIdentifier("sourcesEmpty")
            Text(verbatim: strings("noSources.text"))
                .sourceFont(14)
                .foregroundStyle(palette.dimText)
            Button {
                session.startAddingSource()
            } label: {
                Text(verbatim: strings("addSource"))
                    .sourceFont(16, .semibold, style: .headline)
                    .foregroundStyle(VeloxPalette.lampInk)
                    .padding(.horizontal, 26)
                    .frame(minHeight: 52)
                    .background(palette.lamp, in: Capsule(style: .circular))
            }
            .buttonStyle(.plain)
            .padding(.top, 18)
            .accessibilityIdentifier("sourcesOpenFile")
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
    }

    private func sectionTitle(_ text: String, top: CGFloat) -> some View {
        Text(verbatim: text)
            .sourceFont(15, .semibold, style: .headline)
            .foregroundStyle(palette.text)
            .padding(.top, top)
            .padding(.bottom, 11)
            .accessibilityAddTraits(.isHeader)
    }

    private func pins(width: CGFloat) -> some View {
        let count = typeSize.isAccessibilitySize ? 1 : session.usesStack ? 2 : width > 800 ? 4 : 3
        return VStack(alignment: .leading, spacing: 0) {
            sectionTitle(strings("pinned"), top: 4)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: count), spacing: 10) {
                ForEach(session.store.pins, id: \.self) { pin in
                    pinCard(pin)
                }
            }
        }
    }

    private func pinCard(_ pin: FolderRef) -> some View {
        let title = session.title(of: .folder(pin))
        let source = state.source(pin.sourceId).map {
            $0.kind == .local ? strings.deviceName : strings.sourceName($0)
        } ?? ""
        return Button {
            session.open(pin)
        } label: {
            HStack(spacing: 11) {
                Image(systemName: "folder")
                    .font(.system(size: 18))
                    .foregroundStyle(palette.lampText)
                    .frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: title).sourceFont(14, .semibold).foregroundStyle(palette.text)
                    Text(verbatim: source).sourceFont(12, style: .caption).foregroundStyle(palette.dimText)
                }
                .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 13)
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, minHeight: 59, alignment: .leading)
            .background(palette.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .contextMenu {
            if session.capabilities.pin {
                Button {
                    session.togglePin(pin)
                } label: {
                    Label(strings("menu.unpin"), systemImage: "pin.slash")
                }
            }
        }
        .accessibilityLabel(Text(verbatim: strings.joined([title, source, strings("pinnedMark")])))
        .accessibilityIdentifier("sourcePin-\(title)")
    }

    // MARK: Source list

    private struct Row: Identifiable {
        var id: String
        var route: SourceRoute
        var icon: String
        var name: String
        var detail: String
        /// Shown when the whole of `detail` does not fit on one line.
        var shortDetail: String
        var online: Bool
        var scan: Double?
    }

    private var rows: [Row] {
        var rows: [Row] = []
        let local = state.localSources
        if !local.isEmpty {
            let online = local.contains { $0.state == .online || $0.state == .unknown }
            rows.append(Row(
                id: "local", route: .local, icon: deviceIcon, name: strings.deviceName,
                detail: strings.joined([strings.kind(.local), strings(online ? "state.online" : "state.offline")]),
                shortDetail: strings.joined([strings.kind(.local), strings(online ? "state.online" : "state.offline")]),
                online: online
            ))
        }
        rows += state.remoteSources.map { source in
            let scan = state.scans[source.id]
            var progress: Double?
            if case .identifying(_, let done, let total, true) = scan?.phase, total > 0 {
                progress = Double(done) / Double(total)
            }
            let icon = switch source.kind {
            case .smb, .local: "externaldrive"
            case .webdav: "cloud"
            case .jellyfin, .emby, .plex: "tv"
            }
            return Row(
                id: String(source.id), route: .folder(FolderRef(sourceId: source.id)), icon: icon,
                name: strings.sourceName(source),
                detail: strings.joined([strings.kind(source.kind), strings.state(source, scan: scan)]),
                shortDetail: strings.joined([strings.kind(source.kind), strings.shortState(source, scan: scan)]),
                online: source.state == .online || source.state == .connecting, scan: progress
            )
        }
        return rows
    }

    /// One line, except at the sizes where nothing would be left of it.
    @ViewBuilder
    private func detail(_ row: Row) -> some View {
        if typeSize.isAccessibilitySize {
            Text(verbatim: row.detail).fixedSize(horizontal: false, vertical: true)
        } else {
            ViewThatFits(in: .horizontal) {
                Text(verbatim: row.detail).lineLimit(1).fixedSize()
                Text(verbatim: row.shortDetail).lineLimit(1)
            }
        }
    }

    private var deviceIcon: String {
        #if os(macOS)
        "desktopcomputer"
        #else
        UIDevice.current.userInterfaceIdiom == .pad ? "ipad" : "iphone"
        #endif
    }

    private var list: some View {
        let rows = rows
        return VStack(spacing: 0) {
            ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                Button {
                    session.cameFrom = nil
                    session.open(row.route)
                } label: {
                    sourceRow(row)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: strings.joined([row.name, row.detail])))
                .accessibilityIdentifier("source-\(row.id)")
                if index < rows.count - 1 {
                    Rectangle().fill(palette.hairline).frame(height: 0.5).padding(.leading, 16)
                }
            }
        }
        .background(palette.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
    }

    private func sourceRow(_ row: Row) -> some View {
        HStack(spacing: 13) {
            Image(systemName: row.icon)
                .font(.system(size: 19))
                .foregroundStyle(palette.dimText)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: row.name).sourceFont(15, .medium).foregroundStyle(palette.text)
                detail(row)
                    .sourceFont(13, style: .footnote)
                    .foregroundStyle(palette.dimText)
                if let progress = row.scan {
                    GeometryReader { proxy in
                        ZStack(alignment: .leading) {
                            Capsule(style: .circular).fill(palette.hairline)
                            Capsule(style: .circular).fill(palette.lampFill).frame(width: proxy.size.width * progress)
                        }
                    }
                    .frame(maxWidth: 340)
                    .frame(height: 3)
                    .padding(.top, 7)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            SourceDot(online: row.online, palette: palette)
            Image(systemName: "chevron.right")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.faintText)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 13)
        .frame(minHeight: 66)
        .contentShape(Rectangle())
    }
}

struct SourceDot: View {
    let online: Bool
    let palette: VeloxPalette

    var body: some View {
        Circle()
            .fill(online ? palette.ok : .clear)
            .overlay { if !online { Circle().strokeBorder(palette.faintText, lineWidth: 1.5) } }
            .frame(width: 8, height: 8)
            .padding(.horizontal, 4)
            .accessibilityHidden(true)
    }
}

/// The folders this device has given access to.
struct LocalFoldersView: View {
    let session: SourcesSession
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var typeSize

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var strings: SourcesStrings { session.strings }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                if session.usesStack {
                    GlassIconButton(systemName: "chevron.left", accessibilityKey: "a11y.back", palette: palette) {
                        session.goUp()
                    }
                    .accessibilityIdentifier("sourceBack")
                } else {
                    Button {
                        session.history.back()
                    } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 17, weight: .semibold))
                            .foregroundStyle(palette.text)
                            .frame(width: 44, height: 44)
                    }
                    .buttonStyle(.plain)
                    .disabled(!session.history.canGoBack)
                    .keyboardShortcut("[", modifiers: .command)
                    .accessibilityLabel(Text(verbatim: strings("historyBack")))
                }
                Text(verbatim: strings.deviceName)
                    .sourceFont(20, .bold, style: .title3)
                    .foregroundStyle(palette.text)
                    .padding(.horizontal, 8)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 2)
            .frame(minHeight: 52)
            #if os(macOS)
            .padding(.top, 39)
            #endif
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(session.store.state.localSources) { source in
                        row(
                            icon: "folder", title: strings.sourceName(source),
                            text: source.displayAddress == appFolderAddress ? strings("appFolder.text") : nil,
                            identifier: "source-\(source.id)"
                        ) {
                            session.open(FolderRef(sourceId: source.id))
                        }
                    }
                    if session.canChooseFolder {
                        row(
                            icon: "plus", title: strings("chooseFolder"), text: strings("chooseFolder.text"),
                            identifier: "sourceChooseFolder"
                        ) {
                            session.picksFolder = true
                        }
                    }
                }
                .padding(.horizontal, session.usesStack ? 12 : 18)
            }
        }
        .background(palette.background)
    }

    private func row(
        icon: String, title: String, text: String?, identifier: String, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(palette.surface)
                    .frame(width: 88, height: 49.5)
                    .overlay {
                        Image(systemName: icon).font(.system(size: 19)).foregroundStyle(palette.lampText)
                    }
                VStack(alignment: .leading, spacing: 0) {
                    Text(verbatim: title).sourceFont(15, .medium).foregroundStyle(palette.text)
                    if let text {
                        Text(verbatim: text)
                            .sourceFont(12, style: .caption)
                            .foregroundStyle(palette.dimText)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .frame(minHeight: 74)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: strings.joined([title, text ?? ""])))
        .accessibilityIdentifier(identifier)
    }
}
