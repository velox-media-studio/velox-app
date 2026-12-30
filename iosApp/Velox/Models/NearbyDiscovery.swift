// Turns the services announced on the local network into the list of servers
// the "add source" page shows. Foundation only, so that it is tested everywhere.
import Foundation

nonisolated enum NearbyServiceType: String, CaseIterable, Sendable {
    case smb = "_smb._tcp"
    case webdav = "_webdav._tcp"
    case webdavs = "_webdavs._tcp"

    var kind: SourceKind { self == .smb ? .smb : .webdav }

    var defaultPort: Int {
        switch self {
        case .smb: 445
        case .webdav: 80
        case .webdavs: 443
        }
    }
}

/// An announced service, before its host is known.
nonisolated struct NearbyService: Sendable, Hashable {
    var name: String
    var type: NearbyServiceType
    var domain: String = "local."
    /// The `path` entry of the TXT record.
    var path: String? = nil
}

/// Where a service is. A host name, not an address: addresses change.
nonisolated struct NearbyTarget: Sendable, Hashable {
    var host: String
    var port: Int
}

nonisolated enum NearbyBrowseEvent: Sendable, Hashable {
    /// Everything of this type that is announced now.
    case services(NearbyServiceType, Set<NearbyService>)
    /// The system does not let the app use the local network, or does again.
    case denied(Bool)
}

/// What the screens are told. Each value replaces the one before.
nonisolated struct NearbyUpdate: Sendable, Hashable {
    var servers: [NearbyServer] = []
    var denied = false
}

nonisolated protocol NearbyBrowsing: Sendable {
    /// Browses for as long as the stream is read.
    func events() -> AsyncStream<NearbyBrowseEvent>
}

nonisolated protocol NearbyResolving: Sendable {
    /// `nil` when the service did not answer in time.
    func resolve(_ service: NearbyService) async -> NearbyTarget?
    func isThisDevice(_ host: String) async -> Bool
}

nonisolated enum NearbyRules {
    /// The address in the form the connection form takes.
    static func address(_ type: NearbyServiceType, target: NearbyTarget, path: String?) -> String {
        var text = plain(target.host)
        if text.contains(":") { text = "[\(text)]" }
        if target.port != type.defaultPort { text += ":\(target.port)" }
        guard type != .smb else { return text }
        text = (type == .webdavs ? "https://" : "http://") + text
        let folders = (path ?? "").split(separator: "/")
            .filter { $0 != "." && $0 != ".." }
            .compactMap { $0.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) }
        if !folders.isEmpty { text += "/" + folders.joined(separator: "/") }
        return text
    }

    /// A host name without the final dot.
    static func plain(_ host: String) -> String {
        var name = Substring(host)
        while name.hasSuffix(".") { name = name.dropLast() }
        return String(name)
    }

    static func sameHost(_ one: String, _ other: String) -> Bool {
        plain(one).lowercased() == plain(other).lowercased()
    }

    /// One row per machine and kind, SMB first, then by name. Where a machine
    /// offers WebDAV both ways, the encrypted one is kept.
    static func servers(_ found: [(NearbyService, NearbyTarget)]) -> [NearbyServer] {
        let preferred = found.sorted { one, other in
            let ranks = (rank(one.0.type), rank(other.0.type))
            if ranks.0 != ranks.1 { return ranks.0 < ranks.1 }
            if one.0.name != other.0.name { return one.0.name < other.0.name }
            return (one.1.host, one.1.port, one.0.path ?? "") < (other.1.host, other.1.port, other.0.path ?? "")
        }
        var seen: Set<String> = []
        var servers: [NearbyServer] = []
        for (service, target) in preferred {
            let kind = service.type.kind
            let key = "\(kind.rawValue) \(plain(target.host).lowercased())"
            guard seen.insert(key).inserted else { continue }
            servers.append(NearbyServer(
                id: key, name: service.name,
                address: address(service.type, target: target, path: service.path), kind: kind
            ))
        }
        return servers.sorted { one, other in
            if (one.kind == .smb) != (other.kind == .smb) { return one.kind == .smb }
            switch one.name.localizedStandardCompare(other.name) {
            case .orderedAscending: return true
            case .orderedDescending: return false
            case .orderedSame: return one.id < other.id
            }
        }
    }

    private static func rank(_ type: NearbyServiceType) -> Int {
        switch type {
        case .smb: 0
        case .webdavs: 1
        case .webdav: 2
        }
    }

    /// A source of the same kind on the same host is already there.
    static func isAdded(_ server: NearbyServer, sources: [SourceItem]) -> Bool {
        let host = SourceSetupRules.host(of: server.address)
        return sources.contains {
            $0.kind == server.kind && sameHost(SourceSetupRules.host(of: $0.displayAddress), host)
        }
    }

    /// An address that can only be on the local network.
    static func isLocalAddress(_ address: String) -> Bool {
        let host = plain(SourceSetupRules.host(of: address)).lowercased()
        if host.hasSuffix(".local") { return true }
        if host.contains(":") {
            return ["fe8", "fe9", "fea", "feb", "fc", "fd"].contains { host.hasPrefix($0) }
        }
        let parts = host.split(separator: ".", omittingEmptySubsequences: false).map { UInt8($0) }
        guard parts.count == 4, let first = parts[0], let second = parts[1],
              parts[2] != nil, parts[3] != nil
        else { return false }
        return first == 10 || (first == 192 && second == 168) || (first == 169 && second == 254)
            || (first == 172 && (16...31).contains(second))
    }
}

