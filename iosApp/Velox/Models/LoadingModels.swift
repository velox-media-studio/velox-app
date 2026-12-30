import Foundation
import Observation

@MainActor
@Observable
final class LoadableModel<Value> {
    enum State {
        case idle
        case loading
        case loaded(Value)
        case failed
    }

    private(set) var state: State = .idle
    private let loader: @Sendable () async throws -> Value
    private var task: Task<Void, Never>?

    init(loader: @escaping @Sendable () async throws -> Value) {
        self.loader = loader
    }

    func loadIfNeeded() async {
        switch state {
        case .loaded:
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
