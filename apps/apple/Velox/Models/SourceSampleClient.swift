// Debug-only sample sources: the made-up folder tree of the UI prototype.
#if DEBUG
import Foundation

nonisolated final class SampleSourcesClient: SourcesClient, LocalFolderAdding, LocalFolderRelocating, FileDetailsProviding,
    @unchecked Sendable
{
    static let videosID: UInt64 = 1
    static let downloadsID: UInt64 = 2
    static let recordingsID: UInt64 = 3
    static let appFolderID: UInt64 = 4
    static let nasID: UInt64 = 10
    static let jellyfinID: UInt64 = 11
    static let webdavID: UInt64 = 12

    /// What is going on right now, for the tests.
    struct Activity: Equatable {
        var reading = 0
        var reads = 0
        var counting = 0
    }

    var activity: Activity { locked { running } }

    fileprivate func note(_ change: (inout Activity) -> Void) { locked { change(&running) } }

    /// The state name used by `-uiCase`, as in the prototype.
    let caseName: String
    private let locale: Locale
    private let lock = NSLock()
    private var running = Activity()
    private var watched: [String: Bool] = [:]
    private var library: Set<String> = []
    private var pins: [FolderRef]
    private var addedFolders: [SourceItem] = []
    private var listeners: [UUID: AsyncStream<SourcesUpdate>.Continuation] = [:]
    /// Added sources that show the folders of another one.
    private var aliases: [UInt64: UInt64] = [:]
    /// What the settings pages changed.
    private var removedSources: Set<UInt64> = []
    private var changed: [UInt64: SourceItem] = [:]
    private var folderRules: [UInt64: [LibraryFolderRule]] = [:]
    private var scanTasks: [UInt64: Task<Void, Never>] = [:]
    /// Told when a source is added, so that the sample library follows.
    var onAdd: (@Sendable (String) -> Void)?

    init(caseName: String = "default", locale: Locale = Locale(identifier: "zh-Hans")) {
        self.caseName = caseName
        self.locale = locale
        pins = [
            FolderRef(sourceId: Self.nasID, path: "影音/动画/山海巡夜人"),
            FolderRef(sourceId: Self.nasID, path: "影音/电影"),
            FolderRef(sourceId: Self.downloadsID),
            FolderRef(sourceId: Self.nasID, path: "影音/家庭录像"),
        ]
        library = ["10/影音/电影", "10/影音/剧集", "10/影音/动画", "1/"]
    }

    var capabilities: SourcesCapabilities {
        SourcesCapabilities(
            pin: true, libraryMembership: true, scan: true, markWatched: true, reconnect: true,
            chooseFolder: true, moviePage: true
        )
    }

    /// The folder a `-uiCase` state starts in.
    var initialRoute: SourceRoute {
        func server(_ path: String) -> SourceRoute { .folder(FolderRef(sourceId: Self.jellyfinID, path: path)) }
        func nas(_ path: String) -> SourceRoute { .folder(FolderRef(sourceId: Self.nasID, path: path)) }
        switch caseName {
        case "folder", "menu", "info", "slow", "slowcached", "slowoffline": return nas("影音/电影")
        case "grid": return nas("影音/动画/山海巡夜人")
        case "big", "notes": return nas("影音/家庭录像")
        case "offline": return .folder(FolderRef(sourceId: Self.webdavID))
        case "denied": return nas("备份")
        case "empty": return nas("待整理")
        case "loading": return nas("影音/剧集")
        case "login": return .folder(FolderRef(sourceId: Self.nasID))
        case "local": return .local
        case "server", "server-password", "server-moved", "server-offline":
            return .folder(FolderRef(sourceId: Self.jellyfinID))
        case "server-movies": return server(SampleServer.movies)
        case "server-shows": return server(SampleServer.shows)
        case "server-series": return server(SampleServer.series)
        case "server-season": return server(SampleServer.season)
        default: return .home
        }
    }

    // MARK: Sources

    func sources() async throws -> [SourceItem] {
        let all = allSources()
        return locked { all.filter { !removedSources.contains($0.id) }.map { changed[$0.id] ?? $0 } }
    }

    private func allSources() -> [SourceItem] {
        if caseName == "nosources" { return locked { addedFolders } }
        let lastSeen = Self.epoch("2026-12-26")
        func local(_ id: UInt64, _ name: String, address: String) -> SourceItem {
            SourceItem(id: id, kind: .local, name: name, displayAddress: address, state: .online, libraryItemCount: 4)
        }
        let scanned = Int64(Self.today(hour: 20, minute: 14))
        // The four sources of the design's settings pages.
        if caseName.hasPrefix("settings") {
            func item(
                _ id: UInt64, _ kind: SourceKind, _ name: String, _ address: String, _ count: UInt64,
                state: SourceState = .online, at: Int64?
            ) -> SourceItem {
                SourceItem(
                    id: id, kind: kind, name: name, displayAddress: address,
                    username: kind == .local ? nil : "guest", state: state, lastScanAtEpochSec: at,
                    lastScanResult: at == nil ? nil : .completed, libraryItemCount: count, checkOnOpen: true)
            }
            let nas: SourceState = switch caseName {
            case "settings-password": .wrongPassword
            case "settings-certificate":
                .certificateChanged(expected: ["00"], presented: SampleSourceSetupClient.certificate)
            case "settings-keychain": .keychainUnavailable
            default: .online
            }
            let device: SourceState = caseName == "settings-gone" ? .notFound : .online
            return [
                item(Self.videosID, .local, DeviceName.name(locale), "local-1", 12, state: device, at: scanned),
                item(Self.nasID, .smb, "客厅 NAS", "192.168.1.20", 105, state: nas, at: scanned),
                item(Self.jellyfinID, .jellyfin, "书房 Jellyfin", "192.168.1.31:8096", 59,
                     state: caseName == "settings-server-password" ? .wrongPassword
                         : caseName == "settings-server-moved" ? .offline : .online,
                     at: scanned),
                item(Self.webdavID, .webdav, "老家 WebDAV", "home.example/dav", 38, state: .offline,
                     at: lastSeen),
            ] + locked { addedFolders }
        }
        let server: SourceState = switch caseName {
        case "server-password": .wrongPassword
        case "server-moved", "server-offline": .offline
        default: .online
        }
        var result = [
            local(Self.videosID, "影片", address: "local-1"),
            local(Self.downloadsID, "下载", address: "local-2"),
            local(Self.recordingsID, "录屏", address: "local-3"),
            local(Self.appFolderID, "Velox 文件夹", address: appFolderAddress),
        ]
        result += locked { addedFolders }
        result += [
            SourceItem(
                id: Self.nasID, kind: .smb, name: "客厅 NAS", displayAddress: "192.168.1.20", username: "guest",
                state: caseName == "login" ? .wrongPassword : .online, libraryItemCount: 105
            ),
            SourceItem(
                id: Self.jellyfinID, kind: .jellyfin, name: "书房 Jellyfin", displayAddress: "192.168.1.31:8096",
                username: "guest", state: server, libraryItemCount: 59
            ),
            SourceItem(
                id: Self.webdavID, kind: .webdav, name: "老家 WebDAV", displayAddress: "home.example/dav",
                username: "guest", state: .offline, lastConnectedAtEpochSec: lastSeen, libraryItemCount: 38
            ),
        ]
        return result
    }

    func updates() -> AsyncStream<SourcesUpdate> {
        AsyncStream { continuation in
            let id = UUID()
            locked { listeners[id] = continuation }
            continuation.onTermination = { [weak self] _ in
                self?.locked { _ = self?.listeners.removeValue(forKey: id) }
            }
            if caseName != "nosources", !locked({ removedSources.contains(Self.nasID) }) {
                continuation.yield(.scan(ScanState(
                    sourceId: Self.nasID,
                    phase: .identifying(recognized: 41, filesDone: 64, filesTotal: 105, listingDone: true)
                )))
            }
        }
    }

    func addLocalFolder(_ url: URL) async throws {
        locked {
            let id = UInt64(100 + addedFolders.count)
            addedFolders.append(SourceItem(
                id: id, kind: .local, name: url.lastPathComponent, displayAddress: "local-\(id)", state: .online
            ))
        }
        send(.library)
    }

    /// Keeps a source added through `SampleSourceSetupClient`.
    func add(_ source: SourceItem, showingFoldersOf other: UInt64, scanning: Bool) {
        locked {
            addedFolders.append(source)
            aliases[source.id] = other
        }
        send(.library)
        if scanning { send(.scan(ScanState(sourceId: source.id, phase: .listing))) }
        onAdd?(source.name)
    }

    private func treeSource(_ id: UInt64) -> UInt64 { locked { aliases[id] ?? id } }

    func reconnect(source: UInt64) async throws {
        if source == Self.webdavID {
            try await Task.sleep(for: .milliseconds(600))
            throw SourceError.offline
        }
    }

    // MARK: Folders

    func openFolder(_ folder: FolderRef, order: FolderOrder, showAll: Bool) -> any FolderListing {
        SampleListing(client: self, folder: folder, order: order, showAll: showAll)
    }

    func summarize(source: UInt64, paths: [String]) -> any FolderSummaries {
        SampleSummaries(client: self, source: source, paths: paths)
    }

    func pinnedFolders() async throws -> [FolderRef] {
        caseName == "nosources" ? [] : locked { pins }
    }

    func setPinned(_ pinned: Bool, folder: FolderRef) async throws {
        locked {
            pins.removeAll { $0 == folder }
            if pinned { pins.insert(folder, at: 0) }
        }
        send(.library)
    }

    func setInLibrary(_ included: Bool, folder: FolderRef) async throws {
        let key = Self.key(folder)
        locked {
            if included { library.insert(key) } else { library.remove(key) }
        }
        send(.library)
    }

    /// A scan that finds three new titles after a moment.
    func startScan(_ folder: FolderRef) async throws {
        let id = folder.sourceId
        send(.scan(ScanState(sourceId: id, path: folder.path, phase: .listing)))
        let task = Task { [weak self] in
            for done in [UInt64(64), 105] {
                try? await Task.sleep(for: .seconds(2))
                guard let self, !Task.isCancelled else { return }
                if done < 105 {
                    self.send(.scan(ScanState(sourceId: id, phase: .identifying(
                        recognized: 41, filesDone: done, filesTotal: 105, listingDone: true))))
                } else {
                    await self.change(id) {
                        $0.lastScanAtEpochSec = Int64(Date().timeIntervalSince1970)
                        $0.lastScanResult = .completed
                    }
                    self.send(.scan(ScanState(
                        sourceId: id, phase: .completed(added: 3, unmatched: 0, metadata: .ok))))
                }
            }
        }
        locked {
            scanTasks[id]?.cancel()
            scanTasks[id] = task
        }
    }

    func cancelScan(source: UInt64) async throws {
        locked { scanTasks.removeValue(forKey: source) }?.cancel()
        send(.scan(ScanState(sourceId: source, phase: .cancelled)))
    }

    // MARK: Settings

    /// Changes a saved source and tells the screens.
    func change(_ id: UInt64, _ edit: (inout SourceItem) -> Void) async {
        guard var item = try? await sources().first(where: { $0.id == id }) else { return }
        edit(&item)
        locked { changed[id] = item }
        send(.library)
    }

    func removeSource(_ id: UInt64) {
        locked {
            scanTasks.removeValue(forKey: id)?.cancel()
            removedSources.insert(id)
            pins.removeAll { $0.sourceId == id }
        }
        send(.library)
    }

    func relocateLocalFolder(source: UInt64, url: URL) async throws {
        await change(source) { $0.state = .online }
    }

    func rules(_ id: UInt64) -> [LibraryFolderRule] {
        if let saved = locked({ folderRules[id] }) { return saved }
        func rule(_ path: String, _ kind: FolderKind) -> LibraryFolderRule {
            LibraryFolderRule(path: path, included: true, kind: kind)
        }
        switch id {
        case Self.nasID: return [rule("影音/电影", .movie), rule("影音/剧集", .show), rule("影音/动画", .auto)]
        case Self.videosID: return [rule("", .auto)]
        case Self.jellyfinID:
            return [rule(SampleServer.movies, .movie), rule(SampleServer.shows, .show),
                    rule(SampleServer.animation, .show)]
        case Self.webdavID: return [rule("旧片", .movie)]
        default: return []
        }
    }

    func setRules(_ rules: [LibraryFolderRule], source: UInt64) async throws {
        locked { folderRules[source] = rules }
        send(.library)
        if rules.contains(where: \.included) { try await startScan(FolderRef(sourceId: source)) }
    }

    private static func today(hour: Int, minute: Int) -> Int {
        let date = Calendar.current.date(bySettingHour: hour, minute: minute, second: 0, of: Date()) ?? Date()
        return Int(date.timeIntervalSince1970)
    }

    func setWatched(_ value: Bool, entries: [FolderEntry], in folder: FolderRef) async throws {
        locked {
            for entry in entries { watched["\(folder.sourceId)/\(entry.path)"] = value }
        }
        send(.library)
    }

    /// The snapshot of a folder, or the reason it cannot be read.
    func snapshot(_ folder: FolderRef, order: FolderOrder, showAll: Bool) throws -> FolderSnapshot {
        if caseName == "login", folder.sourceId == Self.nasID { throw SourceError.wrongPassword }
        if folder.sourceId == Self.webdavID, !folder.isRoot { throw SourceError.offline }
        if treeSource(folder.sourceId) == Self.nasID, folder.path == "备份" {
            throw SourceError.permissionDenied(account: "guest")
        }
        if folder.sourceId == Self.jellyfinID {
            if caseName == "server-password" { throw SourceError.wrongPassword }
            if caseName == "server-moved" || caseName == "server-offline" { throw SourceError.offline }
        }
        guard var all = entries(folder) else { throw SourceError.notFound }
        // A long folder with an empty file and one that is not shown.
        if caseName == "notes", folder.path == "影音/家庭录像" {
            let base = folder.path + "/"
            all.append(FolderEntry(
                name: "VID_00000000_000000.mp4", path: base + "VID_00000000_000000.mp4", isFolder: false,
                category: .video, sizeBytes: 0))
            all.append(FolderEntry(
                name: "cover.jpg", path: base + "cover.jpg", isFolder: false, category: .photo, sizeBytes: 2000))
        }
        let hidden = all.filter { $0.category == .other || $0.category == .photo }
        let shown = showAll ? all : all.filter { $0.isFolder || $0.category == .video }
        var snapshot = FolderSnapshot(
            path: folder.path,
            // A server's libraries keep the server's order.
            entries: folder.sourceId == Self.jellyfinID && folder.isRoot
                ? shown : SourceRules.sorted(shown, order: order, locale: locale),
            complete: true,
            hiddenOtherCount: showAll ? 0 : UInt64(hidden.count),
            readAtEpochSec: Self.epoch("2026-12-30")
        )
        if folder.sourceId == Self.webdavID {
            snapshot.stale = true
            snapshot.refreshProblem = .offline
            snapshot.readAtEpochSec = Self.epoch("2026-12-26")
        }
        return snapshot
    }

    func summary(_ folder: FolderRef) -> FolderSummary {
        var result = FolderSummary(path: folder.path)
        if treeSource(folder.sourceId) == Self.nasID, folder.path == "备份" {
            result.locked = true
            return result
        }
        if let stated = SampleTree.counts[Self.key(FolderRef(sourceId: treeSource(folder.sourceId), path: folder.path))] {
            (result.folderCount, result.videoCount, result.photoCount, result.otherCount) = stated
            return result
        }
        for entry in entries(folder) ?? [] {
            if entry.isFolder {
                result.folderCount += 1
            } else if entry.category == .video {
                result.videoCount += 1
            } else if entry.category == .photo {
                result.photoCount += 1
            } else {
                result.otherCount += 1
            }
        }
        return result
    }

    func details(for entry: FolderEntry) -> FileDetails? {
        guard !entry.isFolder, entry.category == .video, !entry.isAudio else { return nil }
        let name = entry.name
        let uhd = name.contains("2160p")
        let tags = SampleQuality.badges(fileName: name)
        var picture = uhd ? "3840 × 1608" : "1920 × 1080"
        if tags.contains(.dolbyVision) {
            picture += "，杜比视界"
        } else if tags.contains(where: { $0.group == .dynamicRange }) {
            picture += "，HDR"
        }
        let audio = name.contains("TrueHD") ? "TrueHD 7.1" : name.contains("DDP") ? "DD+ 5.1" : "AAC 立体声"
        let hasSubtitle = SampleTree.subtitled.contains { name.hasPrefix($0) }
        return FileDetails(video: picture, audio: audio, subtitle: hasSubtitle ? "同名 .srt，简体中文" : nil)
    }

    private func entries(_ folder: FolderRef) -> [FolderEntry]? {
        let tree = FolderRef(sourceId: treeSource(folder.sourceId), path: folder.path)
        let found = tree.sourceId == Self.jellyfinID ? SampleServer.entries(tree) : SampleTree.entries(tree)
        guard var list = found else { return nil }
        let (marks, included, pinned) = locked { (watched, library, pins) }
        for index in list.indices {
            let ref = FolderRef(sourceId: folder.sourceId, path: list[index].path)
            if list[index].isFolder {
                list[index].inLibrary = included.contains(Self.key(ref))
                list[index].pinned = pinned.contains(ref)
            } else if let mark = marks["\(folder.sourceId)/\(list[index].path)"] {
                list[index].watched = mark
                list[index].progress?.watched = mark
                if !mark { list[index].progress = nil }
            }
        }
        return list
    }

    private static func key(_ folder: FolderRef) -> String { "\(folder.sourceId)/\(folder.path)" }

    static func epoch(_ day: String) -> Int64 {
        let parts = day.split(separator: "-").compactMap { Int($0) }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let date = calendar.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2], hour: 12))!
        return Int64(date.timeIntervalSince1970)
    }

    private func send(_ update: SourcesUpdate) {
        for listener in locked({ Array(listeners.values) }) { listener.yield(update) }
    }

    private func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }
}