/// Follows the browser, resolves what appears and reports the list, holding back
/// briefly so that changes close together arrive as one.
actor NearbyDiscovery {
    typealias Sleep = @Sendable (Duration) async throws -> Void

    static let holdBack = Duration.milliseconds(300)

    private let resolver: any NearbyResolving
    private let sleep: Sleep
    private let output: AsyncStream<NearbyUpdate>.Continuation
    private var announced: [NearbyServiceType: Set<NearbyService>] = [:]
    private var resolved: [NearbyService: NearbyTarget] = [:]
    private var resolving: [NearbyService: Task<Void, Never>] = [:]
    private var denied = false
    private var reported = NearbyUpdate()
    private var pending: Task<Void, Never>?
    private var stopped = false

    private init(
        resolver: any NearbyResolving, sleep: @escaping Sleep,
        output: AsyncStream<NearbyUpdate>.Continuation
    ) {
        self.resolver = resolver
        self.sleep = sleep
        self.output = output
    }

    /// Nothing runs before this is called, and all of it stops when the stream
    /// is no longer read.
    static func updates(
        browser: any NearbyBrowsing, resolver: any NearbyResolving,
        sleep: @escaping Sleep = { try await Task.sleep(for: $0) }
    ) -> AsyncStream<NearbyUpdate> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let discovery = NearbyDiscovery(resolver: resolver, sleep: sleep, output: continuation)
            let events = browser.events()
            let task = Task {
                for await event in events {
                    await discovery.receive(event)
                }
                await discovery.stop()
            }
            continuation.onTermination = { _ in
                task.cancel()
                Task { await discovery.stop() }
            }
        }
    }

    private func receive(_ event: NearbyBrowseEvent) {
        guard !stopped else { return }
        switch event {
        case .denied(let value):
            guard value != denied else { return }
            denied = value
        case .services(let type, let services):
            announced[type] = services
            for service in resolved.keys where service.type == type && !services.contains(service) {
                resolved[service] = nil
            }
            for (service, task) in resolving where service.type == type && !services.contains(service) {
                task.cancel()
                resolving[service] = nil
            }
            // One that did not resolve before is tried again here.
            for service in services where resolved[service] == nil && resolving[service] == nil {
                resolve(service)
            }
        }
        reportSoon()
    }

    private func resolve(_ service: NearbyService) {
        let resolver = resolver
        resolving[service] = Task { [weak self] in
            var target = await resolver.resolve(service)
            if let found = target, await resolver.isThisDevice(found.host) { target = nil }
            guard !Task.isCancelled else { return }
            await self?.finished(service, target)
        }
    }

    private func finished(_ service: NearbyService, _ target: NearbyTarget?) {
        resolving[service] = nil
        guard !stopped, let target, announced[service.type]?.contains(service) == true else { return }
        resolved[service] = target
        reportSoon()
    }

    private func reportSoon() {
        guard pending == nil else { return }
        let sleep = sleep
        pending = Task { [weak self] in
            try? await sleep(Self.holdBack)
            guard !Task.isCancelled else { return }
            await self?.report()
        }
    }

    private func report() {
        pending = nil
        let update = NearbyUpdate(
            servers: NearbyRules.servers(resolved.map { ($0.key, $0.value) }), denied: denied)
        guard !stopped, update != reported else { return }
        reported = update
        output.yield(update)
    }

    private func stop() {
        guard !stopped else { return }
        stopped = true
        pending?.cancel()
        pending = nil
        resolving.values.forEach { $0.cancel() }
        resolving = [:]
        output.finish()
    }
}
