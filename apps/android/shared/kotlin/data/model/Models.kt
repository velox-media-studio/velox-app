package io.github.veloxmediastudio.velox.data.model

/** Page artwork references. Not present in the Rust library types yet. */
data class Artwork(
    val posterKey: String? = null,
    val backdropKey: String? = null,
    val logoKey: String? = null,
)

enum class HdrFormat { Sdr, Hdr10, Hdr10Plus, Hlg, DolbyVision }

data class PlaybackProgress(
    val positionMs: Long,
    val durationMs: Long,
    val watched: Boolean,
    val fileId: Long? = null,
    val updatedAtEpochSec: Long? = null,
) {
    val ratio: Float
        get() = if (durationMs <= 0) 0f else (positionMs.toFloat() / durationMs).coerceIn(0f, 1f)
    val effectivelyWatched: Boolean get() = watched || ratio >= 0.9f
    val remainingMs: Long get() = if (durationMs > positionMs) durationMs - positionMs else 0L
}

data class FileMetadata(
    val sizeBytes: Long = 0,
    val durationMs: Long? = null,
    val width: Int? = null,
    val height: Int? = null,
    val videoCodec: String? = null,
    val hdrFormat: HdrFormat? = null,
    val audioCodec: String? = null,
    val audioChannels: Int? = null,
)

data class LibraryFile(
    val id: Long,
    val sourceId: Long,
    val locator: String,
    val metadata: FileMetadata,
)

data class MediaQuality(
    val id: String,
    val bitrateMbps: Double,
    val labelKey: String? = null,
    val directPlay: Boolean,
)

data class MovieVersion(
    val file: LibraryFile,
    val sourceName: String,
    val sourceAvailable: Boolean,
    val available: Boolean,
    val manualLink: Boolean = false,
    val resumePositionMs: Long? = null,
    val qualities: List<MediaQuality> = emptyList(),
    val audioTracks: List<String> = emptyList(),
    val subtitleTracks: List<String> = emptyList(),
    val badges: List<QualityBadge> = emptyList(),
) {
    val hasMultipleQualities: Boolean get() = qualities.size > 1
}

data class Person(
    val id: Long,
    val name: String,
)

data class Credit(
    val person: Person,
    val role: String,
    val department: String? = null,
    val character: String? = null,
    val order: Int = 0,
)

data class Movie(
    val id: Long,
    val title: String,
    val originalTitle: String? = null,
    val sortTitle: String = "",
    val year: Int? = null,
    val overview: String? = null,
    val runtimeMs: Long? = null,
    val rating: Double? = null,
    val genres: List<String> = emptyList(),
)

data class MovieDetail(
    val movie: Movie,
    val versions: List<MovieVersion>,
    val people: List<Credit>,
    val progress: PlaybackProgress?,
    val artwork: Artwork? = null,
    val audioTracks: List<String> = emptyList(),
    val subtitleTracks: List<String> = emptyList(),
    val sourceLastConnected: String? = null,
)

data class Show(
    val id: Long,
    val title: String,
    val originalTitle: String? = null,
    val sortTitle: String = "",
    val year: Int? = null,
    val overview: String? = null,
    val rating: Double? = null,
    val genres: List<String> = emptyList(),
)

data class Season(
    val id: Long,
    val showId: Long,
    val seasonNumber: Int,
    val title: String? = null,
    val overview: String? = null,
)

data class Episode(
    val id: Long,
    val showId: Long,
    val seasonId: Long,
    val seasonNumber: Int,
    val episodeNumber: Int,
    val title: String,
    val originalTitle: String? = null,
    val overview: String? = null,
    val runtimeMs: Long? = null,
    val rating: Double? = null,
)

data class EpisodeWithProgress(
    val episode: Episode,
    val progress: PlaybackProgress?,
    val available: Boolean,
    val fileId: Long? = null,
    val stillKey: String? = null,
    val file: LibraryFile? = null,
    val sourceName: String? = null,
    val badges: List<QualityBadge> = emptyList(),
)

data class SeasonDetail(
    val season: Season,
    val episodes: List<EpisodeWithProgress>,
)

data class NextUp(
    val seasonId: Long,
    val episodeId: Long,
    val seasonNumber: Int,
    val episodeNumber: Int,
    val fileId: Long?,
    val startMs: Long,
    val inProgress: Boolean,
    val available: Boolean,
)

data class ShowDetail(
    val show: Show,
    val seasons: List<SeasonDetail>,
    val people: List<Credit>,
    val artwork: Artwork? = null,
    val nextUp: NextUp? = null,
    val sourceLastConnected: String? = null,
    val badges: List<QualityBadge> = emptyList(),
)

enum class LibraryEntryType { Movie, Show }

data class LibraryEntry(
    val id: Long,
    val type: LibraryEntryType,
    val title: String,
    val artwork: Artwork,
)
