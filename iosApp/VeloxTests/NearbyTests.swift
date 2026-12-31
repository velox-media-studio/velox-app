import Foundation
import Testing
@testable import Velox

@Suite("Nearby servers")
struct NearbyRuleTests {
    private func found(
        _ name: String, _ type: NearbyServiceType, host: String, port: Int? = nil, path: String? = nil
    ) -> (NearbyService, NearbyTarget) {
        (NearbyService(name: name, type: type, path: path),
         NearbyTarget(host: host, port: port ?? type.defaultPort))
    }

    @Test func addressesAreTheOnesTheFormTakes() {
        func address(_ type: NearbyServiceType, _ host: String, _ port: Int, _ path: String? = nil) -> String {
            NearbyRules.address(type, target: NearbyTarget(host: host, port: port), path: path)
        }
        #expect(address(.smb, "nas.local.", 445) == "nas.local")
        #expect(address(.smb, "nas.local.", 4450) == "nas.local:4450")
        #expect(address(.webdav, "nas.local.", 80) == "http://nas.local")
        #expect(address(.webdav, "nas.local", 5005, "/dav/") == "http://nas.local:5005/dav")
        #expect(address(.webdavs, "nas.local", 443, "my films/a?b") == "https://nas.local/my%20films/a%3Fb")
        #expect(address(.webdavs, "nas.local", 80, "/") == "https://nas.local:80")
        #expect(address(.webdav, "fe80::1", 80) == "http://[fe80::1]")
    }

    @Test func oneRowPerMachineAndKindSharesFirstThenByName() {
        let servers = NearbyRules.servers([
            found("Zeta", .webdav, host: "zeta.local"),
            found("Attic", .webdavs, host: "attic.local"),
            found("Attic", .webdav, host: "Attic.local."),
            found("Office", .smb, host: "office.local"),
            found("书房 NAS", .smb, host: "study.local"),
            found("Study again", .smb, host: "study.local"),
            found("Office", .webdav, host: "office.local"),
        ])
        #expect(servers.map(\.name) == ["Office", "Study again", "Attic", "Office", "Zeta"])
        #expect(servers.map(\.kind) == [.smb, .smb, .webdav, .webdav, .webdav])
        // The encrypted one of the two.
        #expect(servers[2].address == "https://attic.local")
        #expect(Set(servers.map(\.id)).count == servers.count)
    }

    @Test func namesStayAsTheyAre() {
        let name = "客厅 📺  Living Room"
        #expect(NearbyRules.servers([found(name, .smb, host: "a.local")]).first?.name == name)
    }

    @Test func aSourceOnTheSameHostOfTheSameKindCountsAsAdded() {
        let server = NearbyRules.servers([found("NAS", .smb, host: "nas.local")])[0]
        func source(_ kind: SourceKind, _ address: String) -> SourceItem {
            SourceItem(id: 1, kind: kind, name: "n", displayAddress: address, state: .online)
        }
        #expect(NearbyRules.isAdded(server, sources: [source(.smb, "smb://NAS.local/video")]))
        #expect(!NearbyRules.isAdded(server, sources: [source(.webdav, "http://nas.local/")]))
        #expect(!NearbyRules.isAdded(server, sources: [source(.smb, "smb://other.local/")]))
    }

    @Test func privateAndLocalAddresses() {
        for address in [
            "nas.local", "http://nas.local:8080/dav", "192.168.1.20", "smb://10.0.0.2/x", "172.16.0.1",
            "172.31.255.1", "169.254.3.4", "http://[fe80::1]:80", "[fd12::2]",
        ] {
            #expect(NearbyRules.isLocalAddress(address), Comment(rawValue: address))
        }
        for address in [
            "example.com", "https://nas.example.org", "8.8.8.8", "172.32.0.1", "11.0.0.1", "nas",
            "192.168.example.com", "[2001:db8::1]",
        ] {
            #expect(!NearbyRules.isLocalAddress(address), Comment(rawValue: address))
        }
    }
}

