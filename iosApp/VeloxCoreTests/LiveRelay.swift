import Foundation

#if canImport(Glibc)
import Glibc
#else
import Darwin
#endif

/// Stands between the app and a test server, so that one test can make any
/// kind of server slow, silent or unreachable, and count its connections.
nonisolated final class Relay: @unchecked Sendable {
    enum Mode: Equatable {
        case pass
        /// Every answer of the server arrives this much later.
        case slow(milliseconds: UInt32)
        /// The server takes requests and its answers do not arrive.
        case silent
        /// Connections are cut and new ones closed at once.
        case down
    }

    private final class Link {
        let client: Int32
        let server: Int32
        var closed = false
        var pumps = 2

        init(client: Int32, server: Int32) {
            self.client = client
            self.server = server
        }
    }

    let port: UInt16
    private let listener: Int32
    private let lock = NSLock()
    private var links: [ObjectIdentifier: Link] = [:]
    private var current = Mode.pass
    private var target: UInt16
    private var stopped = false
    private var total = 0

    var mode: Mode {
        get { lock.withLock { current } }
        set {
            let cut: [Link] = lock.withLock {
                current = newValue
                return newValue == .down ? Array(links.values) : []
            }
            cut.forEach(close)
        }
    }

    /// Connections the app holds open right now.
    var openCount: Int { lock.withLock { links.values.filter { !$0.closed }.count } }
    /// Connections the app has made so far.
    var madeCount: Int { lock.withLock { total } }

    /// Sends new connections to another server, and cuts the present ones.
    func retarget(_ port: UInt16) {
        let cut: [Link] = lock.withLock {
            target = port
            return Array(links.values)
        }
        cut.forEach(close)
    }

    init(to target: UInt16) throws {
        signal(SIGPIPE, SIG_IGN)
        self.target = target
        listener = Self.makeSocket()
        var address = Self.loopback(0)
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let descriptor = listener
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(descriptor, $0, length) == 0 && listen(descriptor, 64) == 0
                    && getsockname(descriptor, $0, &length) == 0
            }
        }
        guard bound else { throw TimedOut(what: "relay could not listen") }
        port = UInt16(bigEndian: address.sin_port)
        Thread.detachNewThread { [self] in accepting() }
    }

    func stop() {
        lock.withLock { stopped = true }
        mode = .down
        shutdown(listener, Int32(SHUT_RDWR))
        // Wakes an accept that shutdown leaves waiting.
        let wake = Self.connected(to: port)
        if wake >= 0 { Self.closeDescriptor(wake) }
    }

    private func accepting() {
        while true {
            let client = accept(listener, nil, nil)
            let (over, mode, target) = lock.withLock { (stopped, current, self.target) }
            if over || client < 0 {
                if client >= 0 { Self.closeDescriptor(client) }
                Self.closeDescriptor(listener)
                return
            }
            let server = mode == .down ? -1 : Self.connected(to: target)
            guard server >= 0 else {
                Self.closeDescriptor(client)
                continue
            }
            let link = Link(client: client, server: server)
            lock.withLock {
                links[ObjectIdentifier(link)] = link
                total += 1
            }
            start(link, from: client, to: server, answers: false)
            start(link, from: server, to: client, answers: true)
        }
    }

    private func start(_ link: Link, from: Int32, to: Int32, answers: Bool) {
        nonisolated(unsafe) let link = link
        Thread.detachNewThread { [self] in
            var buffer = [UInt8](repeating: 0, count: 64 * 1024)
            while true {
                let count = recv(from, &buffer, buffer.count, 0)
                if count <= 0 || (answers && !waitToAnswer(link)) { break }
                var sent = 0
                while sent < count {
                    let wrote = buffer.withUnsafeBytes {
                        send(to, $0.baseAddress! + sent, count - sent, 0)
                    }
                    if wrote <= 0 { break }
                    sent += wrote
                }
                if sent < count { break }
            }
            close(link)
            let last = lock.withLock {
                link.pumps -= 1
                if link.pumps == 0 { links[ObjectIdentifier(link)] = nil }
                return link.pumps == 0
            }
            if last {
                Self.closeDescriptor(link.client)
                Self.closeDescriptor(link.server)
            }
        }
    }

    /// Holds an answer back as the mode asks. False once the link is over.
    private func waitToAnswer(_ link: Link) -> Bool {
        while true {
            let (mode, closed) = lock.withLock { (current, link.closed) }
            if closed { return false }
            switch mode {
            case .pass: return true
            case .slow(let milliseconds):
                usleep(milliseconds * 1000)
                return lock.withLock { !link.closed }
            case .silent: usleep(10_000)
            case .down: return false
            }
        }
    }

    private func close(_ link: Link) {
        let first = lock.withLock {
            defer { link.closed = true }
            return !link.closed
        }
        guard first else { return }
        shutdown(link.client, Int32(SHUT_RDWR))
        shutdown(link.server, Int32(SHUT_RDWR))
    }

    private static func makeSocket() -> Int32 {
        #if canImport(Glibc)
        socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
        #else
        socket(AF_INET, SOCK_STREAM, 0)
        #endif
    }

    private static func loopback(_ port: UInt16) -> sockaddr_in {
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        address.sin_port = port.bigEndian
        return address
    }

    private static func connected(to port: UInt16) -> Int32 {
        let descriptor = makeSocket()
        var address = loopback(port)
        let joined = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(descriptor, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0
            }
        }
        if joined { return descriptor }
        closeDescriptor(descriptor)
        return -1
    }

    private static func closeDescriptor(_ descriptor: Int32) {
        #if canImport(Glibc)
        Glibc.close(descriptor)
        #else
        Darwin.close(descriptor)
        #endif
    }
}
