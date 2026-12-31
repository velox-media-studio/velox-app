// Looking for servers with the system's Bonjour: NWBrowser finds the services
// and DNSServiceResolve gives their host names.
#if canImport(Network) && canImport(dnssd)
import dnssd
import Foundation
import Network

nonisolated struct BonjourBrowser: NearbyBrowsing {
    var types = NearbyServiceType.allCases

    func events() -> AsyncStream<NearbyBrowseEvent> {
        AsyncStream { continuation in
            let queue = DispatchQueue(label: "velox.nearby.browse")
            let browsers = types.map { type in
                let browser = NWBrowser(
                    for: .bonjourWithTXTRecord(type: type.rawValue, domain: nil), using: NWParameters())
                browser.stateUpdateHandler = { state in
                    switch state {
                    case .ready: continuation.yield(.denied(false))
                    case .waiting(let error), .failed(let error):
                        if Self.isDenied(error) { continuation.yield(.denied(true)) }
                    default: break
                    }
                }
                browser.browseResultsChangedHandler = { results, _ in
                    continuation.yield(.services(type, Set(results.compactMap { Self.service($0, type) })))
                }
                return browser
            }
            continuation.onTermination = { _ in browsers.forEach { $0.cancel() } }
            browsers.forEach { $0.start(queue: queue) }
        }
    }

    private static func service(_ result: NWBrowser.Result, _ type: NearbyServiceType) -> NearbyService? {
        guard case .service(let name, _, let domain, _) = result.endpoint else { return nil }
        var path: String?
        if case .bonjour(let record) = result.metadata { path = record["path"] }
        return NearbyService(name: name, type: type, domain: domain, path: path)
    }

    static func isDenied(_ error: NWError) -> Bool {
        if case .dns(let code) = error { return code == DNSServiceErrorType(kDNSServiceErr_PolicyDenied) }
        return false
    }

    /// Whether the system says the app may not use the local network. Looks
    /// for a moment and takes silence as "not denied".
    static func isLocalNetworkDenied(wait: Duration = .seconds(2)) async -> Bool {
        await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                for await event in BonjourBrowser(types: [.smb]).events() {
                    if case .denied(let denied) = event { return denied }
                }
                return false
            }
            group.addTask {
                try? await Task.sleep(for: wait)
                return false
            }
            let first = await group.next() ?? false
            group.cancelAll()
            return first
        }
    }
}

nonisolated struct BonjourResolver: NearbyResolving {
    var timeout: TimeInterval = 5
    /// UI tests announce their servers from the machine the app runs on.
    var listsThisDevice = false
    /// When set, every other host is left out like this device is.
    var onlyHosts: [String]? = nil

    func resolve(_ service: NearbyService) async -> NearbyTarget? {
        let request = ResolveRequest()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { request.start(service, timeout: timeout, $0) }
        } onCancel: {
            request.finish(nil)
        }
    }

    func isThisDevice(_ host: String) async -> Bool {
        if let onlyHosts { return !onlyHosts.contains { NearbyRules.sameHost($0, host) } }
        guard !listsThisDevice else { return false }
        var buffer = [CChar](repeating: 0, count: 256)
        guard gethostname(&buffer, buffer.count - 1) == 0 else { return false }
        let own = String(decoding: buffer.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
        let name = NearbyRules.plain(own).lowercased()
        guard name != "localhost", !name.isEmpty else { return false }
        return NearbyRules.sameHost(host, name.contains(".") ? name : name + ".local")
    }
}

/// One DNSServiceResolve. Everything runs on its own queue.
private nonisolated final class ResolveRequest: @unchecked Sendable {
    private let queue = DispatchQueue(label: "velox.nearby.resolve")
    private var reference: DNSServiceRef?
    private var continuation: CheckedContinuation<NearbyTarget?, Never>?
    private var done = false
    private var answer: NearbyTarget?

    func start(
        _ service: NearbyService, timeout: TimeInterval,
        _ continuation: CheckedContinuation<NearbyTarget?, Never>
    ) {
        queue.async { [self] in
            guard !done else { return continuation.resume(returning: answer) }
            self.continuation = continuation
            let callback: DNSServiceResolveReply = { _, _, _, error, _, host, port, _, _, context in
                guard let context else { return }
                let request = Unmanaged<ResolveRequest>.fromOpaque(context).takeUnretainedValue()
                guard error == kDNSServiceErr_NoError, let host else { return request.end(nil) }
                let name = NearbyRules.plain(String(cString: host))
                request.end(NearbyTarget(host: name, port: Int(UInt16(bigEndian: port))))
            }
            let error = DNSServiceResolve(
                &reference, 0, 0, service.name, service.type.rawValue, service.domain, callback,
                Unmanaged.passUnretained(self).toOpaque())
            guard error == kDNSServiceErr_NoError, let reference,
                  DNSServiceSetDispatchQueue(reference, queue) == kDNSServiceErr_NoError
            else { return end(nil) }
            // Holding `self` here keeps it alive for as long as the callback can run.
            queue.asyncAfter(deadline: .now() + timeout) { [self] in end(nil) }
        }
    }

    func finish(_ target: NearbyTarget?) {
        queue.async { [self] in end(target) }
    }

    /// On the queue.
    private func end(_ target: NearbyTarget?) {
        guard !done else { return }
        done = true
        answer = target
        if let reference { DNSServiceRefDeallocate(reference) }
        reference = nil
        continuation?.resume(returning: target)
        continuation = nil
    }
}
#endif
