// What is special about media server sources. Their paths are made of server
// ids, so every name shown to the user comes from a listing, never from a path.
import Foundation
import Observation

extension SourceKind {
    nonisolated var isMediaServer: Bool { self == .jellyfin || self == .emby || self == .plex }
}

/// Why a server operation failed, where `SourceError` is not precise enough.
nonisolated enum ServerFailure: Sendable, Hashable {
    case tooOld(version: String, minimum: String)
    case accountDisabled
    case addressChanged(address: String)
    case timedOut
    /// The address now answers as another server.
    case differentServer
}

nonisolated enum ServerQualityRules {
    /// Servers do not transcode yet: only the original file is offered.
    static func offered(_ qualities: [MediaQuality], kind: SourceKind?) -> [MediaQuality] {
        guard kind?.isMediaServer == true else { return qualities }
        return qualities.filter(\.directPlay)
    }
}

/// Names of server folders by path, kept between launches so that pins and
/// history have names before anything is read.
@MainActor
@Observable
final class SourceNameBook {
    static let limit = 3000
    /// Shown while a name is not known yet.
    static let unknown = "…"

    @ObservationIgnored private let defaults: UserDefaults
    private var names: [String: String]
    @ObservationIgnored private var order: [String]
    private var servers: Set<String>

    init(defaults: UserDefaults) {
        self.defaults = defaults
        names = defaults.dictionary(forKey: "sources.serverNames") as? [String: String] ?? [:]
        order = defaults.stringArray(forKey: "sources.serverNameOrder") ?? []
        servers = Set(defaults.stringArray(forKey: "sources.servers") ?? [])
    }

    func isServer(_ source: UInt64) -> Bool { servers.contains(String(source)) }

    /// Takes the whole list of sources: what was kept for a server that is no
    /// longer in it is dropped.
    func note(_ sources: [SourceItem]) {
        let found = Set(sources.filter(\.kind.isMediaServer).map { String($0.id) })
        guard found != servers else { return }
        let gone = servers.subtracting(sources.map { String($0.id) })
        let updated = servers.union(found).subtracting(gone)
        if !gone.isEmpty { forget(gone) }
        guard updated != servers else { return }
        servers = updated
        defaults.set(Array(servers), forKey: "sources.servers")
    }

    private func forget(_ sources: Set<String>) {
        let kept = order.filter { key in !sources.contains(String(key.prefix { $0 != "/" })) }
        guard kept.count != order.count else { return }
        let dropped = Set(order).subtracting(kept)
        dropped.forEach { names[$0] = nil }
        order = kept
        defaults.set(names, forKey: "sources.serverNames")
        defaults.set(order, forKey: "sources.serverNameOrder")
    }

    private func key(_ folder: FolderRef) -> String { "\(folder.sourceId)/\(folder.path)" }

    func name(of folder: FolderRef) -> String? { names[key(folder)] }

    /// Keeps the names of the folders of a listing.
    func learn(_ entries: [FolderEntry], source: UInt64) {
        var changed = false
        for entry in entries where entry.isFolder {
            let key = key(FolderRef(sourceId: source, path: entry.path))
            guard names[key] != entry.name else { continue }
            if names[key] == nil { order.append(key) }
            names[key] = entry.name
            changed = true
        }
        guard changed else { return }
        if order.count > Self.limit {
            let dropped = order.prefix(order.count - Self.limit)
            dropped.forEach { names[$0] = nil }
            order.removeFirst(dropped.count)
        }
        defaults.set(names, forKey: "sources.serverNames")
        defaults.set(order, forKey: "sources.serverNameOrder")
    }
}
