import Foundation
import Observation
@preconcurrency import VeloxCoreBindings
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// Position-only observable object. Updating it every ~250 ms invalidates only
/// views that read these fields (the progress bar), not the whole player page.
@MainActor
@Observable
public final class PlayerPosition {
    public var positionMs: UInt64 = 0
    public var bufferedMs: UInt64?
    var scrub = Scrub() {
        didSet {
            let active = scrub.targetMs != nil
            if active != isScrubbing { isScrubbing = active }
        }
    }
    /// Stored, so that a view reading it is not drawn again with every move.
    public private(set) var isScrubbing = false
    /// What the progress bar and the time beside it show.
    public var shownMs: UInt64 { scrub.targetMs ?? positionMs }

    func reset() {
        positionMs = 0
        bufferedMs = nil
        scrub.drop()
    }
}

/// Lets through only the session state of the page's current open. The state of a
/// new open can reach the main queue before the open call has returned its id,
/// so the newest such snapshot is held until the id is known.
struct PlayerOpenGate {
    private(set) var openId: UInt64?
    private var early: PlayerSnapshot?

    mutating func reset() {
        openId = nil
        early = nil
    }

    /// Returns the snapshot if it belongs to the current open.
    mutating func admit(_ snapshot: PlayerSnapshot) -> PlayerSnapshot? {
        guard let openId else {
            // Ids only grow, so a lower one belongs to a replaced open.
            if snapshot.openId >= (early?.openId ?? 0) { early = snapshot }
            return nil
        }
        return snapshot.openId == openId ? snapshot : nil
    }

    /// Records the id returned by the open call and releases the held snapshot.
    mutating func opened(_ id: UInt64) -> PlayerSnapshot? {
        openId = id
        defer { early = nil }
        return early?.openId == id ? early : nil
    }
}

/// Main-actor playback model wrapping the shared single engine/session/layer.
/// The real player screen (and future prototype screens) should talk to this
/// model only; all blocking session calls are funneled through `PlayerEngine`'s
/// serial background queue.
@MainActor
@Observable
public final class PlayerModel {
    public static let shared = PlayerModel()

    public let position = PlayerPosition()
    public let preview = PlayerPreview()
    public let layerHost = PlayerLayerHost()

    public private(set) var status: PlayerPlaybackStatus = .idle
    public private(set) var connection: PlayerConnection = .ok
    public internal(set) var title: String?
    public private(set) var durationMs: UInt64?
    public private(set) var paused = false
    public internal(set) var seeking = false
    public private(set) var seekable = false
    public private(set) var speed: Double = 1.0
    public private(set) var volume: Double = 100.0
    public private(set) var isMuted = false
    public private(set) var audioDelayMs: Int64 = 0
    public private(set) var subtitleDelayMs: Int64 = 0
    public private(set) var hwdecActive: String?
    /// What the picture is drawn through: `metal` or `moltenvk`.
    public private(set) var gpuContext: String?
    /// Draw with Metal where the player has it. Read when a file is opened.
    @ObservationIgnored public var prefersMetal = false
    /// The languages wanted for sound and text. Read when a file is opened.
    @ObservationIgnored public var trackLanguages = TrackLanguages()
    public private(set) var tracks: [PlayerTrackInfo] = []
    public private(set) var activeAudioTrackId: Int64?
    public private(set) var activeSubtitleTrackId: Int64?
    public private(set) var chapters: [PlayerChapterInfo] = []
    public private(set) var currentChapter: UInt32?
    public private(set) var errorInfo: PlayerErrorPresentation?
    /// Raw error text; the UI shows a localized category summary and puts this
    /// text inside the expandable details block.
    public var errorMessage: String? { errorInfo?.detail }
    public private(set) var isDownloading = false
    public private(set) var currentURL: URL?
    public private(set) var isShutDown = false
    public private(set) var debugCallbackCount = 0
    public private(set) var debugSeekCompletions = 0
    /// What was asked for from a source or the library; nil for local files.
    public private(set) var openRequest: PlayRequest?
    /// The source is being reached and nothing is loaded yet.
    public private(set) var isConnecting = false
    /// Why the source file did not open.
    public private(set) var sourceFailure: FfiSourceError?
    /// Something of a source or the library has played since the page opened,
    /// so what is shown of them is out of date.
    public private(set) var needsRefreshAfterClose = false
    /// The list being played: nil for a local file.
    public internal(set) var queue: FfiQueueState?
    public internal(set) var queueItems: [FfiQueueItem] = []
    /// The item playing, kept while a new list is being read.
    public internal(set) var currentItem: FfiQueueItem?
    /// Why the current item of the list could not be found or reached.
    public internal(set) var openError: FfiOpenError?
    @ObservationIgnored var listing = QueueListing<FfiQueueItem> { $0.key }
    /// Names an item of the list in the app's language. Set at launch.
    @ObservationIgnored public var nameItem: (@MainActor (FfiQueueItemKind) -> String)?
    /// The list asks for the player to be closed, as its settings say.
    @ObservationIgnored public var onCloseRequested: (@MainActor () -> Void)?
    private var sourceOpens = SourceOpenTracker()
    @ObservationIgnored var system = SystemPauseRules()
    /// Grows when a press of play was refused because other sound is on.
    public internal(set) var cannotPlayCount = 0
    /// Grows each time the app comes back to the screen.
    public internal(set) var returnCount = 0
    private var pendingSeekTargetMs: UInt64?
    /// The seek that ended a drag, until its picture is on screen.
    @ObservationIgnored private var seekLanding: SeekLanding? {
        didSet {
            let waiting = seekLanding != nil
            if waiting != awaitingSeekPicture { awaitingSeekPicture = waiting }
        }
    }
    public private(set) var awaitingSeekPicture = false