/// A clock that only moves when the test says so.
private actor HeldClock {
    private(set) var asked: [Duration] = []
    private var waiting: [(Duration, CheckedContinuation<Void, Never>)] = []

    func sleep(_ duration: Duration) async {
        asked.append(duration)
        await withCheckedContinuation { waiting.append((duration, $0)) }
    }

    /// Ends the waits of one length, or all of them.
    func release(_ duration: Duration? = nil) {
        let due = waiting.filter { duration == nil || $0.0 == duration }
        waiting.removeAll { duration == nil || $0.0 == duration }
        due.forEach { $0.1.resume() }
    }

    var held: Int { waiting.count }
    func isHolding(_ duration: Duration) -> Bool { waiting.contains { $0.0 == duration } }
}

private nonisolated final class FakeBrowser: NearbyBrowsing, @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: AsyncStream<NearbyBrowseEvent>.Continuation?
    private var browsed = 0
    private var ended = 0

    var starts: Int { lock.withLock { browsed } }
    var stops: Int { lock.withLock { ended } }

    func events() -> AsyncStream<NearbyBrowseEvent> {
        AsyncStream { continuation in
            lock.withLock {
                browsed += 1
                self.continuation = continuation
            }
            continuation.onTermination = { _ in self.lock.withLock { self.ended += 1 } }
        }
    }

    func send(_ event: NearbyBrowseEvent) {
        _ = lock.withLock { continuation }?.yield(event)
    }
}

private actor FakeResolver: NearbyResolving {
    var hosts: [String: String] = [:]
    private(set) var asked: [String] = []

    func set(_ name: String, _ host: String?) { hosts[name] = host }

    func resolve(_ service: NearbyService) async -> NearbyTarget? {
        asked.append(service.name)
        return hosts[service.name].map { NearbyTarget(host: $0, port: service.type.defaultPort) }
    }

    func isThisDevice(_ host: String) async -> Bool { host == "me.local" }
}

/// Collects what a stream reports.
private actor Reports {
    private(set) var all: [NearbyUpdate] = []
    func add(_ update: NearbyUpdate) { all.append(update) }
}

@Suite("Nearby search", .timeLimit(.minutes(1)))
struct NearbySearchTests {
    private let browser = FakeBrowser()
    private let resolver = FakeResolver()
    private let clock = HeldClock()
    private let reports = Reports()

    private func start(asks: NearbyAsks? = nil) -> Task<Void, Never> {
        let stream = NearbyDiscovery.updates(
            browser: browser, resolver: resolver, asks: asks, sleep: { [clock] in await clock.sleep($0) })
        return Task { [reports] in
            for await update in stream { await reports.add(update) }
        }
    }

    private func until(_ condition: () async -> Bool) async {
        for _ in 0..<500 {
            if await condition() { return }
            try? await Task.sleep(for: .milliseconds(5))
        }
        Issue.record("timed out")
    }

    /// Lets the events just sent be handled.
    private func pause() async { try? await Task.sleep(for: .milliseconds(50)) }

    private func services(_ names: String...) -> NearbyBrowseEvent {
        .services(.smb, Set(names.map { NearbyService(name: $0, type: .smb) }))
    }

    @Test func changesCloseTogetherArriveAsOneAndLeaveWithTheServer() async {
        await resolver.set("A", "a.local")
        await resolver.set("B", "b.local")
        await resolver.set("Mine", "me.local")
        let task = start()
        browser.send(services("A"))
        browser.send(services("A", "B", "Mine"))
        await pause()
        #expect(await reports.all.isEmpty)
        #expect(await clock.asked == [NearbyDiscovery.holdBack])
        await clock.release()
        await until { await reports.all.count == 1 }
        #expect(await reports.all.last?.servers.map(\.name) == ["A", "B"])

        browser.send(services("B"))
        await until { await clock.held == 1 }
        await clock.release()
        await until { await reports.all.count == 2 }
        #expect(await reports.all.last?.servers.map(\.name) == ["B"])
        task.cancel()
    }

