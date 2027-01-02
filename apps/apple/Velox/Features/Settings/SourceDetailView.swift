// One source: what is wrong with it, its name and connection, its folders in
// the library, its scans, and removing it.
import SwiftUI
import UniformTypeIdentifiers

struct SourceDetailView: View {
    let id: UInt64
    var top: CGFloat = 7
    var leading: CGFloat = 20
    var trailing: CGFloat = 20
    let back: () -> Void

    @Environment(AppModel.self) private var app
    @State private var model: SourceDetailModel?

    var body: some View {
        // Not a `Group`: its modifiers go to each child, so the task below
        // would be cancelled as soon as the placeholder made way for the page.
        ZStack {
            if let model {
                SourceDetailContent(model: model, top: top, leading: leading, trailing: trailing, back: back)
            } else {
                Color.clear
            }
        }
        .task {
            guard model == nil, let setup = app.sources.setupClient else { return }
            app.sources.store.start()
            let model = SourceDetailModel(id: id, store: app.sources.store, setup: setup, locale: app.locale,
                names: app.sources.names)
            self.model = model
            await model.load()
            guard let action = SettingsStart.initial.action else { return }
            // The source list may still be on its way.
            for _ in 0..<50 where model.source == nil {
                try? await Task.sleep(for: .milliseconds(100))
            }
            open(action, in: model)
        }
    }

    /// Screenshots open a dialog or sheet of the page.
    private func open(_ action: String?, in model: SourceDetailModel) {
        switch action {
        case "connection": model.editConnection()
        case "folders": model.changeFolders()
        case "certificate": model.showCertificate()
        case "remove": model.confirmingRemoval = true
        default: break
        }
    }
}

private struct SourceDetailContent: View {
    @Bindable var model: SourceDetailModel
    let top: CGFloat
    let leading: CGFloat
    let trailing: CGFloat
    let back: () -> Void

    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme
    @State private var renaming = false
    @State private var name = ""
    @State private var picksFolder = false

    private var strings: SettingsStrings { model.strings }
    private var palette: VeloxPalette { .palette(for: colorScheme) }

