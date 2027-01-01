import Foundation

/// Minimal FIFO background queue backed by one named thread.
///
/// The playback engine uses this for blocking mpv/session calls so the main
/// thread never waits on mpv and the app owns a fixed, named thread instead of
/// relying on an unbounded shared libdispatch worker pool.
final class SerialWorkQueue: @unchecked Sendable {
    private let condition = NSCondition()
    private var jobs: [@Sendable () -> Void] = []
    private var stopping = false
    private var thread: Thread?

    init(label: String) {
        let worker = Thread { [weak self] in
            self?.run()
        }
        worker.name = label
        worker.qualityOfService = .userInitiated
        self.thread = worker
        worker.start()
    }

    func async(_ job: @escaping @Sendable () -> Void) {
        condition.lock()
        if stopping {
            condition.unlock()
            return
        }
        jobs.append(job)
        condition.signal()
        condition.unlock()
    }

    func stop() {
        condition.lock()
        stopping = true
        condition.broadcast()
        condition.unlock()
    }

    private func run() {
        while true {
            condition.lock()
            while jobs.isEmpty && !stopping {
                condition.wait()
            }
            if jobs.isEmpty && stopping {
                condition.unlock()
                return
            }
            let job = jobs.removeFirst()
            condition.unlock()
            job()
        }
    }
}
