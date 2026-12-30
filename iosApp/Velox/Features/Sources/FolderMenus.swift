// Long-press and right-click menus, and the file information panel.
import SwiftUI

/// Menu items of one entry, in the prototype's order.
struct EntryMenuItems: View {
    let entry: FolderEntry
    let model: FolderModel
    let session: SourcesSession
    let showInfo: () -> Void

    private var strings: SourcesStrings { session.strings }
    private var capabilities: SourcesCapabilities { session.capabilities }
    private var folder: FolderRef { FolderRef(sourceId: model.folder.sourceId, path: entry.path) }

    var body: some View {
        if entry.isFolder {
            folderItems
        } else if !entry.isPlayable {
            item("menu.info", "info.circle", showInfo)
        } else {
            videoItems
        }
    }

    @ViewBuilder
    private var folderItems: some View {
        item("menu.playAll", "play") { session.playAll(folder) }
        Divider()
        if capabilities.pin {
            item(session.isPinned(folder) ? "menu.unpin" : "menu.pin", "pin") { session.togglePin(folder) }
        }
        if capabilities.libraryMembership {
            item(entry.inLibrary == true ? "menu.removeLibrary" : "menu.addLibrary", "square.grid.2x2") {
                session.setInLibrary(entry.inLibrary != true, folder: folder)
            }
        }
        if capabilities.scan {
            item("menu.rescan", "arrow.clockwise") { session.rescan(folder) }
        }
        if capabilities.markWatched {
            Divider()
            item("menu.markAll", "checkmark") { session.markAllWatched(folder) }
        }
    }

    @ViewBuilder
    private var videoItems: some View {
        item(entry.resumeMs != nil ? "menu.resume" : "menu.play", "play") {
            session.play(entry, in: model, resume: true)
        }
        if entry.offersPlayFromStart {
            item("menu.playStart", "arrow.clockwise") { session.play(entry, in: model, resume: false) }
        }
        Divider()
        if capabilities.markWatched {
            item(entry.isSeen ? "menu.markUnwatched" : "menu.markWatched", "checkmark") {
                session.setWatched(!entry.isSeen, entry: entry, in: model.folder)
            }
        }
        if capabilities.moviePage, let movie = entry.movieId {
            item("menu.moviePage", "film") { session.onShowMovie(movie) }
        }
        item("menu.info", "info.circle", showInfo)
    }

    private func item(_ key: String, _ icon: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label { Text(verbatim: strings(key)) } icon: { Image(systemName: icon) }
        }
    }
}

/// The preview lifted by a long press: picture, full name and one line.
struct EntryMenuPreview: View {
    let info: EntryInfo
    let palette: VeloxPalette

    var body: some View {
        HStack(spacing: 12) {
            FolderThumb(entry: info.entry, palette: palette, radius: 10).frame(width: 96)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: FileNameParts.wrappable(info.entry.name))
                    .sourceFont(14, .semibold)
                    .foregroundStyle(palette.text)
                Text(verbatim: line)
                    .sourceFont(12, style: .caption)
                    .foregroundStyle(palette.dimText)
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(16)
        .frame(width: 320)
        .background(palette.sheet)
    }

    private var line: String {
        if info.entry.isFolder { return info.folderDetail }
        return info.strings.joined([info.entry.title ?? "", info.strings.size(info.entry), info.strings.duration(info.entry)])
    }
}

/// Label and value pairs of a file.
struct FileFactsList: View {
    let rows: [(label: String, value: String)]
    let palette: VeloxPalette
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if typeSize.isAccessibilitySize {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(rows, id: \.label) { row in
                    VStack(alignment: .leading, spacing: 0) {
                        label(row.label)
                        value(row.value)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        } else {
            // 24 points from one line to the next.
            Grid(alignment: .topLeading, horizontalSpacing: 14, verticalSpacing: 6) {
                ForEach(rows, id: \.label) { row in
                    GridRow {
                        label(row.label)
                        value(row.value)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        }
    }

    private func label(_ text: String) -> some View {
        Text(verbatim: text).sourceFont(13, style: .footnote).foregroundStyle(palette.dimText)
            .frame(minHeight: 19)
    }

    private func value(_ text: String) -> some View {
        Text(verbatim: text)
            .sourceFont(13, style: .footnote)
            .monospacedDigit()
            .foregroundStyle(palette.text)
            .fixedSize(horizontal: false, vertical: true)
            .frame(minHeight: 19)
    }
}

/// Contents of the file information panel.
struct FileInfoPanel: View {
    let entry: FolderEntry
    let location: String
    let session: SourcesSession
    let palette: VeloxPalette

    private var strings: SourcesStrings { session.strings }

    var rows: [(label: String, value: String)] {
        let details = session.details(entry)
        var rows: [(String, String)] = [
            ("info.location", location),
            ("info.size", strings.size(entry)),
            ("info.duration", strings.duration(entry)),
            ("info.video", details?.video ?? ""),
            ("info.audio", details?.audio ?? ""),
            ("info.subtitle", details?.subtitle ?? ""),
            ("info.modified", entry.modifiedAtEpochSec.map { SourceFormat.isoDate($0) } ?? ""),
        ]
        if entry.category == .video, !entry.isAudio {
            rows.append(("info.matched", entry.title ?? strings("info.unmatched")))
        }
        return rows.filter { !$0.1.isEmpty }.map { (strings($0.0), $0.1) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: strings("menu.info"))
                .sourceFont(17, .semibold, style: .headline)
                .foregroundStyle(palette.text)
                .accessibilityAddTraits(.isHeader)
            Text(verbatim: FileNameParts.wrappable(entry.name))
                .sourceFont(14)
                .foregroundStyle(palette.text)
                .fixedSize(horizontal: false, vertical: true)
            FileFactsList(rows: rows, palette: palette)
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.sheet2, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("sourceFileInfo")
    }
}

/// From below on a phone, beside the row on iPad and Mac.
struct FileInfoPresentation: ViewModifier {
    @Binding var isPresented: Bool
    let entry: FolderEntry
    let location: String
    let session: SourcesSession
    let layout: FolderLayout
    @Environment(\.colorScheme) private var colorScheme

    /// The panel is as tall as what it says.
    @State private var height: CGFloat = 420

    private var palette: VeloxPalette { .palette(for: colorScheme) }

    func body(content: Content) -> some View {
        if layout == .phone {
            content.sheet(isPresented: $isPresented) {
                ScrollView { panel }
                    .scrollBounceBehavior(.basedOnSize)
                    .presentationDetents([.height(height)])
                    .presentationDragIndicator(.visible)
                    .presentationBackground(palette.sheet)
                    .environment(\.colorScheme, colorScheme)
            }
        } else {
            content.popover(isPresented: $isPresented) {
                ScrollView { panel }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(width: 340, height: height)
                    .environment(\.colorScheme, colorScheme)
            }
        }
    }

    private var panel: some View {
        FileInfoPanel(entry: entry, location: location, session: session, palette: palette)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = $0 }
    }
}
