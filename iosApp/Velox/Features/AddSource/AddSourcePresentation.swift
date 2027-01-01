// How the sheet is shown over the Sources tab, and what the tab does when the
// flow ends.
import SwiftUI

extension SourceSetupModel: Identifiable {}

extension SourcesSession {
    /// The "+" button. Without a client that can add sources it opens a file.
    func startAddingSource() {
        if let setupClient {
            addingSource = SourceSetupModel(client: setupClient)
        } else {
            picksFile = true
        }
    }

    func addLocalSource(_ url: URL) {
        addingSource?.discard()
        addingSource = nil
        guard let adder = client as? any LocalFolderAdding else { return }
        let strings = SourceSetupStrings(locale: locale)
        Task {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            do {
                try await adder.addLocalFolder(url)
                toast = ToastMessage(strings("toast.scanning", url.lastPathComponent), kind: .progress)
                await store.refresh()
            } catch {
                toast = ToastMessage(strings("toast.failed"), kind: .problem)
            }
        }
    }

    func finishAdding(_ outcome: SetupOutcome) {
        let change = loginChange
        loginChange = nil
        // The folder page stays where it is; it only reads again.
        if let change, change.form === addingSource {
            addingSource = nil
            if case .saved = outcome { change.saved() }
            return
        }
        addingSource = nil
        switch outcome {
        case .dismissed:
            break
        case .saved(let source, scanning: true):
            showAllSources()
            Task { await store.refresh() }
            cameFrom = String(source.id)
        case .saved(let source, scanning: false):
            openSource(source.id)
        case .showExisting(let id):
            openSource(id)
        }
    }

    private func showAllSources() {
        if usesStack {
            path = []
        } else if current != .home {
            history.push(.home)
        }
    }

    private func openSource(_ id: UInt64) {
        Task {
            // The list has to know the source before its page can name it.
            await store.refresh()
            cameFrom = nil
            open(FolderRef(sourceId: id))
        }
    }
}

#if DEBUG
extension SourcesSession {
    private static var openedForLaunch = false

    /// Screenshots: `-uiAdd choose|form|error|certificate|folders` opens the
    /// sheet in that state.
    fileprivate func openSetupForLaunch() {
        let arguments = ProcessInfo.processInfo.arguments
        guard !Self.openedForLaunch, let index = arguments.firstIndex(of: "-uiAdd"),
              arguments.indices.contains(index + 1) else { return }
        Self.openedForLaunch = true
        startAddingSource()
        let state = arguments[index + 1]
        guard state != "choose", let model = addingSource else { return }
        model.chooseNetworkShare()
        model.address = state == "error" ? "192.168.1.22"
            : state == "certificate" ? "192.168.1.23" : "192.168.1.20"
        model.username = "guest"
        model.password = "password"
        if state != "form" { model.connect() }
    }
}
#endif

private struct AddSourcePresentation: ViewModifier {
    @Bindable var session: SourcesSession
    @State private var opensFileNext = false

    func body(content: Content) -> some View {
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-snapshot") {
            // A snapshot draws one window, so the sheet is drawn inside it.
            AnyView(content.overlay { drawnSheet }.task { session.openSetupForLaunch() })
        } else {
            AnyView(presented(content).task { session.openSetupForLaunch() })
        }
        #else
        presented(content)
        #endif
    }

    private func presented(_ content: Content) -> some View {
        content.sheet(item: $session.addingSource) {
            if opensFileNext {
                opensFileNext = false
                session.picksFile = true
            }
        } content: { model in
            sheet(model)
                // Swiping down would drop what was typed without asking.
                .interactiveDismissDisabled(model.hasContent || model.isSaving)
                .onDisappear { model.discard() }
                #if os(iOS)
                .presentationDragIndicator(.hidden)
                #endif
        }
    }

    private func sheet(_ model: SourceSetupModel) -> some View {
        AddSourceSheet(model: model, session: session) {
            opensFileNext = true
            session.addingSource = nil
        }
    }

    #if DEBUG
    @ViewBuilder
    private var drawnSheet: some View {
        if let model = session.addingSource {
            ZStack {
                Color.black.opacity(0.42)
                sheet(model)
                    .clipShape(RoundedRectangle(cornerRadius: 30, style: .continuous))
            }
        }
    }
    #endif
}

extension View {
    func addSourceSheet(session: SourcesSession) -> some View {
        modifier(AddSourcePresentation(session: session))
    }
}
