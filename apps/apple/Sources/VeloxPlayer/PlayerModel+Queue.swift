// The list being played: following it, naming the current item and changing it.
import Foundation
@preconcurrency import VeloxCoreBindings

/// What to play from a source or the library.
public struct PlayRequest: Sendable {
    public let core: FfiCore
    public let target: FfiPlayTarget
    public let startAt: SourcePlayStart
    /// Shown until the list has been read.
    public let title: String
    /// Where the file is expected to be, to name it if the list never opens.
    public let file: PlayingSourceFile?
    /// The show of an episode asked for, known before the list is read.
    public let showTitle: String?

    public init(
        core: FfiCore, target: FfiPlayTarget, startAt: SourcePlayStart = .resume, title: String,
        file: PlayingSourceFile? = nil, showTitle: String? = nil
    ) {
        self.core = core
        self.target = target
        self.startAt = startAt
        self.title = title
        self.file = file
        self.showTitle = showTitle
    }

    /// What the asked item's shape is remembered under; nil when only the
    /// list can tell.
    var pictureKey: String? {
        switch target {
        case .movie(let movieId, _): PictureRules.memoryKey(queueKey: "movie:\(movieId)", show: nil)
        case .episode: PictureRules.showKey(showTitle)
        case .file(let sourceId, let path, _):
            PictureRules.memoryKey(queueKey: "file:\(sourceId):\(path)", show: nil)
        }
    }
}

/// A file of a source. `path` is relative to the source.
public struct PlayingSourceFile: Sendable, Equatable {
    public let sourceId: UInt64
    public let path: String

    public init(sourceId: UInt64, path: String) {
        self.sourceId = sourceId
        self.path = path
    }
}

extension PlayerModel {
    /// The file of a source behind the current item; nil for a local file.
    public var sourceFile: PlayingSourceFile? {
        guard let openRequest else { return nil }
        if let sourceId = currentItem?.sourceId, let path = currentItem?.path {
            return PlayingSourceFile(sourceId: sourceId, path: path)
        }
        return openRequest.file
    }

    /// Whether what is on screen comes from this source. Until the list has been
    /// read only a file request says where it comes from, and anything else is
    /// taken to be from it.
    public func playsFrom(source sourceId: UInt64) -> Bool {
        guard let openRequest else { return false }
        var known = currentItem?.sourceId
        if known == nil, case .file(let asked, _, _) = openRequest.target { known = asked }
        return known == nil || known == sourceId
    }

    /// Stops and lets go of what plays from this source; returns once the player
    /// no longer reads from it.
    public func closeSourceFile(of sourceId: UInt64) async {
        guard playsFrom(source: sourceId) else { return }
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            close { continuation.resume() }
        }
    }

    // MARK: - Changing the list

    public func next() {
        engine?.perform { try? $0.next() }
    }

    public func previous() {
        engine?.perform { try? $0.previous() }
    }

    public func jump(to key: String) {
        engine?.perform { try? $0.jumpTo(key: key) }
    }

    /// `index` counts in the list after taking the item out. `done` hears
    /// whether the core took the move.
    public func moveQueueItem(_ key: String, to index: Int, done: (@MainActor @Sendable (Bool) -> Void)? = nil) {
        guard let engine else {
            done?(false)
            return
        }
        engine.perform { session in
            let moved = (try? session.moveQueueItem(key: key, index: UInt32(max(0, index)))) != nil
            DispatchQueue.main.async {
                MainActor.assumeIsolated { done?(moved) }
            }
        }
    }

    public func removeQueueItem(_ key: String) {
        engine?.perform { try? $0.removeQueueItem(key: key) }
    }

    public func setQueueMode(_ mode: FfiQueueMode) {
        engine?.perform { try? $0.setQueueMode(mode: mode) }
    }

    public func setAfterPlayback(_ after: FfiAfterPlayback) {
        engine?.perform { try? $0.setAfterPlayback(after: after) }
    }

    public func setSleepTimer(_ timer: FfiSleepTimer) {
        engine?.perform { try? $0.setSleepTimer(timer: timer) }
    }

    /// A countdown on screen calls this every second: time passing sends no state.
    public func refreshSleepRemaining() {
        engine?.perform { [weak self] session in
            let left = session.refreshSleepRemaining()
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.sleepRemaining(left) }
            }
        }
    }

    /// Reads the items again, for a list that is about to be shown.
    public func refreshQueue() {
        if let ticket = listing.read() { readQueue(ticket) }
    }

    // MARK: - Following the player

    /// Takes in what a state says about the list. True when the list has just
    /// asked for the player to be closed.
    func followQueue(_ snapshot: PlayerSnapshot) -> Bool {
        guard openRequest != nil else { return false }
        let before = queue
        if queue != snapshot.queue { queue = snapshot.queue }
        openError = snapshot.openError
        guard let queue = snapshot.queue else { return false }
        if let old = before?.currentKey, let new = queue.currentKey, old != new { itemChanged() }
        if let ticket = listing.state(
            openId: snapshot.openId, revision: queue.revision, currentKey: queue.currentKey) {
            if currentItem?.key != listing.current?.key { currentItem = listing.current }
            readQueue(ticket)
        }
        followPicture()
        return queue.closeRequested && before?.closeRequested != true
    }

    func forgetQueue() {
        listing.reset()
        queue = nil
        queueItems = []
        currentItem = nil
        openError = nil
    }

    /// The title of a list follows its current item.
    func nameCurrentItem() {
        guard let openRequest else { return }
        let name = currentItem.flatMap { item in nameItem.map { $0(item.kind) } } ?? openRequest.title
        if title != name { title = name }
    }

    private func readQueue(_ ticket: Int) {
        guard let openRequest, let engine else { return }
        engine.queueContents(core: openRequest.core) { [weak self] contents in
            DispatchQueue.main.async {
                MainActor.assumeIsolated { self?.takeQueue(contents, ticket: ticket) }
            }
        }
    }

    private func takeQueue(_ contents: FfiQueueContents?, ticket: Int) {
        guard let contents,
              listing.answer(contents.items, openId: contents.openId, ticket: ticket) else { return }
        queueItems = listing.items
        currentItem = listing.current
        nameCurrentItem()
        followPicture()
    }
}
