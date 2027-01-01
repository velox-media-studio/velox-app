// Which folders go into the library, and the picker for any other folder.
import SwiftUI

struct AddSourceFoldersView: View {
    let model: SourceSetupModel
    @Environment(\.addSourceStrings) private var strings
    @Environment(\.dynamicTypeSize) private var typeSize
    @SheetStyle private var style

    private var settings: SettingsStrings { SettingsStrings(locale: strings.locale) }

    var body: some View {
        @Bindable var model = model
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: strings(model.picksLibraries ? "libraries.text" : "folders.text", model.sourceName))
                .addSourceNote(style)
                .padding(.bottom, 12)
            list
            status
            if model.hasNoUsableLibrary {
                Text(verbatim: strings("libraries.none"))
                    .addSourceNote(style, color: style.palette.lampText)
                    .padding(.top, 10)
                    .accessibilityIdentifier("addNoLibraries")
            }
            if let problem = model.problem {
                Text(verbatim: strings.message(problem))
                    .addSourceNote(style, color: style.danger)
                    .padding(.top, 14)
                    .accessibilityIdentifier("addError")
            }
            if model.showsAddButton {
                Button {
                    model.save(includingFolders: true)
                } label: {
                    HStack(spacing: 8) {
                        if model.isSaving { ProgressView().controlSize(.small) }
                        Text(verbatim: model.repicking ? settings("folders.save")
                            : model.picksLibraries ? strings.addLibraries(model.pickedCount)
                            : strings.startScan(model.pickedCount))
                    }
                }
                .buttonStyle(AddSourceButtonStyle())
                .disabled((model.repicking ? !model.repickChanged : model.pickedCount == 0) || model.isSaving)
                .padding(.top, 14)
                .accessibilityIdentifier("addStartScan")
            }
            if !model.repicking {
                Button(strings("folders.skip")) { model.save(includingFolders: false) }
                    .buttonStyle(AddSourceButtonStyle(kind: .quiet))
                    .disabled(model.isSaving)
                    .padding(.top, 8)
                    .accessibilityIdentifier("addSkip")
            }
        }
        .alert(settings("folders.remove.title"), isPresented: $model.confirmingRemoval) {
            Button(strings("cancel"), role: .cancel) {}
            Button(settings("folders.remove.confirm"), role: .destructive) {
                model.saveRemovingFolders()
            }
        } message: {
            Text(verbatim: settings("folders.remove.text"))
        }
    }

    private var list: some View {
        VStack(spacing: 0) {
            if model.suggestions == .loading {
                ForEach(0..<4, id: \.self) { index in
                    if index > 0 { separator }
                    skeleton
                }
                separator
            }
            ForEach(Array(model.folders.enumerated()), id: \.element.id) { index, folder in
                if index > 0 { separator }
                row(folder)
            }
            // A server's libraries are all there is to pick from.
            if !model.picksLibraries {
                if !model.folders.isEmpty { separator }
                other
            }
        }
        .addSourceCard(style)
        .disabled(model.isSaving)
    }

    private var separator: some View {
        Rectangle().fill(style.palette.hairline).frame(height: 0.5).padding(.leading, 52)
    }

    @ViewBuilder
    private var status: some View {
        switch model.suggestions {
        case .loading:
            Text(verbatim: strings("folders.loading")).addSourceNote(style).padding(.top, 8)
        case .loaded(complete: false):
            Text(verbatim: strings("folders.incomplete"))
                .addSourceNote(style)
                .padding(.top, 8)
                .accessibilityIdentifier("addIncomplete")
        case .loaded:
            EmptyView()
        case .failed:
            HStack {
                Text(verbatim: strings("folders.failed")).addSourceNote(style)
                Button(strings("folders.retry")) { model.loadSuggestions() }
                    .buttonStyle(AddSourceButtonStyle(kind: .plain, fills: false))
            }
            .padding(.top, 8)
        }
    }

    private var skeleton: some View {
        HStack(spacing: 14) {
            RoundedRectangle(cornerRadius: 7).fill(style.quietFill).frame(width: 24, height: 24)
            VStack(alignment: .leading, spacing: 7) {
                Capsule(style: .circular).fill(style.quietFill).frame(width: 140, height: 12)
                Capsule(style: .circular).fill(style.quietFill).frame(width: 80, height: 10)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 60)
        .accessibilityHidden(true)
    }

    private func row(_ folder: SetupFolder) -> some View {
        let locked = folder.locked
        let picked = model.isPicked(folder.path)
        let covered = model.isCovered(folder.path)
        let caption = locked ? strings(folder.isLibrary ? "libraries.locked" : "folders.locked")
            : folder.isLibrary ? folder.counts.map { strings.libraryCounts($0, kind: model.folderKind(folder.path)) } ?? ""
            : covered ? strings("folders.covered")
            : folder.counts.map { strings.counts($0) } ?? ""
        let showsMenu = picked && !covered && !folder.isLibrary
        // With large text the menu goes under the name.
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
        return layout {
            Button {
                model.toggle(folder.path)
            } label: {
                HStack(spacing: 14) {
                    AddSourceCheckbox(checked: picked, locked: locked)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(verbatim: folder.title(strings))
                            .sourceFont(15, .medium)
                            .foregroundStyle(locked || covered ? style.noteText : style.palette.text)
                            .fixedSize(horizontal: false, vertical: true)
                        if !caption.isEmpty { Text(verbatim: caption).addSourceNote(style) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .frame(minHeight: 58)
                .contentShape(Rectangle())
            }
            .buttonStyle(AddSourceRowStyle())
            .disabled(locked || covered)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: folder.title(strings)))
            .accessibilityValue(Text(verbatim: caption))
            .accessibilityAddTraits(picked ? [.isButton, .isToggle, .isSelected] : [.isButton, .isToggle])
            .accessibilityIdentifier("addFolder-\(folder.path)")
            if showsMenu {
                kindMenu(folder)
                    .padding(.trailing, 12)
                    .padding(.leading, typeSize.isAccessibilitySize ? 52 : 0)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func kindMenu(_ folder: SetupFolder) -> some View {
        let kind = model.folderKind(folder.path)
        return Menu {
            Picker(
                strings("kind.label"),
                selection: Binding(get: { kind }, set: { model.setFolderKind($0, path: folder.path) })
            ) {
                ForEach([FolderKind.auto, .movie, .show], id: \.self) { option in
                    Text(verbatim: strings.folderKind(option)).tag(option)
                }
            }
        } label: {
            HStack(spacing: 6) {
                Text(verbatim: strings.folderKind(kind)).sourceFont(14)
                Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold))
            }
            .foregroundStyle(style.palette.text)
            .padding(.horizontal, 13)
            .frame(minHeight: 36)
            .background(style.quietFill, in: Capsule(style: .circular))
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .fixedSize()
        .accessibilityLabel(Text(verbatim: strings("kind.label")))
        .accessibilityValue(Text(verbatim: strings.folderKind(kind)))
        .accessibilityIdentifier("addFolderKind-\(folder.path)")
    }

    private var other: some View {
        Button {
            model.openBrowser()
        } label: {
            HStack(spacing: 14) {
                Image(systemName: "folder.badge.plus")
                    .font(.system(size: 17))
                    .foregroundStyle(style.palette.lampText)
                    .frame(width: 24)
                Text(verbatim: strings("folders.other"))
                    .sourceFont(15, .medium)
                    .foregroundStyle(style.palette.text)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(style.palette.faintText)
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 54)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("addOtherFolder")
    }
}

struct AddSourceCheckbox: View {
    let checked: Bool
    var locked = false
    @SheetStyle private var style

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 7, style: .continuous)
        ZStack {
            if locked {
                Image(systemName: "lock")
                    .font(.system(size: 13))
                    .foregroundStyle(style.palette.dimText)
            } else if checked {
                shape.fill(style.palette.lampFill)
                Image(systemName: "checkmark")
                    .font(.system(size: 12, weight: .bold))
                    .foregroundStyle(VeloxPalette.lampInk)
            } else {
                shape.strokeBorder(style.palette.faintText, lineWidth: 1.5)
            }
        }
        .frame(width: 24, height: 24)
        .accessibilityHidden(true)
    }
}

/// One level of the source at a time; any folder on the way can be checked.
struct AddSourceBrowserView: View {
    let model: SourceSetupModel
    @Environment(\.addSourceStrings) private var strings
    @SheetStyle private var style

    var body: some View {
        if let browser = model.browser {
            VStack(alignment: .leading, spacing: 0) {
                if !browser.path.isEmpty {
                    Text(verbatim: browser.path.split(separator: "/").joined(separator: " / "))
                        .addSourceNote(style)
                        .padding(.bottom, 10)
                }
                VStack(spacing: 0) {
                    if browser.path.isEmpty {
                        row(path: "", name: model.sourceName, title: strings("browse.whole"), opens: false)
                    }
                    ForEach(browser.folders) { folder in
                        Rectangle().fill(style.palette.hairline).frame(height: 0.5).padding(.leading, 52)
                        row(path: folder.path, name: folder.name, title: folder.name, opens: true)
                    }
                }
                .addSourceCard(style)
                if browser.loading {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 16)
                } else if let problem = browser.problem {
                    Text(verbatim: strings(problem == .denied ? "browse.denied" : "browse.failed"))
                        .addSourceNote(style)
                        .padding(.top, 12)
                } else if browser.folders.isEmpty {
                    Text(verbatim: strings("browse.empty")).addSourceNote(style).padding(.top, 12)
                }
                Button(strings("browse.done")) { model.closeBrowser() }
                    .buttonStyle(AddSourceButtonStyle())
                    .padding(.top, 16)
                    .accessibilityIdentifier("addBrowseDone")
            }
        }
    }

    private func row(path: String, name: String, title: String, opens: Bool) -> some View {
        let locked = model.isLocked(path)
        let covered = model.isCovered(path)
        let picked = model.isPicked(path)
        let caption = locked ? strings("folders.locked") : covered ? strings("folders.covered") : ""
        return HStack(spacing: 0) {
            Button {
                model.toggleBrowsed(path: path, name: name)
            } label: {
                HStack(spacing: 14) {
                    AddSourceCheckbox(checked: picked, locked: locked)
                    if !opens { label(title, caption) }
                }
                .padding(.horizontal, 14)
                .frame(maxWidth: opens ? nil : .infinity, minHeight: 56, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(AddSourceRowStyle())
            .disabled(locked || covered)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: title))
            .accessibilityValue(Text(verbatim: caption))
            .accessibilityAddTraits(picked ? [.isButton, .isToggle, .isSelected] : [.isButton, .isToggle])
            .accessibilityIdentifier("addPick-\(path)")
            if opens {
                Button {
                    model.browse(path)
                } label: {
                    HStack {
                        label(title, caption)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(style.palette.faintText)
                    }
                    .padding(.trailing, 14)
                    .padding(.vertical, 8)
                    .frame(maxWidth: .infinity, minHeight: 56)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityAddTraits(.isButton)
                .accessibilityLabel(Text(verbatim: strings("browse.open", title)))
                .accessibilityIdentifier("addOpen-\(path)")
            }
        }
    }

    private func label(_ title: String, _ caption: String) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(verbatim: title)
                .sourceFont(15, .medium)
                .foregroundStyle(style.palette.text)
                .fixedSize(horizontal: false, vertical: true)
            if !caption.isEmpty { Text(verbatim: caption).addSourceNote(style) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
