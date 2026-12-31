import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
import Testing
@preconcurrency import VeloxCoreBindings

#if canImport(Glibc)
import Glibc
#else
import Darwin
#endif

/// A suspended app can lose the sockets of the core's local proxy. Against the
/// real core: what the player is handed opens again afterwards.
@MainActor
struct SuspendTests {
    @Test(.timeLimit(.minutes(2)), arguments: [false, true])
    func aFileOpensAfterTheListenerWasTaken(comesBack: Bool) async throws {
        let server = try ByteServer()
        defer { server.stop() }
        let cache = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-suspend-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: cache) }
        let player = LoadRecorder()
        let session = try FfiPlayerSession(
            config: defaultPlayerConfig(platform: .macos), bridge: player,
            listener: SilentListener(), cacheDir: cache.path)
        defer { try? session.shutdown() }

        func open() throws {
            _ = try session.openUrl(
                url: server.url, fileId: nil, title: nil, startAt: .beginning, paused: false)
        }
        try open()
        try await eventually("the player is handed the file") { () -> Bool in player.urls.count == 1 }
        let first = try #require(URL(string: player.urls[0]))
        #expect(try await fetch(first) == server.body)

        takeListener(port: try #require(first.port))
        await #expect(throws: (any Error).self) { try await fetch(first) }

        if comesBack {
            // Playing, or about to: the player is told to load the file again.
            try session.onForeground()
        } else {
            try session.stop()
            try open()
        }
        try await eventually("the player is handed the file again") { () -> Bool in player.urls.count == 2 }
        let second = try #require(URL(string: player.urls[1]))
        #expect(try await fetch(second) == server.body)
    }

    private func fetch(_ url: URL) async throws -> Data {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 5
        configuration.connectionProxyDictionary = [:]
        let client = URLSession(configuration: configuration)
        defer { client.invalidateAndCancel() }
        return try await client.data(from: url).0
    }

    /// Puts something that is not a socket where the listener on `port` was, as
    /// a system does that takes it back: accepting on it never says a word.
    private func takeListener(port: Int) {
        let null = open("/dev/null", O_RDWR)
        defer { close(null) }
        var taken = 0
        for descriptor: Int32 in 3..<4096
        where boundPort(descriptor, getsockname) == port && boundPort(descriptor, getpeername) == nil {
            #expect(dup2(null, descriptor) == descriptor)
            taken += 1
        }
        #expect(taken == 1)
    }

    private func boundPort(
        _ descriptor: Int32,
        _ read: (Int32, UnsafeMutablePointer<sockaddr>?, UnsafeMutablePointer<socklen_t>?) -> Int32
    ) -> Int? {
        var address = sockaddr_in()
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let done = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { read(descriptor, $0, &length) }
        }
        guard done == 0, Int32(address.sin_family) == AF_INET else { return nil }
        return Int(UInt16(bigEndian: address.sin_port))
    }
}

/// Keeps the addresses the player was told to load.
nonisolated private final class LoadRecorder: FfiMpvBridge, @unchecked Sendable {
    private let lock = NSLock()
    private var loaded: [String] = []
    var urls: [String] { lock.withLock { loaded } }

    func setOption(name: String, value: String) throws {}
    func setPropertyString(name: String, value: String) throws {}
    func setPropertyBool(name: String, value: Bool) throws {}
    func setPropertyDouble(name: String, value: Double) throws {}
    func command(args: [String]) throws {}
    func initialize() throws {}
    func observeProperty(name: String, format: FfiPropertyFormat) throws {}
    func loadFile(args: [String]) throws -> Int64 {
        lock.withLock {
            loaded += args.filter { $0.hasPrefix("http://") }
            return Int64(loaded.count)
        }
    }
    func getPropertyString(name: String) throws -> String? { nil }
}

nonisolated private final class SilentListener: FfiPlayerListener, @unchecked Sendable {
    func onStateChanged(state: FfiPlayerState) {}
    func onPositionChanged(positionMs: UInt64, bufferedMs: UInt64?, openId: UInt64) {}
}

/// A source on this machine: one file, served over HTTP with byte ranges.
nonisolated private final class ByteServer: Sendable {
    let body = Data((0..<4096).map { UInt8($0 % 251) })
    let url: String
    private let listener: Int32

    init() throws {
        #if canImport(Glibc)
        let listener = socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
        #else
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        #endif
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let ready = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, length) == 0 && listen(listener, 16) == 0
                    && getsockname(listener, $0, &length) == 0
            }
        }
        guard ready else { throw POSIXError(.EADDRINUSE) }
        self.listener = listener
        url = "http://127.0.0.1:\(UInt16(bigEndian: address.sin_port))/clip.mp4"
        let body = body
        Thread.detachNewThread {
            while true {
                let client = accept(listener, nil, nil)
                guard client >= 0 else { return }
                Self.answer(client, with: body)
                close(client)
            }
        }
    }

    func stop() {
        shutdown(listener, Int32(SHUT_RDWR))
        close(listener)
    }

    private static func answer(_ client: Int32, with body: Data) {
        var request = Data()
        var buffer = [UInt8](repeating: 0, count: 1024)
        while request.range(of: Data("\r\n\r\n".utf8)) == nil {
            let count = recv(client, &buffer, buffer.count, 0)
            guard count > 0 else { return }
            request.append(contentsOf: buffer[0..<count])
        }
        let text = String(decoding: request, as: UTF8.self).lowercased()
        var part = 0..<body.count
        var status = "200 OK"
        var extra = ""
        if let range = text.range(of: "range: bytes=") {
            let bounds = text[range.upperBound...].prefix { $0 != "\r\n" }
                .split(separator: "-", omittingEmptySubsequences: false)
            let start = min(Int(bounds[0]) ?? 0, body.count - 1)
            let end = bounds.count > 1 ? Int(bounds[1]) ?? body.count - 1 : body.count - 1
            part = start..<min(end + 1, body.count)
            status = "206 Partial Content"
            extra = "Content-Range: bytes \(part.lowerBound)-\(part.upperBound - 1)/\(body.count)\r\n"
        }
        var response = Data(
            ("HTTP/1.1 \(status)\r\nContent-Length: \(part.count)\r\nAccept-Ranges: bytes\r\n"
                + extra + "Connection: close\r\n\r\n").utf8)
        if !text.hasPrefix("head ") { response.append(body.subdata(in: part)) }
        response.withUnsafeBytes { bytes in
            var sent = 0
            while sent < bytes.count {
                let count = send(client, bytes.baseAddress! + sent, bytes.count - sent, 0)
                guard count > 0 else { return }
                sent += count
            }
        }
    }
}
