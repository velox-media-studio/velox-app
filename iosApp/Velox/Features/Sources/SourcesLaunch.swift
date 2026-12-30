// Builds the session of the Sources tab for this launch, and the few things
// the rest of the app needs from it.
import SwiftUI
import VeloxPlayer

extension SourcesSession {
    /// - Parameter core: the app's core; nil for sample screens and unit test
    ///   hosts, which show made-up sources in debug builds.
    static func forLaunch(
        _ configuration: LaunchConfiguration, browse: any LibraryBrowseClient, core: CoreHost?
    ) -> SourcesSession {
        if let core {
            let session = SourcesSession(
                client: CoreSourcesClient(host: core), preferences: SourcePreferences(defaults: .standard),
                locale: configuration.locale
            )
            session.setupClient = CoreSourceSetupClient(host: core, willRemove: { [weak session] source in
                await session?.willRemoveSource(source)
            })
            return session
        }
        #if DEBUG
        let library = browse as? SampleLibraryBrowseClient
        let sample = SampleSourcesClient(caseName: configuration.caseName, locale: configuration.locale)
        let session = SourcesSession(
            client: sample, preferences: SourcePreferences(defaults: debugDefaults(configuration)),
            locale: configuration.locale
        )
        session.setupClient = SampleSourceSetupClient(sources: sample)
        if let library {
            sample.onAdd = { name in Task { await library.sourceAdded(name: name) } }
        }
        if configuration.page == .sources { session.start(at: sample.initialRoute, case: configuration.caseName) }
        return session
        #else
        return SourcesSession(
            client: EmptySourcesClient(), preferences: SourcePreferences(defaults: .standard),
            locale: configuration.locale
        )
        #endif
    }

    #if DEBUG
    /// Screenshots and UI tests start from empty preferences. `-uiPrefs name`
    /// picks a store and `-uiKeepPrefs` keeps what the last launch wrote.
    static func debugDefaults(_ configuration: LaunchConfiguration) -> UserDefaults {
        let arguments = ProcessInfo.processInfo.arguments
        let named = arguments.firstIndex(of: "-uiPrefs").flatMap {
            arguments.indices.contains($0 + 1) ? arguments[$0 + 1] : nil
        }
        guard named != nil || configuration.page == .sources || configuration.page == .settings else { return .standard }
        let name = named ?? "velox.sources.preview"
        guard let defaults = UserDefaults(suiteName: name) else { return .standard }
        if !arguments.contains("-uiKeepPrefs") { defaults.removePersistentDomain(forName: name) }
        return defaults
    }

    /// Opens the page a launch argument asks for.
    private func start(at route: SourceRoute, case name: String) {
        // The source list is not loaded yet; sample ids below 10 are local.
        if usesStack {
            path = route.chain { $0 < 10 }
        } else if route != .home {
            history.push(route)
        }
        if case .folder(let folder) = route, name == "grid" {
            preferences.setMode(.grid, for: folder.sourceId)
        }
        if name == "info" { showsInfoFor = "Fog.Harbor" }
    }
    #endif
}

/// One source in the iPad and Mac sidebar. The local folders are one entry
/// with id 0.
struct SidebarSource: Identifiable, Equatable {
    var id: UInt64
    var name: String
    var icon: String
    var online: Bool
}

extension SourcesSession {
    var sidebarSources: [SidebarSource] {
        var items: [SidebarSource] = []
        let local = store.state.localSources
        if !local.isEmpty {
            items.append(SidebarSource(
                id: 0, name: strings.deviceName, icon: "internaldrive",
                online: local.contains { $0.state == .online || $0.state == .unknown }
            ))
        }
        items += store.state.remoteSources.map { source in
            SidebarSource(
                id: source.id, name: strings.sourceName(source),
                icon: source.kind == .webdav ? "cloud" : source.kind == .smb ? "externaldrive" : "tv",
                online: source.state == .online || source.state == .connecting
            )
        }
        return items
    }

    func openSidebar(_ id: UInt64) {
        cameFrom = nil
        open(id == 0 ? .local : .folder(FolderRef(sourceId: id)))
    }

    /// The sidebar row of the page on screen.
    var currentSidebarID: UInt64? {
        switch current {
        case .home: nil
        case .local: 0
        case .folder(let folder): isLocal(folder.sourceId) ? 0 : folder.sourceId
        }
    }
}

extension SourcePlayRequest: Identifiable {
    var id: String { "\(folder.sourceId)/\(file.path)" }

    var playerContext: PlayerContext {
        PlayerContext(
            title: file.title ?? file.name, startMs: startMs, qualityLabelKey: "detail.original", fileId: file.fileId
        )
    }
}
