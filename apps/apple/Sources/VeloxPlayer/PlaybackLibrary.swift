import Foundation

/// Loads the playback library when it is first needed. The app does not link it,
/// so that starting the app does not wait for it. The core looks its functions
/// up in the running process (`RTLD_DEFAULT`), so it has to be loaded before a
/// player session is made. Loading takes a while; not for the main thread.
public nonisolated final class PlaybackLibrary: @unchecked Sendable {
    public static let shared = PlaybackLibrary(
        path: (Bundle.main.privateFrameworksURL ?? Bundle.main.bundleURL)
            .appending(path: "Libmpv.framework/Libmpv").path)

    public struct Failure: LocalizedError, Equatable {
        /// What the system said.
        public let reason: String
        public var errorDescription: String? { "The playback library could not be loaded: \(reason)" }
    }

    private let path: String
    private let lock = NSLock()
    private var result: Result<Void, Failure>?

    init(path: String) {
        self.path = path
    }

    /// Loads once; later and simultaneous calls get the same answer.
    /// `RTLD_LAZY`: the macOS library calls `cfstr_from_cstr` and
    /// `cfstr_get_cstr`, which nothing provides, so binding everything at once
    /// (`RTLD_NOW`) fails. Our settings never reach them. Verbose mpv logging,
    /// or choosing or listing the Mac's audio output devices, would crash.
    public func load() throws {
        try lock.withLock {
            if let result { return result }
            let loaded: Result<Void, Failure> = dlopen(path, RTLD_LAZY | RTLD_GLOBAL) != nil
                ? .success(())
                : .failure(Failure(reason: dlerror().map { String(cString: $0) } ?? path))
            result = loaded
            return loaded
        }.get()
    }

    /// Why loading failed, if it did. Waits for a load that is under way.
    public var failure: Failure? {
        lock.withLock {
            if case .failure(let failure) = result { return failure }
            return nil
        }
    }

    /// Loads in the background, so that the first play does not wait.
    public func preload() {
        DispatchQueue.global(qos: .utility).async { try? self.load() }
    }
}