    // Security-scoped access bookkeeping (test-visible).
    public private(set) var securityScopeStarts = 0
    public private(set) var securityScopeStops = 0

    private let filePrepareQueue = SerialWorkQueue(label: "velox-file-prepare")
    private(set) var engine: PlayerEngine?
    /// Set at launch, before the first file is opened.
    @ObservationIgnored public var library: PlayerLibraryProvider?
    private var openTask: Task<Void, Never>?
    public internal(set) var playsOverNetwork = false
    var networkChanges = 0
    /// Seeks sent because a drag ended.
    private(set) var debugScrubSeeks = 0
    private var generation = 0
    private var openGate = PlayerOpenGate()
    private var displayTitle: String?
    private var activeScopedURL: URL?
    private var activeScopeStarted = false
    private var didDispatchOpen = false
    private var currentFileId: UInt64?
    /// Where positions of files opened on their own are kept.
    @ObservationIgnored public var positionStore = FilePositionStore()
    /// What the position of the open file is kept under; nil for a library file.
    private var positionKey: String?
    /// The player has said where it is, so there is a position to keep.
    private var positionHeard = false
    private var positionSavedAt = 0.0

    private init() {
        // On a Mac an app counts as in the background while it is hidden.
        #if os(macOS)
        let leftScreen = NSApplication.didHideNotification
        #else
        let leftScreen = UIApplication.didEnterBackgroundNotification
        #endif
        // Kept for the life of the app, like this model.
        _ = NotificationCenter.default.addObserver(forName: leftScreen, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.scrubCancelled()
                self?.saveFilePosition()
            }
        }
        observePreviewConditions()
        #if os(iOS)
        observeSystem()
        #endif
    }

    // MARK: - Opening and closing files

    /// `fileId` is the library's id for the file; progress is saved only with it.
    public func open(
        url: URL, title: String? = nil, startAtMs: UInt64? = nil, paused: Bool = false, fileId: UInt64? = nil
    ) {
        guard url.isFileURL else {
            failOpen("Only local files are supported.")
            return
        }
        leaveFilePosition()
        systemEvent(.mediaChanged)
        openTask?.cancel()
        releaseSecurityScope()
        generation &+= 1
        let currentGeneration = generation
        forgetSource()
        sourceOpens.replaced()

        if let title, !title.isEmpty {
            displayTitle = title
        } else {
            displayTitle = url.lastPathComponent
        }
        currentURL = url
        currentFileId = fileId
        listShow = nil
        usePictureKey(PictureRules.localKey(path: url.path))
        didDispatchOpen = false
        pendingSeekTargetMs = nil
        prepareLoadingState(title: displayTitle)
        self.paused = paused

        // Acquire access before any file read and pair every successful start
        // with exactly one stop when switching or closing.
        activeScopedURL = url
        if url.startAccessingSecurityScopedResource() {
            activeScopeStarted = true
            securityScopeStarts += 1
        } else {
            activeScopeStarted = false
        }

        openTask = Task { [weak self] in
            guard let self else { return }
            do {
                #if DEBUG
                try await Self.holdOpenForTesting()
                #endif
                try await self.waitForCloudDownload(url: url, generation: currentGeneration)
                guard self.generation == currentGeneration, !Task.isCancelled else { return }
                self.isDownloading = false
                let size = try await self.runOnFileQueue {
                    try Self.validateLocalFile(url: url)
                }
                guard self.generation == currentGeneration else { return }
                if fileId == nil, let size { self.positionKey = FilePositionRules.key(path: url.path, size: size) }
                self.dispatchOpen(url: url, generation: currentGeneration, startAtMs: startAtMs, paused: paused)
            } catch is CancellationError {
                guard self.generation == currentGeneration else { return }
                self.isDownloading = false
                self.releaseSecurityScope()
                self.status = .idle
                self.currentURL = nil
            } catch {
                guard self.generation == currentGeneration else { return }
                self.isDownloading = false
                self.status = .error
                self.errorInfo = Self.presentation(for: error)
                self.openGate.reset()
                self.releaseSecurityScope()
            }
        }
    }

    #if DEBUG
    /// `-veloxSlowOpen <seconds>`: a UI test makes a local file load slowly.
    private static func holdOpenForTesting() async throws {
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: "-veloxSlowOpen"), arguments.indices.contains(index + 1),
              let seconds = Double(arguments[index + 1])
        else { return }
        try await Task.sleep(for: .seconds(seconds))
    }
    #endif

    public func open(path: String, title: String? = nil, startAtMs: UInt64? = nil, paused: Bool = false) {
        open(url: URL(fileURLWithPath: path), title: title, startAtMs: startAtMs, paused: paused)
    }

    // MARK: - Sources and the library

    /// Plays a target with the list around it. Connecting can take long;
    /// `close` and every later open make this one have no effect.
    public func open(_ request: PlayRequest, paused: Bool = false) {
        leaveFilePosition()
        systemEvent(.mediaChanged)
        openTask?.cancel()
        openTask = nil
        releaseSecurityScope()
        generation &+= 1
        currentURL = nil
        currentFileId = nil
        displayTitle = request.title
        didDispatchOpen = false
        pendingSeekTargetMs = nil
        prepareLoadingState(title: request.title)
        self.paused = paused
        sourceFailure = nil
        openRequest = request
        listShow = request.showTitle
        usePictureKey(request.pictureKey)
        needsRefreshAfterClose = true
        isConnecting = true
        let ticket = sourceOpens.begin()
        // What was playing stops now, so that its list cannot go on meanwhile.
        ensureEngine().stop()
        dispatchSourceOpen(request, ticket: ticket, paused: paused)
    }

    private func dispatchSourceOpen(_ request: PlayRequest, ticket: Int, paused: Bool) {
        ensureEngine().setPrefersMetal(prefersMetal)
        ensureEngine().setTrackLanguages(trackLanguages)
        ensureEngine().openTarget(
            request, paused: paused, picture: FfiPictureSettings(picture), sound: FfiSoundSettings(sound),
            style: FfiSubtitleStyle(subtitleStyle), subtitles: subtitlePlacement
        ) { [weak self] result in
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    self?.finishSourceOpen(result, request: request, ticket: ticket, paused: paused)
                }
            }
        }
    }

    private func finishSourceOpen(
        _ result: Result<UInt64, FfiSourceError>, request: PlayRequest, ticket: Int, paused: Bool
    ) {
        let outcome: SourceOpenTracker.Outcome
        switch result {
        case .success: outcome = .opened
        case .failure(.Cancelled): outcome = .cancelled
        case .failure: outcome = .failed
        }
        switch sourceOpens.finished(ticket, outcome) {
        case .adopt:
            isConnecting = false
            didDispatchOpen = true
            if case .success(let openId) = result, let held = openGate.opened(openId) {
                apply(held)
            }
        case .report:
            dropScrub()
            isConnecting = false
            openGate.reset()
            status = .error
            if let missing = PlaybackLibrary.shared.failure {
                failOpen(missing.localizedDescription)
            } else if case .failure(let error) = result {
                sourceFailure = error
            }
        case .reopen:
            dispatchSourceOpen(request, ticket: ticket, paused: paused)
        case .stop:
            engine?.stop()
        case .ignore:
            break
        }
    }

    private func forgetSource() {
        openRequest = nil
        sourceFailure = nil
        isConnecting = false
        forgetQueue()
    }

    /// Playback moved to another item of the list: nothing about the one before
    /// stays on screen.
    func itemChanged() {
        systemEvent(.mediaChanged)
        pendingSeekTargetMs = nil
        position.reset()
        preview.follow(nil)
        seekLanding = nil
        chapters = []
        currentChapter = nil
        errorInfo = nil
    }

    func sleepRemaining(_ milliseconds: UInt64?) {
        queue?.sleepRemainingMs = milliseconds
    }

    private func prepareLoadingState(title: String?) {
        status = .loading
        connection = .ok
        self.title = title
        durationMs = nil
        paused = false
        seeking = false
        seekable = false
        tracks = []
        activeAudioTrackId = nil
        activeSubtitleTrackId = nil
        chapters = []
        currentChapter = nil
        clearDetails()
        errorInfo = nil
        openGate.reset()
        forgetQueue()
        isDownloading = false
        audioDelayMs = 0
        subtitleDelayMs = 0
        hwdecActive = nil
        gpuContext = nil
        position.reset()
        preview.follow(nil)
        seekLanding = nil
    }

    private func dispatchOpen(url: URL, generation: Int, startAtMs: UInt64?, paused: Bool) {
        didDispatchOpen = true
        let engine = ensureEngine()
        engine.setPrefersMetal(prefersMetal)
        engine.setTrackLanguages(trackLanguages)
        let startAt: FfiStartAt
        if let startAtMs {
            startAt = .position(positionMs: startAtMs)
        } else if currentFileId != nil {
            startAt = .resume
        } else if let kept = positionKey.flatMap({ positionStore.position(for: $0) }) {
            startAt = .position(positionMs: kept)
        } else {
            startAt = .beginning
        }
        engine.open(
            path: url.path, title: displayTitle, startAt: startAt, paused: paused, fileId: currentFileId,
            picture: FfiPictureSettings(picture), sound: FfiSoundSettings(sound),
            style: FfiSubtitleStyle(subtitleStyle), subtitles: subtitlePlacement
        ) { [weak self] openId, error in
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated {
                    guard let self, self.generation == generation else { return }
                    if let error {
                        self.failDispatchedOpen(error)
                    } else if let openId, let held = self.openGate.opened(openId) {
                        self.apply(held)
                    }
                }
            }
        }
    }

    /// The session holds nothing to reload after a rejected open or reload, so
    /// the next retry opens the file again.
    private func failDispatchedOpen(_ message: String) {
        didDispatchOpen = false
        failOpen(message)
    }

    /// Stops playback and releases the current file/security scope. The single
    /// mpv session and metal layer stay alive for the next open.
    /// `completion` runs once playback has stopped and progress is saved.
    public func close(then completion: (@MainActor () -> Void)? = nil) {
        leaveFilePosition()
        systemEvent(.mediaChanged)
        sourceOpens.close()
        forgetSource()
        needsRefreshAfterClose = false
        openTask?.cancel()
        openTask = nil
        generation &+= 1
        releaseSecurityScope()
        isDownloading = false
        currentURL = nil
        displayTitle = nil
        didDispatchOpen = false
        pendingSeekTargetMs = nil
        position.reset()
        preview.follow(nil)
        seekLanding = nil
        status = .idle
        connection = .ok
        title = nil
        durationMs = nil
        paused = false
        seeking = false
        seekable = false
        tracks = []
        activeAudioTrackId = nil
        activeSubtitleTrackId = nil
        chapters = []
        currentChapter = nil
        clearDetails()
        errorInfo = nil
        openGate.reset()
        guard let engine else {
            completion?()
            return
        }
        guard let completion else { return engine.stop() }
        engine.stop {
            DispatchQueue.main.async {
                MainActor.assumeIsolated { completion() }
            }
        }
    }

    public func cancelDownload() {
        leaveFilePosition()
        openTask?.cancel()
        openTask = nil
        generation &+= 1
        isDownloading = false
        releaseSecurityScope()
        currentURL = nil
        position.reset()
        preview.follow(nil)
        seekLanding = nil
        status = .idle
        openGate.reset()
        errorInfo = nil
    }

    /// Tears down the entire session on the engine's queue. `completion` runs as
    /// soon as that is done, on whichever thread did it: a caller that is
    /// quitting cannot count on the main queue still being served.
    public func shutdown(completion: (@Sendable () -> Void)? = nil) {
        sourceOpens.close()
        forgetSource()
        leaveFilePosition()
        openTask?.cancel()
        openTask = nil
        generation &+= 1
        isDownloading = false
        dropScrub()
        releaseSecurityScope()
        let engine = self.engine
        self.engine = nil
        if let engine {
            engine.shutdown { [weak self] in
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated { self?.isShutDown = true }
                }
                completion?()
            }
        } else {
            isShutDown = true
            completion?()
        }
    }

    private func ensureEngine() -> PlayerEngine {
        if let engine { return engine }
        let cacheDirectory = Self.cacheDirectory()
        let created = PlayerEngine(
            layerPointer: layerHost.layerPointer,
            cacheDirectory: cacheDirectory,
            library: library,
            previewListener: previewListener(),
            previewPolicy: startingPreviewPolicy(),
            onState: { [weak self] snapshot in
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated {
                        self?.apply(snapshot)
                    }
                }
            },
            onPosition: { [weak self] positionMs, bufferedMs, openId in
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated {
                        guard let self, self.hasMedia,
                              self.openGate.openId == openId else { return }
                        self.debugCallbackCount += 1
                        self.position.positionMs = positionMs
                        self.position.bufferedMs = bufferedMs
                        self.saveFilePositionIfDue()
                    }
                }
            }
        )
        engine = created
        return created
    }

    /// Where the session keeps its files, the seek bar pictures among them.
    public static func cacheDirectory() -> String {
        let base = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory())
        let dir = base.appendingPathComponent("VeloxPlayer", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.path
    }

    // MARK: - iCloud and file validation

    private func waitForCloudDownload(url: URL, generation: Int) async throws {
        let needsDownload = try await runOnFileQueue {
            try Self.cloudNeedsDownload(url)
        }
        guard needsDownload else { return }
        isDownloading = true
        try await runOnFileQueue {
            try FileManager.default.startDownloadingUbiquitousItem(at: url)
        }
        while true {
            try Task.checkCancellation()
            guard self.generation == generation else { throw CancellationError() }
            let ready = try await runOnFileQueue {
                try Self.cloudDownloadFinished(url)
            }
            if ready { return }
            try await Task.sleep(for: .milliseconds(250))
        }
    }

    private func runOnFileQueue<T: Sendable>(_ body: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            filePrepareQueue.async {
                do {
                    continuation.resume(returning: try body())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    private nonisolated static func cloudNeedsDownload(_ url: URL) throws -> Bool {
        let values = try url.resourceValues(forKeys: [
            .isUbiquitousItemKey,
            .ubiquitousItemDownloadingStatusKey,
        ])
        guard values.isUbiquitousItem == true else { return false }
        return values.ubiquitousItemDownloadingStatus != .current
    }

    private nonisolated static func cloudDownloadFinished(_ url: URL) throws -> Bool {
        let values = try url.resourceValues(forKeys: [
            .isUbiquitousItemKey,
            .ubiquitousItemDownloadingStatusKey,
        ])
        guard values.isUbiquitousItem == true else { return true }
        return values.ubiquitousItemDownloadingStatus == .current
            || values.ubiquitousItemDownloadingStatus == .downloaded
    }

    /// The size of the file, read while there is access to it; nil when it
    /// cannot be read, which does not stop the file from playing.
    private nonisolated static func validateLocalFile(url: URL) throws -> UInt64? {
        let fileManager = FileManager.default
        var isDirectory: ObjCBool = false
        guard fileManager.fileExists(atPath: url.path, isDirectory: &isDirectory), !isDirectory.boolValue else {
            throw OpenFailure.notFound
        }
        guard fileManager.isReadableFile(atPath: url.path) else {
            throw OpenFailure.permissionDenied
        }
        return FilePositionRules.size(of: url)
    }

    // MARK: - The position of a file opened on its own

    /// Keeps where the open file is. Not while it opens or reloads, when the
    /// position may still be zero, nor while the seek bar is dragged.
    private func saveFilePosition() {
        guard let positionKey, positionHeard, !position.isScrubbing, status != .loading, status != .idle
        else { return }
        positionSavedAt = ProcessInfo.processInfo.systemUptime
        positionStore.record(
            positionMs: position.positionMs, durationMs: durationMs, ended: status == .ended,
            for: positionKey)
    }

    private func saveFilePositionIfDue() {
        guard status == .playing,
              ProcessInfo.processInfo.systemUptime - positionSavedAt >= FilePositionRules.saveSeconds
        else { return }
        saveFilePosition()
    }

    /// Called before another file, or none, takes this one's place.
    private func leaveFilePosition() {
        saveFilePosition()
        positionKey = nil
        positionHeard = false
    }

    private func followFilePosition(wasPaused: Bool, was: PlayerPlaybackStatus) {
        guard positionKey != nil else { return }
        if !positionHeard {
            guard status == .playing || status == .paused else { return }
            positionHeard = true
            positionSavedAt = ProcessInfo.processInfo.systemUptime
        } else if paused && !wasPaused || status != was && (status == .ended || status == .error) {
            saveFilePosition()
        } else {
            saveFilePositionIfDue()
        }
    }

    private enum OpenFailure: LocalizedError {
        case notFound
        case permissionDenied

        var errorDescription: String? {
            switch self {
            case .notFound: "File not found."
            case .permissionDenied: "Permission denied."
            }
        }
    }

    private func failOpen(_ message: String) {
        dropScrub()
        status = .error
        openGate.reset()
        errorInfo = PlayerErrorClassifier.presentation(kind: nil, code: 0, message: message)
    }

    private func releaseSecurityScope() {
        if activeScopeStarted, let url = activeScopedURL {
            url.stopAccessingSecurityScopedResource()
            securityScopeStops += 1
        }
        activeScopeStarted = false
        activeScopedURL = nil
    }

    // MARK: - State from session

    func apply(_ snapshot: PlayerSnapshot) {
        guard hasMedia, let snapshot = openGate.admit(snapshot) else { return }
        debugCallbackCount += 1
        layerHost.recorder?.follow(self, snapshot)
        let closing = followQueue(snapshot)
        if let target = pendingSeekTargetMs,
           !snapshot.seeking,
           abs(Int64(snapshot.positionMs) - Int64(target)) <= 200 {
            pendingSeekTargetMs = nil
            debugSeekCompletions += 1
        }
        let (wasPaused, was) = (paused, status)
        status = snapshot.status
        connection = snapshot.connection
        // Not at the end of the film: a drag to the far right gets there and
        // may come back.
        if status == .error || status == .idle { dropScrub() }
        if durationMs != snapshot.durationMs {
            position.scrub.durationChanged(snapshot.durationMs)
        }
        if openRequest != nil {
            nameCurrentItem()
        } else if let snapshotTitle = snapshot.title, !snapshotTitle.isEmpty {
            title = snapshotTitle
        } else if title == nil {
            title = displayTitle
        }
        durationMs = snapshot.durationMs
        paused = snapshot.paused
        seeking = snapshot.seeking
        playsOverNetwork = snapshot.overNetwork
        followPreview(openId: snapshot.openId)
        seekable = snapshot.seekable
        speed = snapshot.speed
        volume = snapshot.volume
        isMuted = snapshot.isMuted
        audioDelayMs = snapshot.audioDelayMs
        subtitleDelayMs = snapshot.subtitleDelayMs
        hwdecActive = snapshot.hwdecActive
        gpuContext = snapshot.gpuContext
        tracks = snapshot.tracks
        activeAudioTrackId = snapshot.activeAudioTrackId
        activeSubtitleTrackId = snapshot.activeSubtitleTrackId
        chapters = snapshot.chapters
        currentChapter = snapshot.currentChapter
        applyDetails(snapshot)
        if let message = snapshot.errorMessage, snapshot.status == .error {
            // With the source gone the player only says that loading failed,
            // which says nothing about why.
            let sourceGone = openRequest != nil && connection != .ok
            errorInfo = PlayerErrorClassifier.presentation(
                kind: sourceGone ? nil : snapshot.errorKind,
                code: sourceGone ? 0 : snapshot.errorCode,
                message: sourceGone ? "stream lost" : message
            )
        } else if snapshot.status != .error {
            errorInfo = nil
        }
        if var landing = seekLanding {
            let over = status == .ended || status == .error || status == .idle
            seekLanding = landing.landed(seeking: snapshot.seeking, positionMs: snapshot.positionMs, over: over)
                ? nil : landing
        }
        position.positionMs = snapshot.positionMs
        position.bufferedMs = snapshot.bufferedMs
        followFilePosition(wasPaused: wasPaused, was: was)
        holdIfStoppedBySystem()
        // Last: closing takes all of the above away again.
        if closing { onCloseRequested?() }
    }

    /// Nothing moves until more of the file arrives.
    public var isWaitingForData: Bool {
        status == .loading || status == .buffering || (seeking && status != .error)
    }

    private var hasMedia: Bool { currentURL != nil || openRequest != nil }

    // MARK: - Playback controls

    public func play() {
        if status == .error { retry(); return }
        systemEvent(.userPlay)
    }

    public func pause() {
        systemEvent(.userPause)
    }

    public func togglePlayPause() {
        if status == .ended {
            play()
        } else if status == .error {
            retry()
        } else if paused {
            play()
        } else {
            pause()
        }
    }

    public func seek(to milliseconds: UInt64) {
        let duration = durationMs ?? UInt64.max
        let target = min(milliseconds, duration)
        position.positionMs = target
        pendingSeekTargetMs = target
        engine?.seekExact(to: target)
    }

    /// A drag moved to `fraction` of the film. Only what the bar shows changes:
    /// playback goes on until the finger is lifted.
    public func scrubMoved(to fraction: Double) {
        guard hasMedia, status != .error else { return }
        _ = position.scrub.move(to: fraction, durationMs: durationMs)
    }

    /// The finger was lifted: one frame-exact seek, to the frame of the small
    /// picture `pictureMs` when that is close enough, else to where it was.
    /// True when playback starts at the picture.
    @discardableResult
    public func scrubEnded(
        at fraction: Double, pictureMs: UInt64? = nil, originMs: UInt64 = 0, msPerPoint: Double = 0
    ) -> Bool {
        guard let target = position.scrub.end(at: fraction, durationMs: durationMs) else { return false }
        let path = sourceFile?.path ?? currentURL?.path ?? ""
        let release = ScrubRelease.decide(
            fingerMs: target, pictureMs: ScrubRelease.seeksToTheFrame(path: path) ? pictureMs : nil,
            originMs: originMs, durationMs: durationMs ?? 0, msPerPoint: msPerPoint)
        finishScrub(seek: release.seekMs, shown: release.shownMs)
        return release.onPicture
    }

    /// The drag leads nowhere: it was let go where it began, or the system took
    /// it away. Also safe to call when there is none.
    public func scrubCancelled() {
        _ = position.scrub.cancel()
    }

    private func finishScrub(seek target: UInt64, shown: UInt64) {
        debugScrubSeeks += 1
        position.positionMs = shown
        pendingSeekTargetMs = target
        seekLanding = SeekLanding(targetMs: target)
        engine?.seekExact(to: target)
    }

    private func dropScrub() {
        position.scrub.drop()
    }

    public func skip(by milliseconds: Int64) {
        let current = Int64(position.positionMs)
        let target = current.addingReportingOverflow(milliseconds).partialValue
        let clamped = Self.clampSkipTarget(target: target, durationMs: durationMs)
        position.positionMs = clamped
        seekLanding = nil
        engine?.seekRelative(deltaMs: Int64(clamped) - current, mode: .exact)
    }

    static func clampSkipTarget(target: Int64, durationMs: UInt64?) -> UInt64 {
        let lowerBound = max(0, target)
        if let durationMs {
            let upper = Int64(clamping: durationMs)
            return UInt64(min(lowerBound, upper))
        }
        return UInt64(lowerBound)
    }

    public func setSpeed(_ speed: Double) {
        engine?.setSpeed(speed)
    }

    public func setVolume(_ volume: Double) {
        engine?.setVolume(volume)
    }

    public func setMuted(_ muted: Bool) {
        engine?.setMuted(muted)
    }

    public func selectAudioTrack(_ trackId: Int64) {
        engine?.selectAudioTrack(trackId)
    }

    public func selectSubtitleTrack(_ trackId: Int64?) {
        engine?.selectSubtitleTrack(trackId)
    }

    public func setSubtitleDelay(_ milliseconds: Int64) {
        engine?.setSubtitleDelay(milliseconds)
    }

    public func setAudioDelay(_ milliseconds: Int64) {
        engine?.setAudioDelay(milliseconds)
    }

    public func seekToChapter(_ index: UInt32) {
        seekLanding = nil
        engine?.seekToChapter(index)
    }

    public func retry() {
        // The session reloads only after a failure or at the end; anywhere else
        // it does nothing, and the page must not switch to loading.
        guard status == .error || status == .ended else { return }
        // A list that never opened is asked for again. One that did keeps its
        // order, settings and place, so the session reloads it.
        if let request = openRequest, !didDispatchOpen {
            open(request)
            return
        }
        errorInfo = nil
        openError = nil
        if didDispatchOpen, let engine {
            status = .loading
            let generation = self.generation
            engine.retry { [weak self] error in
                DispatchQueue.main.async { [weak self] in
                    MainActor.assumeIsolated {
                        guard let self, let error, self.generation == generation else { return }
                        self.failDispatchedOpen(error)
                    }
                }
            }
        } else if let url = currentURL {
            let title = displayTitle
            // A file without an id goes on where it failed.
            let last = currentFileId == nil && positionHeard ? position.positionMs : nil
            open(url: url, title: title, startAtMs: last, fileId: currentFileId)
        }
    }

    // MARK: - The picture, the second subtitle and added subtitle files

    /// What the picture panel shows, which is what the player has been sent.
    public internal(set) var picture = PictureChoice()
    @ObservationIgnored public var pictureStore = PictureStore() {
        didSet { picture = pictureStore.choice(for: pictureKey) }
    }
    /// What the sound and subtitle panels show. Every film shares both.
    public internal(set) var sound = SoundStore().choice
    public internal(set) var subtitleStyle = SubtitleStore().choice
    @ObservationIgnored public var soundStore = SoundStore() {
        didSet { sound = soundStore.choice }
    }
    @ObservationIgnored public var subtitleStore = SubtitleStore() {
        didSet { subtitleStyle = subtitleStore.choice }
    }
    @ObservationIgnored var soundGate = SendGate()
    /// What the shape of the item playing is remembered under.
    @ObservationIgnored var pictureKey: String?
    /// The show of a list of episodes, for items not read yet.
    @ObservationIgnored var listShow: String?
    /// Where the player was last asked to put text subtitles.
    @ObservationIgnored var subtitlePlacement = FfiSubtitlePlacement(
        belowPicture: false, scalePercent: 100, pictureOnTop: false, minLift: 0)

    public private(set) var video = PlayerVideoInfo()
    public private(set) var bars = PlayerBars.unknown
    public private(set) var secondarySubtitleTrackId: Int64?
    /// The points of the A-B loop, as the player reports them.
    public private(set) var loopStartMs: UInt64?
    public private(set) var loopEndMs: UInt64?
    @ObservationIgnored var framePacer = FramePacer()
    /// Files picked outside the sandbox, readable until the film is closed.
    @ObservationIgnored private var fileScopes: [URL] = []
    /// Grows with each film let go, so a late answer about a file is dropped.
    @ObservationIgnored private var detailsGeneration = 0

    private func applyDetails(_ snapshot: PlayerSnapshot) {
        if video != snapshot.video { video = snapshot.video }
        if bars != snapshot.bars { bars = snapshot.bars }
        secondarySubtitleTrackId = snapshot.secondarySubtitleTrackId
        if loopStartMs != snapshot.loopStartMs { loopStartMs = snapshot.loopStartMs }
        if loopEndMs != snapshot.loopEndMs { loopEndMs = snapshot.loopEndMs }
    }

    private func clearDetails() {
        video = PlayerVideoInfo()
        bars = .unknown
        detailsGeneration += 1
        secondarySubtitleTrackId = nil
        loopStartMs = nil
        loopEndMs = nil
        for url in fileScopes { url.stopAccessingSecurityScopedResource() }
        fileScopes = []
    }

    public func selectSecondarySubtitle(_ trackId: Int64?) {
        engine?.selectSecondarySubtitle(trackId)
    }

    /// Adds a subtitle file to what is playing and shows it. `completion` says
    /// whether the player took it.
    public func addSubtitleFile(_ url: URL, completion: @escaping @MainActor (Bool) -> Void) {
        guard let engine, hasMedia else { return completion(false) }
        if url.startAccessingSecurityScopedResource() { fileScopes.append(url) }
        engine.addSubtitleFile(path: url.path) { added in
            DispatchQueue.main.async {
                MainActor.assumeIsolated { completion(added) }
            }
        }
    }

    /// Adds an audio file to what is playing and switches to it. `completion`
    /// hears why not, or nil; nothing once the film has been let go.
    public func addAudioFile(_ url: URL, completion: @escaping @MainActor (AudioFileProblem?) -> Void) {
        guard let engine, hasMedia else { return completion(.cannotOpen) }
        if url.startAccessingSecurityScopedResource() { fileScopes.append(url) }
        let generation = detailsGeneration
        engine.addAudioFile(url: url) { problem in
            DispatchQueue.main.async {
                MainActor.assumeIsolated { [weak self] in
                    guard self?.detailsGeneration == generation else { return }
                    completion(problem)
                }
            }
        }
    }

    // MARK: - Debug/test support (never compiled into Release)

    #if DEBUG
    /// True once the current file has been handed to the session.
    public var debugOpenDispatched: Bool { didDispatchOpen }

    func debugProperty(_ name: String) async -> String? {
        guard let engine else { return nil }
        return await withCheckedContinuation { continuation in
            engine.debugProperty(name) { value in
                continuation.resume(returning: value)
            }
        }
    }

    func debugScreenshotRaw() async -> (MpvSwiftBridge.RawScreenshot?, String?) {
        guard let engine else { return (nil, "no engine") }
        return await withCheckedContinuation { continuation in
            engine.debugScreenshotRaw { shot, error in
                continuation.resume(returning: (shot, error))
            }
        }
    }

    func debugSeekFast(to milliseconds: UInt64) {
        position.positionMs = milliseconds
        pendingSeekTargetMs = milliseconds
        engine?.seek(to: milliseconds, mode: .fast)
    }

    func debugCloseAndWait() async -> Double {
        let start = Date().timeIntervalSinceReferenceDate
        close()
        guard let engine else { return Date().timeIntervalSinceReferenceDate - start }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            engine.stop {
                continuation.resume()
            }
        }
        return Date().timeIntervalSinceReferenceDate - start
    }

    func debugResizeLayer(width: Int, height: Int, scale: Double) {
        layerHost.update(
            bounds: CGRect(x: 0, y: 0, width: width, height: height),
            scale: CGFloat(scale)
        )
    }
    #endif

    private static func presentation(for error: Error) -> PlayerErrorPresentation {
        let detail: String
        if let localized = error as? LocalizedError, let description = localized.errorDescription {
            detail = description
        } else {
            detail = String(describing: error)
        }
        let category: PlayerErrorCategory
        switch error as? OpenFailure {
        case .notFound: category = .fileNotFound
        case .permissionDenied: category = .permissionDenied
        case nil:
            category = PlayerErrorClassifier.category(kind: nil, code: 0, message: detail)
        }
        return PlayerErrorPresentation(category: category, detail: detail)
    }
}
