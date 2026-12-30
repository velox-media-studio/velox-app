// The library page on top of the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated final class CoreLibraryBrowseClient: LibraryBrowseClient, @unchecked Sendable {
    static let longUnwatchedDays: UInt32 = 30
    static let changeInterval: Duration = .seconds(1)
    static let retryLimit = 4

    private let host: CoreHost
    private let retryTimeout: Duration
    private let now: @Sendable () -> Date
    private let timeZone: @Sendable () -> TimeZone
    private let firstScans = FirstScans()

    init(
        host: CoreHost,
        retryTimeout: Duration = .seconds(10),
        now: @escaping @Sendable () -> Date = { Date() },
        timeZone: @escaping @Sendable () -> TimeZone = { .current }
    ) {
        self.host = host
        self.retryTimeout = retryTimeout
        self.now = now
        self.timeZone = timeZone
    }

    func overview() async throws -> LibraryOverview {
        try await libraryCall {
            let services = try await host.openServices()
            let scanningBefore = Self.isScanning(services)
            let scan = try await firstScans.progress(services)
            var overview = LibraryOverview(try await services.library.getLibraryOverview())
            overview.scan = scan
            // A scan under way may still recognize something.
            if scanningBefore || Self.isScanning(services) { overview.unrecognized = nil }
            return overview
        }
    }

    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage {
        try await libraryCall {
            let services = try await host.openServices()
            let page = try await services.library.getLibraryPage(query: FfiLibraryQuery(
                filter: Self.filter(query), sort: query.sort.ffi, direction: query.direction.ffi,
                limit: UInt32(clamping: limit), offset: UInt32(clamping: offset)))
            return WallPage(
                items: page.items.map(WallItem.init), total: Int(clamping: page.total),
                revision: page.revision)
        }
    }

    func sections(_ query: WallQuery) async throws -> [WallSection] {
        // The offset in effect now, which includes daylight saving time.
        let minutes = Int32(timeZone().secondsFromGMT(for: now()) / 60)
        return try await libraryCall {
            let services = try await host.openServices()
            return try await services.library.getLibrarySections(
                filter: Self.filter(query), sort: query.sort.ffi, direction: query.direction.ffi,
                utcOffsetMinutes: minutes
            ).sections.map(WallSection.init)
        }
    }

    func continueWatching(limit: Int) async throws -> [ContinueItem] {
        try await libraryCall {
            let services = try await host.openServices()
            return try await services.library.getContinueWatching(limit: UInt32(clamping: limit))
                .map(ContinueItem.init)
        }
    }

    func updates() -> AsyncStream<LibraryUpdate> {
        // Subscribe before reading the current state, so nothing falls between.
        let library = host.events.libraryChanges()
        let sources = PlainRecords(stream: host.events.sourceChanges())
        let scans = PlainRecords(stream: host.events.scanChanges())
        let host = host
        let firstScans = firstScans
        return AsyncStream { continuation in
            let task = Task.detached {
                // Either kind of change can alter the list or what is offline.
                let (recheck, poke) = AsyncStream.makeStream(
                    of: Void.self, bufferingPolicy: .bufferingNewest(1))
                let services = try? await host.openServices()
                var known: Set<SourceMark>?
                var sent: ScanProgress??
                if let services {
                    known = try? await SourceMark.all(services)
                    // A scan already under way is not reported again.
                    if let progress = try? await firstScans.progress(services) {
                        continuation.yield(.scan(progress))
                        sent = .some(progress)
                    }
                }
                let baseline = known
                let initialScan = sent
                await withTaskGroup(of: Void.self) { group in
                    group.addTask {
                        // What arrives while this sleeps is merged into the
                        // newest revision, which is read next.
                        for await revision in library {
                            continuation.yield(.changed(revision))
                            poke.yield()
                            do { try await Task.sleep(for: Self.changeInterval) } catch { break }
                        }
                        poke.finish()
                    }
                    group.addTask {
                        for await _ in sources.stream { poke.yield() }
                    }
                    group.addTask {
                        var known = baseline
                        for await _ in recheck {
                            guard let services = try? await host.openServices(),
                                  let current = try? await SourceMark.all(services),
                                  current != known
                            else { continue }
                            known = current
                            continuation.yield(.sources)
                        }
                    }
                    group.addTask {
                        var sent = initialScan
                        for await _ in scans.stream {
                            guard let services = try? await host.openServices() else { continue }
                            // Not `try?`: nil is the news that the scan is over.
                            let progress: ScanProgress?
                            do { progress = try await firstScans.progress(services) } catch { continue }
                            guard sent != .some(progress) else { continue }
                            sent = .some(progress)
                            continuation.yield(.scan(progress))
                        }
                    }
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func retryOffline() async {
        guard let services = try? await host.openServices(),
              let offline = try? await SourceMark.all(services).filter({ !$0.available })
        else { return }
        let ids = offline.map(\.id)
        let timeout = retryTimeout
        await withTaskGroup(of: Void.self) { group in
            group.addTask { try? await Task.sleep(for: timeout) }
            group.addTask {
                await forEachConcurrently(ids, limit: Self.retryLimit) { id in
                    guard !Task.isCancelled else { return }
                    let check = CoreOperation { cancel in
                        _ = try await services.sources.check(sourceId: id, cancel: cancel)
                    }
                    // The overview read afterwards says what is still offline.
                    _ = try? await check.result()
                }
            }
            // The answers or the time limit, whichever comes first.
            _ = await group.next()
            group.cancelAll()
        }
    }

    private static func isScanning(_ services: CoreServices) -> Bool {
        services.core.scanStates().contains { !$0.phase.isFinal }
    }

    private static func filter(_ query: WallQuery) -> FfiLibraryFilter {
        let category: FfiLibraryCategory? = switch query.category {
        case .all: nil
        case .movie: .movie
        case .show: .show
        case .animation: .animation
        }
        let year = query.year.map { UInt16(clamping: $0) }
        return FfiLibraryFilter(
            mediaType: nil, sourceId: nil, watched: query.unwatched ? false : nil,
            genre: query.genre, yearMin: year, yearMax: year,
            resolution: query.uhd4K ? .uhd4k : nil, hdrFormat: nil, keyword: nil,
            category: category,
            longUnwatchedDays: query.longUnwatched ? longUnwatchedDays : nil,
            anyHdr: query.hdr)
    }
}

/// What of a source the library page shows.
nonisolated private struct SourceMark: Hashable {
    var id: UInt64
    var available: Bool

    static func all(_ services: CoreServices) async throws -> Set<SourceMark> {
        Set(try await services.library.listSources().map {
            SourceMark(id: $0.id, available: $0.available)
        })
    }
}

/// Which of the scans under way are of sources that had never been scanned.
///
/// The core records a scan as completed once the folders are walked, while
/// titles may still be being recognized, so a source found unscanned when its
/// scan is first seen stays so until that scan ends.
nonisolated final class FirstScans: @unchecked Sendable {
    private let lock = NSLock()
    private var unscanned: Set<UInt64> = []

    /// Progress of the first scan of the library; nil when none is running.
    func progress(_ services: CoreServices) async throws -> ScanProgress? {
        let states = services.core.scanStates()
        let active = states.filter { !$0.phase.isFinal }
        guard !active.isEmpty else {
            lock.withLock { unscanned = [] }
            return nil
        }
        let sources = try await services.library.listSources()
        var scanned: [UInt64: Bool] = [:]
        for source in sources {
            var done = source.lastScanStatus == .completed
            // A later scan that failed leaves the titles of the earlier one.
            if !done, source.lastScanStatus != nil {
                done = try await hasTitles(source.id, services)
            }
            scanned[source.id] = done
        }
        let activeIds = Set(active.map(\.sourceId))
        let first = lock.withLock {
            unscanned.formIntersection(activeIds)
            unscanned.formUnion(activeIds.filter { scanned[$0] == false })
            return unscanned
        }
        let finished = Set(states.compactMap { state -> UInt64? in
            if case .completed = state.phase { return state.sourceId }
            return nil
        })
        let libraryScanned = sources.contains { source in
            !first.contains(source.id) && (scanned[source.id] == true || finished.contains(source.id))
        }
        if libraryScanned { return nil }
        return Self.sum(active, sources: sources)
    }

    private func hasTitles(_ sourceId: UInt64, _ services: CoreServices) async throws -> Bool {
        try await services.library.getLibraryPage(query: FfiLibraryQuery(
            filter: FfiLibraryFilter(
                mediaType: nil, sourceId: sourceId, watched: nil, genre: nil, yearMin: nil,
                yearMax: nil, resolution: nil, hdrFormat: nil, keyword: nil),
            sort: .addedAt, direction: .desc, limit: 1, offset: 0)).total > 0
    }

    /// Several scans at once add up; the name is of one that is recognizing.
    static func sum(_ active: [FfiScanState], sources: [FfiSource]) -> ScanProgress? {
        var recognized: UInt64 = 0
        var done: UInt64 = 0
        var total: UInt64 = 0
        var listed = true
        for state in active {
            if case .identifying(let found, let filesDone, let filesTotal, let listingDone) = state.phase {
                recognized += found
                done += filesDone
                total += filesTotal
                listed = listed && listingDone
            } else {
                listed = false
            }
        }
        func rank(_ phase: FfiScanPhase) -> Int {
            switch phase {
            case .identifying: 0
            case .listing: 1
            default: 2
            }
        }
        let shown = active.min { (rank($0.phase), $0.sourceId) < (rank($1.phase), $1.sourceId) }
        guard let shown, let source = sources.first(where: { $0.id == shown.sourceId }) else { return nil }
        return ScanProgress(
            sourceName: source.name, recognized: Int(clamping: recognized),
            scannedFiles: Int(clamping: done), totalFiles: listed ? Int(clamping: total) : nil)
    }
}
