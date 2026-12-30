// The Sources tab: a page stack on a phone, one page with back and forward on
// iPad and Mac.
import SwiftUI
import UniformTypeIdentifiers

struct SourcesScreen: View {
    @Bindable var session: SourcesSession
    /// The system file panel for "add source": picking a file plays it.
    let openFile: (URL) -> Void
    /// The settings page over the source list, where the list carries the gear.
    var settings: Binding<Bool>? = nil

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var palette: VeloxPalette { .palette(for: colorScheme) }

    var body: some View {
        content
            .background(palette.background)
            .overlay(alignment: .bottom) { toast }
            .fileImporter(
                isPresented: $session.picksFile, allowedContentTypes: PlayerFileTypes.allowedContentTypes,
                allowsMultipleSelection: false
            ) { result in
                if case .success(let urls) = result, let url = urls.first { openFile(url) }
            }
            .background {
                // Two importers on one view would replace each other.
                Color.clear.fileImporter(
                    isPresented: $session.picksFolder, allowedContentTypes: [.folder], allowsMultipleSelection: false
                ) { result in
                    if case .success(let urls) = result, let url = urls.first { session.addFolder(url) }
                }
            }
            .task { session.store.start() }
            .addSourceSheet(session: session)
    }

    @ViewBuilder
    private var content: some View {
        if session.usesStack {
            #if os(iOS)
            NavigationStack(path: $session.path) {
                SourcesHomeView(session: session, openSettings: settings.map { shown in { shown.wrappedValue = true } })
                    .hiddenNavigationBar()
                    .navigationDestination(isPresented: settings ?? .constant(false)) {
                        SettingsScreen(close: { settings?.wrappedValue = false })
                            .hiddenNavigationBar()
                            }
                    .background(swipeBack)
                    .navigationDestination(for: SourceRoute.self) { route in
                        page(route)
                            .hiddenNavigationBar()
                            .background(swipeBack)
                    }
            }
            #endif
        } else {
            let step = session.history.step
            Group {
                if case .folder(let folder) = step.route {
                    FolderPageView(folder: folder, session: session, state: session.page(for: step, folder: folder))
                } else {
                    page(step.route)
                }
            }
            .id(step.id)
        }
    }

    #if os(iOS)
    private var swipeBack: SystemSwipeBack {
        SystemSwipeBack(wholePage: true, depth: { [session] in session.path.count }, goBack: { [session] in session.goUp() })
    }
    #endif

    @ViewBuilder
    private func page(_ route: SourceRoute) -> some View {
        switch route {
        case .home: SourcesHomeView(session: session)
        case .local: LocalFoldersView(session: session)
        case .folder(let folder): FolderPageView(folder: folder, session: session)
        }
    }

    @ViewBuilder
    private var toast: some View {
        if let toast = session.toast {
            HStack(spacing: 4) {
                Text(verbatim: toast.message)
                    .sourceFont(14)
                    .foregroundStyle(Color(hex: 0xF3F1EC))
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, 10)
                if let undo = toast.undo {
                    Button {
                        session.toast = nil
                        undo()
                    } label: {
                        Text(verbatim: session.strings("undo"))
                            .sourceFont(14, .semibold)
                            .foregroundStyle(Color(hex: 0xFFD9A0))
                            .padding(.horizontal, 10)
                            .frame(minHeight: 44)
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("sourceUndo")
                }
            }
            .padding(.leading, 18)
            .padding(.trailing, toast.undo == nil ? 18 : 6)
            .background(Color(hex: 0x18181C).opacity(0.94), in: Capsule(style: .circular))
            .padding(.horizontal, 16)
            .padding(.bottom, 24)
            .transition(.opacity)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("sourceToast")
            .task(id: toast.id) {
                AccessibilityNotification.Announcement(toast.message).post()
                try? await Task.sleep(for: .seconds(toast.undo == nil ? 1.9 : 5))
                if !Task.isCancelled, session.toast?.id == toast.id { session.toast = nil }
            }
        }
    }
}
