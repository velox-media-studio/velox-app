import AVFoundation

/// Why an audio file was not taken.
public enum AudioFileProblem: Sendable, Equatable {
    case noSound, cannotOpen

    /// The player says the same for a file without sound and a broken one. A
    /// file the system reads and finds no sound in is the first; all else is
    /// said not to open.
    static func ofRefused(_ url: URL) async -> AudioFileProblem {
        guard let tracks = try? await AVURLAsset(url: url).load(.tracks), !tracks.isEmpty,
              !tracks.contains(where: { $0.mediaType == .audio })
        else { return .cannotOpen }
        return .noSound
    }
}
