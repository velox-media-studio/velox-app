// The core's library records as the types the library screens use.
import Foundation
@preconcurrency import VeloxCoreBindings

/// Runs a call into the core and turns what it throws into a `LibraryError`.
nonisolated func libraryCall<T>(_ work: () async throws -> T) async throws -> T {
    do {
        return try await work()
    } catch let error as CancellationError {
        throw error
    } catch FfiLibraryError.Superseded {
        throw CancellationError()
    } catch FfiLibraryError.NotFound {
        throw LibraryError.notFound
    } catch {
        throw LibraryError.unavailable
    }
}

/// Pictures are always asked for by number: the core finds or fetches the file.
nonisolated func picture(_ art: FfiArtRef?) -> ImageRef? {
    art.map { .core($0.imageId) }
}

nonisolated extension MediaType {
    init(_ value: FfiMediaType) {
        switch value {
        case .movie: self = .movie
        case .show: self = .show
        }
    }
}

nonisolated extension WallSort {
    var ffi: FfiLibrarySort {
        switch self {
        case .addedAt: .addedAt
        case .title: .title
        case .year: .year
        case .rating: .rating
        }
    }
}

nonisolated extension SortDirection {
    var ffi: FfiSortDirection { self == .ascending ? .asc : .desc }
}

nonisolated extension WallItem {
    init(_ value: FfiLibraryItem) {
        self.init(
            mediaType: MediaType(value.mediaType), id: value.id, title: value.title,
            originalTitle: value.originalTitle, year: value.year, overview: value.overview,
            rating: value.rating, genres: value.genres, addedAtEpochSec: value.addedAtEpochSec,
            watched: value.watched, lastPlayedAtEpochSec: value.lastPlayedAtEpochSec,
            available: value.available, indexLetter: value.indexLetter,
            poster: picture(value.poster), progressPercent: value.progressPercent,
            seasonCount: value.seasonCount, unwatchedEpisodes: value.unwatchedEpisodes,
            badges: [QualityBadge](core: value.badges))
    }
}

nonisolated extension WallSection {
    init(_ value: FfiLibrarySection) {
        let label: WallSectionLabel = switch value.label {
        case .letter(let letter): .letter(letter)
        case .year(let year): .year(year.map(Int.init))
        case .month(let year, let month): .month(year: Int(year), month: Int(month))
        case .rating(let rating): .rating(rating)
        }
        self.init(label: label, startIndex: Int(clamping: value.startIndex))
    }
}

nonisolated extension LibraryOverview {
    init(_ value: FfiLibraryOverview) {
        self.init(
            hasSources: value.hasSources, allCount: Int(clamping: value.allCount),
            movieCount: Int(clamping: value.movieCount), showCount: Int(clamping: value.showCount),
            animationCount: Int(clamping: value.animationCount),
            years: value.years.map { YearCount(year: Int($0.year), count: Int(clamping: $0.count)) },
            genres: value.genres.map { GenreCount(genre: $0.genre, count: Int(clamping: $0.count)) },
            offlineSources: value.offlineSources.map {
                OfflineSource(
                    sourceId: $0.sourceId, name: $0.name,
                    affectedCount: Int(clamping: $0.affectedCount))
            },
            unrecognized: value.unrecognized.map {
                UnrecognizedSummary(
                    sourceId: $0.sourceId, sourceName: $0.sourceName, folder: $0.folder,
                    videoCount: Int(clamping: $0.videoCount))
            })
    }
}

nonisolated extension Movie {
    init(_ value: FfiMovie) {
        self.init(
            id: value.id, title: value.title, originalTitle: value.originalTitle, year: value.year,
            overview: value.overview, runtimeMs: value.runtimeMs, rating: value.rating,
            genres: value.genres)
    }
}

nonisolated extension Show {
    init(_ value: FfiShow) {
        self.init(
            id: value.id, title: value.title, originalTitle: value.originalTitle, year: value.year,
            overview: value.overview, rating: value.rating, genres: value.genres)
    }
}

nonisolated extension Episode {
    init(_ value: FfiEpisode) {
        self.init(
            id: value.id, showId: value.showId, seasonId: value.seasonId,
            seasonNumber: value.seasonNumber, episodeNumber: value.episodeNumber,
            title: value.title, originalTitle: value.originalTitle, overview: value.overview,
            runtimeMs: value.runtimeMs, rating: value.rating)
    }
}

nonisolated extension HdrFormat {
    init(_ value: FfiHdrFormat) {
        switch value {
        case .sdr: self = .sdr
        case .hdr10: self = .hdr10
        case .hdr10Plus: self = .hdr10Plus
        case .hlg: self = .hlg
        case .dolbyVision: self = .dolbyVision
        }
    }
}

nonisolated extension [QualityBadge] {
    /// A file's badges as the app shows them.
    init(core values: [FfiQualityBadge]) {
        self = QualityBadgeRules.withHDR(values.map(QualityBadge.init))
    }
}

