// The "add source" sheet: the header, the page the flow is on, and its dialogs.
import SwiftUI
import UniformTypeIdentifiers

struct AddSourceSheet: View {
    @Bindable var model: SourceSetupModel
    let session: SourcesSession
    /// Closes the sheet and opens the file panel.
    let openFile: () -> Void
    /// Set when something other than the Sources tab shows the sheet.
    var onFinish: ((SetupOutcome) -> Void)? = nil
    var onLocalFolder: ((URL) -> Void)? = nil

    @FocusState private var focus: SetupField?
    @State private var picksFolder = false
    @State private var headerHeight: CGFloat = 0
    @State private var contentHeight: CGFloat = 0
    @State private var pinnedHeight: CGFloat = 0
    @Environment(\.colorScheme) private var colorScheme

    private var strings: SourceSetupStrings { SourceSetupStrings(locale: session.locale) }
    private var settings: SettingsStrings { SettingsStrings(locale: session.locale) }
    private var style: AddSourceStyle {
        AddSourceStyle(palette: .palette(for: colorScheme), compact: session.usesStack)
    }

    /// With the keyboard up the button would be behind it.
    private var pinsButton: Bool {
        #if os(iOS)
        model.page == .form && focus != nil
        #else
        false
        #endif
    }

    /// The sheet's own height on a phone, before it is measured and after.
    private var fittedHeight: CGFloat {
        guard contentHeight > 0 else { return 480 }
        return (headerHeight + contentHeight + pinnedHeight).rounded(.up)
    }

    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 0) {
            header
                .onGeometryChange(for: CGFloat.self, of: \.size.height) { headerHeight = $0 }
            ScrollViewReader { scroller in
                ScrollView {
                    page
                        .padding(.horizontal, horizontal)
                        .padding(.top, 4)
                        // A phone adds its own bottom margin under the sheet.
                        .padding(.bottom, style.compact ? 8 : 28)
                        .onGeometryChange(for: CGFloat.self, of: \.size.height) { contentHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: focus) { _, field in
                    guard let field else { return }
                    // After the keyboard has taken its room.
                    Task {
                        try? await Task.sleep(for: .milliseconds(350))
                        withAnimation { scroller.scrollTo(field, anchor: .center) }
                    }
                }
                .onChange(of: model.problem) { _, problem in
                    guard let problem else { return }
                    AccessibilityNotification.Announcement(strings.message(problem)).post()
                    if problem.field != .general {
                        withAnimation { scroller.scrollTo(problem.field, anchor: .center) }
                    }
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                VStack(spacing: 0) {
                    if pinsButton {
                        AddSourceConnectButton(model: model, focus: $focus)
                            .padding(.horizontal, horizontal)
                            .padding(.vertical, 10)
                            .background(pinnedBackground)
                    }
                }
                .onGeometryChange(for: CGFloat.self, of: \.size.height) { pinnedHeight = $0 }
            }
        }
        .onAppear { app.openSourceSheets += 1 }
        .onDisappear { app.openSourceSheets -= 1 }
        #if os(macOS)
        .frame(width: 560, height: min(max(contentHeight + 76, 320), model.page == .folders ? 760 : 680))
        #else
        // A centered window keeps the height it opened with, so it cannot
        // follow the pages. This is tall enough for the folder list.
        .frame(idealWidth: 560, idealHeight: 720)
        #endif
        #if os(iOS)
        // The phone's sheet shows the system's glass instead.
        .background(style.compact ? Color.clear : style.palette.sheet)
        .modifier(AddSourceSurface(floats: style.compact, height: fittedHeight, color: style.palette.sheet))
        #else
        .background(style.palette.sheet)
        #endif
        .environment(\.addSourceStrings, strings)
        .environment(\.addSourceCompact, style.compact)
        .overlay { certificate }
        .alert(strings("discard.title"), isPresented: $model.confirmingClose) {
            Button(strings("discard.keep"), role: .cancel) {}
            Button(strings("discard.drop"), role: .destructive) { model.confirmClose() }
        }
        .fileImporter(isPresented: $picksFolder, allowedContentTypes: [.folder]) { result in
            guard case .success(let url) = result else { return }
            if let onLocalFolder { onLocalFolder(url) } else { session.addLocalSource(url) }
        }
        .onChange(of: model.outcome) { _, outcome in
            guard let outcome else { return }
            session.learnLibraries(of: model, outcome)
            if let onFinish { onFinish(outcome) } else { session.finishAdding(outcome) }
        }
        .onChange(of: model.page) { focus = nil }
        .task(id: model.page) {
            guard model.page == .form, model.focusesUsername else { return }
            // A field cannot take focus while the sheet is still moving.
            try? await Task.sleep(for: .milliseconds(550))
            if !Task.isCancelled { focus = .username }
        }
        .onAppear { model.start() }
        // Back from the system's settings, where the permission may be given.
        .onReceive(NotificationCenter.default.publisher(for: LocalNetworkSettings.didReturn)) { _ in
            model.searchAgain()
        }
    }

    private var horizontal: CGFloat { style.compact ? 20 : 26 }

    /// The phone's sheet is painted by the system, so the strip behind the
    /// button takes the system's background too.
    private var pinnedBackground: AnyShapeStyle {
        style.compact ? AnyShapeStyle(.background) : AnyShapeStyle(style.palette.sheet)
    }

    private var titleSize: CGFloat {
        #if os(macOS)
        26
        #else
        22
        #endif
    }

    private var header: some View {
        HStack(spacing: 4) {
            if model.page != .choose, model.canGoBack {
                iconButton("chevron.left", label: strings("back"), identifier: "addBack") { model.back() }
                    .padding(.leading, -12)
            }
            Text(verbatim: title)
                .sourceFont(titleSize, .bold, style: .title2)
                // Like a navigation bar title, it stops growing before it
                // takes the room the page needs.
                .dynamicTypeSize(...DynamicTypeSize.accessibility1)
                .foregroundStyle(style.palette.text)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("addTitle")
            iconButton("xmark", label: strings("close"), identifier: "addClose") { model.requestClose() }
                .padding(.trailing, -10)
                .keyboardShortcut(.cancelAction)
        }
        .padding(.horizontal, horizontal)
        .padding(.top, style.compact ? 18 : 20)
        .padding(.bottom, 12)
    }

    private func iconButton(
        _ name: String, label: String, identifier: String, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: name)
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(style.palette.text)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(model.isSaving)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(identifier)
    }

    private var title: String {
        switch model.page {
        case .choose: strings("title")
        case .form: model.editing != nil ? settings("connection.title") : strings(model.kind.isMediaServer ? "server" : "share")
        case .folders: strings(model.picksLibraries ? "libraries.title" : "folders.title")
        case .browse: strings("folders.other")
        }
    }

    @ViewBuilder
    private var page: some View {
        switch model.page {
        case .choose:
            AddSourceChooseView(
                model: model,
                chooseLocalFolder: session.canChooseFolder ? { picksFolder = true } : nil,
                openFile: openFile,
                sources: session.store.state.sources
            )
        case .form: AddSourceFormView(model: model, focus: $focus, pinsButton: pinsButton)
        case .folders: AddSourceFoldersView(model: model)
        case .browse: AddSourceBrowserView(model: model)
        }
    }

    @ViewBuilder
    private var certificate: some View {
        if let prompt = model.certificatePrompt {
            CertificateDialog(
                prompt: prompt, locale: session.locale, trust: { model.trustCertificate() },
                cancel: { model.dismissCertificate() })
            .environment(\.addSourceCompact, style.compact)
        }
    }
}

