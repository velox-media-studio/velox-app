package io.github.veloxmediastudio.velox.data

import io.github.veloxmediastudio.velox.BuildConfig
import io.github.veloxmediastudio.velox.data.model.FileDetail
import io.github.veloxmediastudio.velox.data.model.LibraryEntry
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.ShowDetail

interface LibraryClient {
    suspend fun libraryEntries(): List<LibraryEntry>
    suspend fun movieDetail(id: Long): MovieDetail
    suspend fun showDetail(id: Long): ShowDetail
    suspend fun setMovieWatched(id: Long, watched: Boolean): MovieDetail
    suspend fun setShowWatched(id: Long, watched: Boolean): ShowDetail
    suspend fun fileDetail(fileId: Long): FileDetail? = null
}

/** Release placeholder until the Rust library is connected. */
object EmptyLibraryClient : LibraryClient {
    override suspend fun libraryEntries(): List<LibraryEntry> = emptyList()
    override suspend fun movieDetail(id: Long): MovieDetail = error("Library is empty")
    override suspend fun showDetail(id: Long): ShowDetail = error("Library is empty")
    override suspend fun setMovieWatched(id: Long, watched: Boolean): MovieDetail = error("Library is empty")
    override suspend fun setShowWatched(id: Long, watched: Boolean): ShowDetail = error("Library is empty")
}

object LibraryClients {
    fun create(scenario: String?): LibraryClient {
        if (BuildConfig.DEBUG) {
            try {
                val type = Class.forName("io.github.veloxmediastudio.velox.sample.SampleLibraryClient")
                val constructor = type.getConstructor(String::class.java)
                return constructor.newInstance(scenario) as LibraryClient
            } catch (_: Throwable) {
                // Fall through to the empty library.
            }
        }
        return EmptyLibraryClient
    }
}