nonisolated extension QualityBadge {
    init(_ value: FfiQualityBadge) {
        self = switch value {
        case .uhd8k: .uhd8k
        case .uhd4k: .uhd4k
        case .qhd1440: .qhd1440
        case .hd1080: .hd1080
        case .hd720: .hd720
        case .sd: .sd
        case .dolbyVision: .dolbyVision
        case .hdr10Plus: .hdr10Plus
        case .hdr10: .hdr10
        case .hlg: .hlg
        case .dolbyAtmos: .dolbyAtmos
        case .dtsX: .dtsX
        case .trueHd: .trueHD
        case .dtsHd: .dtsHD
        case .surround71: .surround71
        case .surround61: .surround61
        case .surround51: .surround51
        case .frameRate(let fps): .frameRate(fps)
        }
    }
}

nonisolated extension ResolutionBucket {
    init(_ value: FfiResolutionBucket) {
        switch value {
        case .sd: self = .sd
        case .hd720: self = .hd720
        case .fullHd1080: self = .fullHd1080
        case .qhd1440: self = .qhd1440
        case .uhd4k: self = .uhd4K
        }
    }
}

nonisolated extension MediaTrack {
    init(_ value: FfiFileTrack) {
        let kind: Kind = switch value.kind {
        case .video: .video
        case .audio: .audio
        case .subtitle: .subtitle
        }
        self.init(
            kind: kind, language: value.language, title: value.title, codec: value.codec,
            profile: value.profile, channels: value.channels, isDefault: value.isDefault,
            isForced: value.isForced, isExternal: value.isExternal)
    }
}

nonisolated extension LibraryFile {
    init(_ value: FfiLibraryFile) {
        let metadata = value.metadata
        self.init(
            id: value.id, sourceId: value.sourceId, locator: value.locator,
            metadata: FileMetadata(
                sizeBytes: metadata.sizeBytes, durationMs: metadata.durationMs,
                width: metadata.width, height: metadata.height, videoCodec: metadata.videoCodec,
                hdrFormat: metadata.hdrFormat.map(HdrFormat.init),
                audioCodec: metadata.audioCodec, audioChannels: metadata.audioChannels))
    }
}

nonisolated extension PlayAction {
    init(_ value: FfiPlayAction) {
        let kind: Kind = switch value.kind {
        case .play: .play
        case .resume: .resume
        case .replay: .replay
        }
        self.init(kind: kind, fileId: value.fileId, startMs: value.startMs, available: value.available)
    }
}

nonisolated extension ContinueItem {
    init(_ value: FfiContinueWatchingItem) {
        self.init(
            movie: value.movie.map(Movie.init), show: value.show.map(Show.init),
            episode: value.episode.map(Episode.init), file: value.file.map(LibraryFile.init),
            fileId: value.fileId, available: value.available, positionMs: value.positionMs,
            durationMs: value.durationMs, lastActivityAtEpochSec: value.lastActivityAtEpochSec,
            poster: picture(value.poster), backdrop: picture(value.backdrop),
            logo: picture(value.logo), still: picture(value.still),
            pauseFrame: picture(value.pauseFrame), action: PlayAction(value.action),
            previousSeasonNumber: value.previousSeasonNumber,
            previousEpisodeNumber: value.previousEpisodeNumber)
    }
}

nonisolated extension PlaybackProgress {
    init(_ value: FfiItemProgress) {
        self.init(
            positionMs: value.positionMs, durationMs: value.durationMs, watched: value.watched,
            fileId: value.fileId, updatedAtEpochSec: value.lastPlayedAtEpochSec)
    }
}

nonisolated extension NextUp {
    init(_ next: FfiNextUp) {
        self.init(
            seasonId: next.seasonId, episodeId: next.episodeId,
            seasonNumber: next.seasonNumber, episodeNumber: next.episodeNumber,
            fileId: next.action.fileId, startMs: next.action.startMs,
            inProgress: next.action.kind == .resume, available: next.action.available)
    }
}

nonisolated extension Credit {
    init(_ value: FfiCredit) {
        self.init(
            person: Person(id: value.person.id, name: value.person.name), role: value.role,
            department: value.department, character: value.character, order: value.order)
    }
}

nonisolated extension MovieVersion {
    init(_ value: FfiMovieVersion) {
        self.init(
            file: LibraryFile(value.file), sourceName: value.sourceName,
            sourceAvailable: value.sourceAvailable, available: value.available,
            manualLink: value.manualLink, resumePositionMs: value.resumePositionMs,
            fileName: value.fileName, folder: value.folder, part: value.part,
            resolution: value.resolution.map(ResolutionBucket.init), hasAtmos: value.hasAtmos,
            bitRateBps: value.bitRateBps, tracks: value.tracks.map(MediaTrack.init),
            durationMs: value.file.metadata.durationMs, badges: [QualityBadge](core: value.badges))
    }
}