/// The server's certificate, for the user to compare before trusting it.
struct CertificateDialog: View {
    let prompt: CertificatePrompt
    let locale: Locale
    let trust: () -> Void
    let cancel: () -> Void
    @SheetStyle private var style

    private var strings: SourceSetupStrings { SourceSetupStrings(locale: locale) }
    private var settings: SettingsStrings { SettingsStrings(locale: locale) }

    var body: some View {
        AddSourceDialog {
            VStack(alignment: .leading, spacing: 12) {
                Text(verbatim: prompt.changed ? settings("certificate.changed.title") : strings("cert.title"))
                    .sourceFont(17, .semibold, style: .headline)
                    .foregroundStyle(style.palette.text)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("addCertificate")
                if prompt.changed {
                    Text(verbatim: settings("certificate.changed.risk"))
                        .sourceFont(14)
                        .foregroundStyle(style.danger)
                        .accessibilityIdentifier("certificateRisk")
                }
                fact(strings("cert.server"), prompt.address)
                fact(
                    strings("cert.valid"),
                    strings("cert.range", prompt.certificate.notBefore, prompt.certificate.notAfter))
                fact(
                    strings("cert.fingerprint"),
                    SourceSetupRules.grouped(fingerprint: prompt.certificate.sha256), monospaced: true)
                Text(verbatim: strings("cert.text"))
                    .sourceFont(14)
                    .foregroundStyle(style.palette.secondaryText)
                Button(strings("cert.trust"), action: trust)
                    .buttonStyle(AddSourceButtonStyle())
                    .accessibilityIdentifier("addTrust")
                Button(strings("cancel"), action: cancel)
                    .buttonStyle(AddSourceButtonStyle(kind: .quiet))
                    .accessibilityIdentifier("addDistrust")
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func fact(_ label: String, _ value: String, monospaced: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: label)
                .sourceFont(13, style: .footnote)
                .foregroundStyle(style.palette.dimText)
            Text(verbatim: value)
                .sourceFont(14)
                .fontDesign(monospaced ? .monospaced : .default)
                .foregroundStyle(style.palette.text)
                .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