private nonisolated final class SampleListing: FolderListing, @unchecked Sendable {
    /// One answer of `next()` and how long it takes to arrive.
    private struct Step {
        var wait: Duration
        var make: (FolderSnapshot) -> FolderSnapshot
    }

    private let client: SampleSourcesClient
    private let folder: FolderRef
    private let order: FolderOrder
    private let showAll: Bool
    private let lock = NSLock()
    private var steps: [Step]
    private var done = false

    init(client: SampleSourcesClient, folder: FolderRef, order: FolderOrder, showAll: Bool) {
        self.client = client
        self.folder = folder
        self.order = order
        self.showAll = showAll
        steps = Self.steps(client.caseName)
        client.note {
            $0.reading += 1
            $0.reads += 1
        }
    }

    private static func steps(_ caseName: String) -> [Step] {
        func part(_ fraction: Double) -> (FolderSnapshot) -> FolderSnapshot {
            { full in
                var part = full
                part.entries = Array(full.entries.prefix(Int(Double(full.entries.count) * fraction)))
                part.complete = false
                return part
            }
        }
        let cached: (FolderSnapshot) -> FolderSnapshot = { full in
            var old = full
            old.stale = true
            old.readAtEpochSec = SampleSourcesClient.epoch("2026-12-26")
            return old
        }
        switch caseName {
        case "slow":
            return [
                Step(wait: .milliseconds(350), make: part(0)), Step(wait: .milliseconds(450), make: part(0.5)),
                Step(wait: .milliseconds(700), make: { $0 }),
            ]
        case "slowcached":
            return [Step(wait: .milliseconds(350), make: cached), Step(wait: .milliseconds(1150), make: { $0 })]
        case "slowoffline":
            return [
                Step(wait: .milliseconds(350), make: cached),
                Step(wait: .milliseconds(650)) { full in
                    var old = cached(full)
                    old.refreshProblem = .offline
                    return old
                },
            ]
        default:
            return [Step(wait: .zero, make: { $0 })]
        }
    }

    func next() async throws -> FolderSnapshot? {
        if client.caseName == "loading", !folder.isRoot {
            try await Task.sleep(for: .seconds(3600))
        }
        guard let step = take() else {
            finish()
            return nil
        }
        do {
            if step.wait > .zero { try await Task.sleep(for: step.wait) }
            return step.make(try client.snapshot(folder, order: order, showAll: showAll))
        } catch {
            finish()
            throw error
        }
    }

    func cancel() { finish() }

    private func take() -> Step? {
        lock.lock()
        defer { lock.unlock() }
        return done || steps.isEmpty ? nil : steps.removeFirst()
    }

    private func finish() {
        lock.lock()
        let first = !done
        done = true
        lock.unlock()
        if first { client.note { $0.reading -= 1 } }
    }
}

private nonisolated final class SampleSummaries: FolderSummaries, @unchecked Sendable {
    private let client: SampleSourcesClient
    private let source: UInt64
    private let lock = NSLock()
    private var paths: [String]
    private var done = false

    init(client: SampleSourcesClient, source: UInt64, paths: [String]) {
        self.client = client
        self.source = source
        self.paths = paths.reversed()
        client.note { $0.counting += 1 }
    }

    func next() async throws -> FolderSummary? {
        guard let path = pop() else {
            cancel()
            return nil
        }
        return client.summary(FolderRef(sourceId: source, path: path))
    }

    func cancel() {
        lock.lock()
        let first = !done
        done = true
        paths = []
        lock.unlock()
        if first { client.note { $0.counting -= 1 } }
    }

    private func pop() -> String? {
        lock.lock()
        defer { lock.unlock() }
        return paths.popLast()
    }
}
#endif
