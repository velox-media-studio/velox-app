package io.github.veloxmediastudio.velox.data.model

import androidx.compose.runtime.Immutable

/** Picture reference that can point to a debug drawable, a Rust core image id, or a local file. */
@Immutable
sealed interface ImageRef {
    data class Asset(val name: String) : ImageRef
    data class Core(val imageId: Long) : ImageRef
    data class LocalFile(val path: String) : ImageRef

    fun toKey(): String = when (this) {
        is Asset -> name
        is Core -> "$CORE_PREFIX$imageId"
        is LocalFile -> "$FILE_PREFIX$path"
    }

    companion object {
        private const val CORE_PREFIX = "core:"
        private const val FILE_PREFIX = "file:"

        fun fromKey(key: String?): ImageRef? {
            if (key.isNullOrBlank()) return null
            return when {
                key.startsWith(CORE_PREFIX) -> key.removePrefix(CORE_PREFIX).toLongOrNull()?.let { Core(it) }
                key.startsWith(FILE_PREFIX) -> LocalFile(key.removePrefix(FILE_PREFIX))
                else -> Asset(key)
            }
        }
    }
}

enum class MediaType { Movie, Show }

enum class TrackKind { Video, Audio, Subtitle }

data class FileTrack(
    val kind: TrackKind,
    val codec: String?,
    val language: String?,
    val title: String?,
    val channels: Int?,
    val profile: String?,
    val isDefault: Boolean = false,
    val isForced: Boolean = false,
    val isExternal: Boolean = false,
)

data class FileDetail(
    val file: LibraryFile,
    val sourceName: String,
    val tracks: List<FileTrack>,
)

/** What the player should open. Mirrors Rust `FfiPlayTarget` plus local URIs/paths. */
sealed interface PlayTarget {
    val displayTitle: String
    val startMs: Long

    data class Movie(
        val movieId: Long,
        val fileId: Long,
        override val displayTitle: String,
        override val startMs: Long = 0L,
        val qualityId: String? = null,
    ) : PlayTarget

    data class Episode(
        val showId: Long,
        val episodeId: Long,
        val fileId: Long,
        override val displayTitle: String,
        override val startMs: Long = 0L,
        val qualityId: String? = null,
    ) : PlayTarget

    data class SourceFile(
        val sourceId: Long,
        val path: String,
        val fileId: Long? = null,
        val sourceName: String = "",
        override val displayTitle: String,
        override val startMs: Long = 0L,
    ) : PlayTarget

    data class LocalUri(
        val uriString: String,
        override val displayTitle: String,
        override val startMs: Long = 0L,
    ) : PlayTarget
}
