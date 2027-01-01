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
            .veloxToast($session.toast, palette: palette)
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
}
