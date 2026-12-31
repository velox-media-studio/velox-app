package io.github.veloxmediastudio.velox.data.model

interface SearchClient {
    suspend fun search(query: SearchQuery): SearchResults
    suspend fun personWorks(id: Long): List<SearchMedia>
}

object EmptySearchClient : SearchClient {
    override suspend fun search(query: SearchQuery): SearchResults = SearchResults()
    override suspend fun personWorks(id: Long): List<SearchMedia> = emptyList()
}

data class SearchScope(
    val sourceId: Long,
    val folder: String,
    val folderName: String = "",
)

data class SearchQuery(
    val text: String,
    val scope: SearchScope? = null,
    val limit: Int = 20,
)

data class SearchGroup<T>(
    val items: List<T> = emptyList(),
    val hasMore: Boolean = false,
)

data class SearchResults(
    val here: SearchGroup<SearchFile> = SearchGroup(),
    val best: SearchMedia? = null,
    val media: SearchGroup<SearchMedia> = SearchGroup(),
    val episodes: SearchGroup<SearchEpisode> = SearchGroup(),
    val files: SearchGroup<SearchFile> = SearchGroup(),
    val people: SearchGroup<SearchPerson> = SearchGroup(),
) {
    val isEmpty: Boolean
        get() = best == null &&
            here.items.isEmpty() &&
            media.items.isEmpty() &&
            episodes.items.isEmpty() &&
            files.items.isEmpty() &&
            people.items.isEmpty()
}

enum class SearchSection { Here, Media, Episodes, Files, People }

data class SearchMedia(
    val mediaType: MediaType,
    val mediaId: Long,
    val title: String,
    val originalTitle: String? = null,
    val year: Int? = null,
    val genres: List<String> = emptyList(),
    val poster: ImageRef? = null,
    val progress: PlaybackProgress? = null,
    val nextUp: NextUp? = null,
    val watched: Boolean = false,
    val available: Boolean = true,
    val matchedPerson: String? = null,
) {
    val key: String get() = "${mediaType.name}-$mediaId"
}

data class SearchEpisode(
    val id: Long,
    val showId: Long,
    val showTitle: String,
    val seasonNumber: Int,
    val episodeNumber: Int,
    val title: String,
    val still: ImageRef? = null,
    val fileId: Long,
    val progress: PlaybackProgress? = null,
    val watched: Boolean = false,
    val available: Boolean = true,
)

data class SearchFile(
    val sourceId: Long,
    val sourceName: String,
    val path: String,
    val fileId: Long? = null,
    val isDirectory: Boolean = false,
    val sizeBytes: Long = 0L,
    val owner: Owner? = null,
    val available: Boolean = true,
) {
    sealed interface Owner {
        data class Movie(val id: Long, val title: String) : Owner
        data class Episode(
            val id: Long,
            val showId: Long,
            val showTitle: String,
            val seasonNumber: Int,
            val episodeNumber: Int,
            val title: String,
        ) : Owner
    }

    val id: String get() = "$sourceId/${if (isDirectory) "d" else "f"}/$path"
    val name: String get() = path.substringAfterLast('/', path)
}

data class SearchPerson(
    val id: Long,
    val name: String,
    val avatar: ImageRef? = null,
    val workCount: Int = 0,
)