    /// Lets the next report out and waits for it.
    private func report(_ count: Int) async {
        await until { await clock.isHolding(NearbyDiscovery.holdBack) }
        await clock.release(NearbyDiscovery.holdBack)
        await until { await reports.all.count == count }
    }

    private func rows() async -> [String] {
        await reports.all.last?.servers.map { "\($0.name)=\($0.address)" } ?? []
    }

    private func asked(_ name: String) async -> Int {
        await resolver.asked.filter { $0 == name }.count
    }

    private func waits() async -> [Duration] {
        await clock.asked.filter { $0 != NearbyDiscovery.holdBack }
    }

    @Test func oneThatDoesNotAnswerIsAskedAgainLessAndLessOften() async {
        let task = start()
        browser.send(services("Slow"))
        await report(1)
        // Listed, with no address to show.
        #expect(await rows() == ["Slow="])
        let delays: [Duration] = [.seconds(2), .seconds(5), .seconds(10), .seconds(30), .seconds(30)]
        for (index, delay) in delays.enumerated() {
            await until { await waits().count == index + 1 }
            #expect(await waits().last == delay)
            #expect(await asked("Slow") == index + 1)
            await clock.release(delay)
        }
        await until { await asked("Slow") == 6 }
        await resolver.set("Slow", "slow.local")
        await until { await waits().count == 6 }
        await clock.release(.seconds(30))
        await report(2)
        #expect(await rows() == ["Slow=slow.local"])
        #expect(await asked("Slow") == 7)
        task.cancel()
    }

    @Test func askingByHandDoesNotWait() async {
        let asks = NearbyAsks()
        let task = start(asks: asks)
        browser.send(services("Slow"))
        await report(1)
        await until { await waits().count == 1 }
        await resolver.set("Slow", "slow.local")
        asks.ask(NearbyRules.pendingID(NearbyService(name: "Slow", type: .smb)))
        await until { await asked("Slow") == 2 }
        await report(2)
        #expect(await rows() == ["Slow=slow.local"])
        task.cancel()
    }

    @Test func aServerThatLeavesIsNotAskedAgain() async {
        let task = start()
        browser.send(services("Slow"))
        await report(1)
        await until { await waits().count == 1 }
        browser.send(services())
        await report(2)
        #expect(await rows().isEmpty)
        await clock.release(.seconds(2))
        await pause()
        #expect(await asked("Slow") == 1)
        task.cancel()
    }

    @Test func closingThePageEndsTheAsking() async {
        let asks = NearbyAsks()
        let task = start(asks: asks)
        browser.send(services("Slow"))
        await report(1)
        await until { await waits().count == 1 }
        task.cancel()
        await until { browser.stops == 1 }
        await pause()
        await clock.release(.seconds(2))
        asks.ask(NearbyRules.pendingID(NearbyService(name: "Slow", type: .smb)))
        await pause()
        #expect(await asked("Slow") == 1)
    }

    @Test func thisDeviceIsNeitherListedNorAskedAgain() async {
        await resolver.set("Mine", "me.local")
        await resolver.set("A", "a.local")
        let task = start()
        browser.send(services("A", "Mine"))
        await report(1)
        #expect(await rows() == ["A=a.local"])
        browser.send(services("A", "Mine"))
        await pause()
        #expect(await asked("Mine") == 1)
        #expect(await waits().isEmpty)
        task.cancel()
    }

    @Test func refusalIsReported() async {
        let task = start()
        browser.send(.denied(true))
        await until { await clock.held == 1 }
        await clock.release()
        await until { await reports.all.last?.denied == true }
        task.cancel()
    }

    @Test func nothingBrowsesUntilAskedAndItStopsWithTheReader() async {
        #expect(browser.starts == 0)
        let task = start()
        #expect(browser.starts == 1)
        #expect(browser.stops == 0)
        task.cancel()
        await until { browser.stops == 1 }
    }
}
