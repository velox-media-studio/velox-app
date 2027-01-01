import Foundation
@preconcurrency import VeloxCoreBindings

/// High-level playback status used by `PlayerModel` and the UI.
public enum PlayerPlaybackStatus: Sendable, Equatable {
    case idle
    case loading
    case buffering
    case playing
    case paused
    case ended
    case error
}

public enum PlayerTrackType: Sendable, Equatable {
    case video
    case audio
    case subtitle
}

public struct PlayerTrackInfo: Sendable, Equatable, Identifiable {
    public let id: Int64
    public let type: PlayerTrackType
    public let title: String?
    public let lang: String?
    public let codec: String?
    public let isDefault: Bool
    public let isSelected: Bool
    public let isExternal: Bool
    public let channels: UInt32?
    public var codecProfile: String? = nil
    public var isForced = false
    public var hearingImpaired = false
    public var externalFilename: String? = nil
    /// A cover picture, which is not a film to watch.
    public var isAlbumArt = false
    public var dolbyVisionProfile: UInt32? = nil
}

public enum PlayerHdr: Sendable, Equatable {
    case sdr, hdr10, hdr10Plus, hlg, dolbyVision
}

/// The picture of the current file; zeros until it is known.
public struct PlayerVideoInfo: Sendable, Equatable {
    public var width: UInt32 = 0
    public var height: UInt32 = 0
    /// The size shown, with the pixel shape and any cut, before rotation.
    public var displayWidth: UInt32 = 0
    public var displayHeight: UInt32 = 0
    public var rotation: Int32 = 0
    public var hdr = PlayerHdr.sdr

    public init() {}

    /// Width over height as shown, or nil before it is known.
    public var aspect: Double? {
        PictureSize.aspect(
            width: width, height: height, displayWidth: displayWidth, displayHeight: displayHeight,
            rotation: rotation)
    }

    /// The size that gives the picture its shape: shown, or coded until then.
    public var shape: (width: UInt32, height: UInt32) {
        displayWidth > 0 && displayHeight > 0 ? (displayWidth, displayHeight) : (width, height)
    }
}

public struct PlayerChapterInfo: Sendable, Equatable {
    public let title: String?
    public let startMs: UInt64
}

/// Whether the file of a source is being read.
public enum PlayerConnection: Sendable, Equatable {
    case ok
    case reconnecting
    /// Given up on, though what is buffered may still play.
    case lost
}

/// Immutable state snapshot delivered from the Rust event thread to the main
/// actor. Kept separate from the 250 ms position updates so SwiftUI only
/// invalidates the progress bar when the position changes.
struct PlayerSnapshot: Sendable, Equatable {
    var status: PlayerPlaybackStatus = .idle
    var connection: PlayerConnection = .ok
    var title: String?
    var durationMs: UInt64?
    var positionMs: UInt64 = 0
    var bufferedMs: UInt64?
    var paused = false
    var seeking = false
    var seekable = false
    /// The data comes over a network, not from a file on the device.
    var overNetwork = false
    var speed = 1.0
    var volume = 100.0
    var isMuted = false
    var audioDelayMs: Int64 = 0
    var subtitleDelayMs: Int64 = 0
    var hwdecActive: String?
    /// What the picture is drawn through: `metal` or `moltenvk`.
    var gpuContext: String?
    var tracks: [PlayerTrackInfo] = []
    var activeAudioTrackId: Int64?
    var activeSubtitleTrackId: Int64?
    var openId: UInt64 = 0
    var errorMessage: String?
    var errorKind: PlayerErrorSourceKind?
    var errorCode: Int64 = 0
    var chapters: [PlayerChapterInfo] = []
    var currentChapter: UInt32?
    var video = PlayerVideoInfo()
    var bars = PlayerBars.unknown
    var secondarySubtitleTrackId: Int64?
    var queue: FfiQueueState?
    var openError: FfiOpenError?
    var loopStartMs: UInt64?
    var loopEndMs: UInt64?

    init() {}

    init(_ state: FfiPlayerState) {
        switch state.connection {
        case .ok: connection = .ok
        case .reconnecting: connection = .reconnecting
        case .lost: connection = .lost
        }
        switch state.status {
        case .idle: status = .idle
        case .loading: status = .loading
        case .buffering: status = .buffering
        case .playing: status = .playing
        case .paused: status = .paused
        case .ended: status = .ended
        case .error: status = .error
        }
        title = state.title
        durationMs = state.durationMs
        positionMs = state.positionMs
        bufferedMs = state.bufferedMs
        paused = state.paused
        seeking = state.seeking
        // Local files are opened by path or descriptor.
        overNetwork = state.currentUrl?.hasPrefix("http") ?? false
        seekable = state.seekable
        speed = state.speed
        volume = state.volume
        isMuted = state.isMuted
        audioDelayMs = state.audioDelayMs
        subtitleDelayMs = state.subtitleDelayMs
        hwdecActive = state.hwdecActive
        gpuContext = state.gpuContext
        tracks = state.tracks.map { track in
            let type: PlayerTrackType
            switch track.trackType {
            case .video: type = .video
            case .audio: type = .audio
            case .subtitle: type = .subtitle
            }
            return PlayerTrackInfo(
                id: track.id,
                type: type,
                title: track.title,
                lang: track.lang,
                codec: track.codec,
                isDefault: track.isDefault,
                isSelected: track.isSelected,
                isExternal: track.isExternal,
                channels: track.channels,
                codecProfile: track.codecProfile,
                isForced: track.isForced,
                hearingImpaired: track.hearingImpaired,
                externalFilename: track.externalFilename,
                isAlbumArt: track.isAlbumArt,
                dolbyVisionProfile: track.dolbyVisionProfile
            )
        }
        activeAudioTrackId = state.activeAudioTrackId
        activeSubtitleTrackId = state.activeSubtitleTrackId
        openId = state.openId
        errorMessage = state.error?.message
        errorCode = state.error?.code ?? 0
        if let kind = state.error?.kind {
            switch kind {
            case .sourceUnavailable: errorKind = .sourceUnavailable
            case .unsupportedFormat: errorKind = .unsupportedFormat
            case .audioOutput: errorKind = .audioOutput
            case .videoOutput: errorKind = .videoOutput
            case .interrupted: errorKind = .interrupted
            case .other: errorKind = .other
            }
        } else {
            errorKind = nil
        }
        chapters = state.chapters.map { PlayerChapterInfo(title: $0.title, startMs: $0.startMs) }
        currentChapter = state.currentChapter
        video.width = state.video.width
        video.height = state.video.height
        video.rotation = state.video.rotation
        video.displayWidth = state.video.displayWidth
        video.displayHeight = state.video.displayHeight
        bars = switch state.bars {
        case .unknown: .unknown
        case .finding: .finding
        case .notFound: .notFound
        case .found(let top, let bottom, let left, let right):
            .found(PictureBars(top: top, bottom: bottom, left: left, right: right))
        }
        switch state.video.hdr {
        case .sdr: video.hdr = .sdr
        case .hdr10: video.hdr = .hdr10
        case .hdr10Plus: video.hdr = .hdr10Plus
        case .hlg: video.hdr = .hlg
        case .dolbyVision: video.hdr = .dolbyVision
        }
        secondarySubtitleTrackId = state.secondarySubtitleTrackId
        queue = state.queue
        openError = state.openError
        loopStartMs = state.loopStartMs
        loopEndMs = state.loopEndMs
    }
}
