import Foundation
import Observation

@MainActor
@Observable
final class LoadableModel<Value: Equatable & Sendable> {
    enum State {
        case idle
        case loading
        case loaded(Value)
        case failed
        /// What the page is about is no longer in the library.
        case removed
    }

    private(set) var state: State = .idle
    private let loader: @Sendable () async throws -> Value
    private var task: Task<Void, Never>?
    /// Goes up with every change made here; a read begun before is dropped.
    @ObservationIgnored private var changes = 0
    @ObservationIgnored private var writing = 0
    /// Of two reads that overlap, only the later one counts.
    @ObservationIgnored private var reads = 0

    init(loader: @escaping @Sendable () async throws -> Value) {
        self.loader = loader
    }

    func loadIfNeeded() async {
        switch state {
        case .loaded, .removed:
            return
        case .loading:
            await task?.value
        case .idle, .failed:
            await startLoad()
        }
    }

    func retry() async {
        await startLoad()
    }

    func setLoaded(_ value: Value) {
        state = .loaded(value)
    }

    /// Reads again behind the page. Nothing changes on screen unless what was
    /// read differs, and a read that fails leaves the page as it is.
    func reload() async {
        if case .loading = state { await task?.value }
        switch state {
        case .idle, .loading, .failed: return
        case .loaded, .removed: break
        }
        // The write under way reads again when it is done.
        guard writing == 0 else { return }
        reads += 1
        let asked = (changes, reads)
        do {
            let value = try await loader()
            guard asked == (changes, reads) else { return }
            if case .loaded(let current) = state, current == value { return }
            state = .loaded(value)
        } catch LibraryError.notFound {
            guard asked == (changes, reads) else { return }
            state = .removed
        } catch {}
    }

    /// Shows `optimistic` at once, then what `operation` answers. On a failure
    /// the page goes back to what it showed.
    func write(_ optimistic: Value, _ operation: () async throws -> Value) async throws {
        guard case .loaded(let old) = state else { return }
        changes += 1
        let mine = changes
        writing += 1
        state = .loaded(optimistic)
        do {
            let value = try await operation()
            writing -= 1
            // A newer change has its own answer on the way.
            if mine == changes {
                changes += 1
                state = .loaded(value)
            }
        } catch {
            writing -= 1
            if mine == changes {
                changes += 1
                state = .loaded(old)
            }
            await reload()
            throw error
        }
        await reload()
    }

    /// Reads again whenever the library changes, at most once per `interval`,
    /// until the task is cancelled. Also reads once at the start, for what
    /// changed while nobody was listening.
    func follow(_ updates: AsyncStream<LibraryUpdate>, interval: Duration = .seconds(1)) async {
        let (signal, poke) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
        poke.yield()
        let listening = Task {
            for await update in updates {
                // Scan progress alone changes no title.
                if case .scan = update { continue }
                poke.yield()
            }
        }
        defer { listening.cancel() }
        for await _ in signal {
            await reload()
            do { try await Task.sleep(for: interval) } catch { return }
        }
    }

    private func startLoad() async {
        // A page disappearing should only stop waiting, not cancel the shared load.
        if let task, case .loading = state {
            await task.value
            return
        }
        state = .loading
        let loader = self.loader
        let newTask = Task { @MainActor [weak self] in
            do {
                let value = try await loader()
                guard let self else { return }
                self.state = .loaded(value)
            } catch LibraryError.notFound {
                guard let self else { return }
                self.state = .removed
            } catch {
                guard let self else { return }
                self.state = .failed
            }
        }
        task = newTask
        await newTask.value
    }
}

extension LoadableModel where Value == [LibraryItem] {
    convenience init(client: any LibraryClient) {
        self.init { try await client.fetchLibrary() }
    }
}

extension LoadableModel where Value == MovieDetail {
    convenience init(client: any LibraryClient, movieId: UInt64) {
        self.init { try await client.fetchMovieDetail(id: movieId) }
    }
}

extension LoadableModel where Value == ShowDetail {
    convenience init(client: any LibraryClient, showId: UInt64) {
        self.init { try await client.fetchShowDetail(id: showId) }
    }
}

typealias LibraryModel = LoadableModel<[LibraryItem]>
typealias MovieDetailModel = LoadableModel<MovieDetail>
typealias ShowDetailModel = LoadableModel<ShowDetail>