    var body: some View {
        SettingsPage(top: top, leading: leading, trailing: trailing) {
            if let source = model.source {
                header(source)
                if let problem = shownProblem { banner(problem) }
                connection(source)
                folders
                // Servers keep their own catalogue; there is nothing to scan.
                if !source.kind.isMediaServer { scans(source) }
                SettingsGroup {
                    Button {
                        model.confirmingRemoval = true
                    } label: {
                        SettingsRow(title: strings("remove"), tint: danger)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("sourceRemove")
                }
            }
        }
        .veloxToast($model.toast, palette: palette)
        .overlay { certificate }
        .alert(strings("rename.title"), isPresented: $renaming) {
            TextField(strings("name"), text: $name)
                .accessibilityIdentifier("renameField")
            Button(strings("cancel"), role: .cancel) {}
            Button(strings("save")) { model.rename(name) }
                .disabled(SourceSetupRules.trimmed(name).isEmpty)
        }
        .alert(
            strings("remove.title", model.source.map(app.sources.strings.sourceName) ?? ""),
            isPresented: $model.confirmingRemoval
        ) {
            Button(strings("cancel"), role: .cancel) {}
            Button(strings("remove.confirm"), role: .destructive) { model.remove() }
        } message: {
            Text(verbatim: strings.removalText(
                items: model.source?.libraryItemCount ?? 0, server: model.isServer))
        }
        .fileImporter(isPresented: $picksFolder, allowedContentTypes: [.folder]) { result in
            if case .success(let url) = result { model.relocate(to: url) }
        }
        .modifier(SourceSetupSheet(model: model, session: app.sources))
        .onChange(of: model.removed) { _, removed in
            guard removed else { return }
            app.sources.leave(source: model.id)
            back()
        }
    }

    /// A server that moved may still count as online until the next request.
    private var shownProblem: SourceProblem? {
        if case .addressChanged = model.serverFailure { return model.problem ?? .offline }
        return model.problem
    }

    private var danger: Color { Color(hex: palette.isLight ? 0xB3261E : 0xFF7A6B) }

    private func header(_ source: SourceItem) -> some View {
        #if os(macOS)
        let size: CGFloat = 17
        #else
        let size: CGFloat = UIDevice.current.userInterfaceIdiom == .phone ? 24 : 17
        #endif
        return SettingsHeader(
            title: app.sources.strings.sourceName(source), size: size, glass: false,
            backLabel: strings("back.sources"), back: back
        )
        .padding(.bottom, 10)
    }

    private func banner(_ problem: SourceProblem) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 17))
                    .foregroundStyle(palette.lampText)
                    .accessibilityHidden(true)
                Text(verbatim: strings.problem(problem, server: model.isServer, failure: model.serverFailure))
                    .sourceFont(14)
                    .foregroundStyle(palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("sourceProblem")
            }
            if let title = strings.fix(problem, server: model.isServer, failure: model.serverFailure) {
                Button {
                    fix(problem)
                } label: {
                    HStack(spacing: 8) {
                        if model.isReconnecting { ProgressView().controlSize(.small) }
                        Text(verbatim: title).sourceFont(15, .semibold)
                    }
                    .foregroundStyle(VeloxPalette.lampInk)
                    .padding(.horizontal, 20)
                    .frame(minHeight: 44)
                    .background(palette.lamp, in: Capsule(style: .circular))
                    .contentShape(Capsule(style: .circular))
                }
                .buttonStyle(.plain)
                .disabled(model.isReconnecting)
                .padding(.leading, 30)
                .accessibilityIdentifier("sourceFix")
            }
        }
        .padding(16)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .padding(.bottom, 12)
    }

    private func fix(_ problem: SourceProblem) {
        if model.isServer, case .addressChanged = model.serverFailure { return model.editConnection() }
        switch problem {
        case .offline: model.reconnect()
        case .wrongPassword: model.editConnection()
        case .certificateUntrusted, .certificateChanged: model.showCertificate()
        case .folderGone: picksFolder = true
        case .keychain: break
        }
    }

    private func connection(_ source: SourceItem) -> some View {
        SettingsGroup(top: 0) {
            Button {
                name = source.name
                renaming = true
            } label: {
                SettingsRow(title: strings("name")) {
                    SettingsValue(text: app.sources.strings.sourceName(source))
                }
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("sourceName")
            if source.kind != .local {
                connectionRow("address", value: source.displayAddress)
                connectionRow("username", value: source.username ?? "")
                connectionRow("password", value: "")
            }
            if source.kind.isMediaServer {
                Button {
                    model.reconnect()
                } label: {
                    SettingsRow(title: strings("fix.reconnect"), tint: palette.lampText)
                }
                .buttonStyle(.plain)
                .disabled(model.isReconnecting)
                .accessibilityIdentifier("sourceReconnect")
            }
        }
    }

    private func connectionRow(_ key: String, value: String) -> some View {
        Button {
            model.editConnection()
        } label: {
            let address = key == "address"
            SettingsRow(title: strings(key), shortTitle: address) {
                SettingsValue(text: value, singleLine: address)
            }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("source-\(key)")
    }

    private var folders: some View {
        SettingsGroup(title: strings(model.isServer ? "libraries" : "folders")) {
            if let rules = model.rules {
                let included = LibraryRules.included(rules)
                if included.isEmpty {
                    SettingsRow(title: strings(model.isServer ? "libraries.none" : "folders.none"))
                }
                ForEach(included, id: \.path) { rule in
                    SettingsRow(title: model.folderName(rule.path)) {
                        SettingsValue(text: model.isServer ? "" : strings.folderRule(rule), arrow: false)
                    }
                    .accessibilityElement(children: .combine)
                }
                Button {
                    model.changeFolders()
                } label: {
                    SettingsRow(title: strings(model.isServer ? "libraries.change" : "folders.change"), tint: palette.lampText)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("sourceFolders")
            } else {
                ProgressView().frame(maxWidth: .infinity, minHeight: settingsRowHeight)
            }
        }
    }

    private func scans(_ source: SourceItem) -> some View {
        SettingsGroup(title: strings("scan")) {
            Toggle(isOn: Binding(get: { model.checkOnOpen }, set: { model.setCheckOnOpen($0) })) {
                Text(verbatim: strings("checkOnOpen"))
                    .sourceFont(15, .medium)
                    .foregroundStyle(palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .toggleStyle(SettingsSwitchStyle())
            .accessibilityIdentifier("sourceCheckOnOpen")
            TimelineView(.periodic(from: .now, by: 60)) { context in
                SettingsRow(title: strings("scan.last"), valueFirst: true) {
                    SettingsValue(
                        text: strings.lastScan(
                            source, scan: model.scan, added: model.store.state.added[source.id],
                            now: context.date),
                        arrow: false)
                }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("sourceLastScan")
            }
            Button {
                if model.isScanning { model.stopScan() } else { model.rescan() }
            } label: {
                SettingsRow(title: strings(model.isScanning ? "scan.stop" : "scan.now"), tint: palette.lampText)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("sourceScan")
        }
    }

    @ViewBuilder
    private var certificate: some View {
        if let prompt = model.certificatePrompt {
            CertificateDialog(
                prompt: prompt, locale: app.locale, trust: { model.trustCertificate() },
                cancel: { model.certificatePrompt = nil })
        }
    }
}

/// The design's switch inside a row of a group.
private struct SettingsSwitchStyle: ToggleStyle {
    @Environment(\.colorScheme) private var colorScheme

    func makeBody(configuration: Configuration) -> some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(spacing: 13) {
                configuration.label
                Capsule(style: .circular)
                    .fill(configuration.isOn ? palette.lampFill : palette.faintText)
                    .frame(width: 50, height: 30)
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        Circle()
                            .fill(configuration.isOn ? palette.knob : .white)
                            .frame(width: 24, height: 24)
                            .padding(3)
                    }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(minHeight: settingsRowHeight)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }
        }
    }
}

extension SourcesSession {
    /// Goes back to the source list when the Sources tab is inside a source
    /// that no longer exists.
    func leave(source: UInt64) {
        if usesStack {
            if path.contains(where: { $0.sourceId == source }) { path = [] }
        } else if current.sourceId == source {
            open(.home)
        }
    }
}

/// The sheets of a source's settings: its connection and its folders.
struct SourceSetupSheet: ViewModifier {
    @Bindable var model: SourceDetailModel
    let session: SourcesSession

    func body(content: Content) -> some View {
        content.sheet(item: $model.sheet) { setup in
            AddSourceSheet(
                model: setup, session: session, openFile: {},
                onFinish: { model.finishSheet($0) }
            )
            .interactiveDismissDisabled(setup.hasContent || setup.isSaving)
            .onDisappear { setup.discard() }
            #if os(iOS)
            .presentationDragIndicator(.hidden)
            #endif
        }
    }
}
