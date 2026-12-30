#if canImport(Network)
import Foundation
import Network

/// Calls back when the network really changes, until released.
nonisolated final class NetworkWatcher: Sendable {
    private let monitor = NWPathMonitor()

    init(onChange: @escaping @Sendable () -> Void) {
        let queue = DispatchQueue(label: "velox-network")
        let filter = NetworkChangeFilter(queue: queue, onChange: onChange)
        monitor.pathUpdateHandler = { path in
            filter.observe(Self.signature(of: path))
        }
        monitor.start(queue: queue)
    }

    deinit {
        monitor.cancel()
    }

    static func signature(of path: NWPath) -> NetworkSignature {
        let kinds: [(NWInterface.InterfaceType, String)] = [
            (.wifi, "wifi"), (.wiredEthernet, "wired"), (.cellular, "cellular"), (.other, "other"),
        ]
        return NetworkSignature(
            reachable: path.status == .satisfied,
            interfaces: Set(kinds.filter { path.usesInterfaceType($0.0) }.map(\.1)),
            cellular: path.usesInterfaceType(.cellular)
        )
    }
}
#endif
