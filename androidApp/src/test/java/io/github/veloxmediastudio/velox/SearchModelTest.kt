package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.InMemoryRecentSearchStorage
import io.github.veloxmediastudio.velox.data.SearchModel
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SearchGroup
import io.github.veloxmediastudio.velox.data.model.SearchMedia
import io.github.veloxmediastudio.velox.data.model.SearchQuery
import io.github.veloxmediastudio.velox.data.model.SearchResults
import io.github.veloxmediastudio.velox.data.model.SearchScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SearchModelTest {
    @Test fun joinedLettersHandlesPinyinImeSpacing() {
        assertEquals("liulangdiqiu", SearchModel.joinedLetters("liu lang di qiu"))
        assertNull(SearchModel.joinedLetters("nospace"))
        assertNull(SearchModel.joinedLetters("中文 空格"))
        assertNull(SearchModel.joinedLetters("a 1"))
    }

    @Test fun searchModelRunsPinyinFallbackAndPersistsRecents() = runTest {
        val queriesSeen = mutableListOf<String>()
        val client = object : SearchClient {
            override suspend fun search(query: SearchQuery): SearchResults {
                queriesSeen.add(query.text)
                return if (query.text == "liulangdiqiu") {
                    SearchResults(
                        best = SearchMedia(MediaType.Movie, 1L, "流浪地球"),
                        media = SearchGroup(listOf(SearchMedia(MediaType.Movie, 1L, "流浪地球"))),
                    )
                } else {
                    SearchResults()
                }
            }
            override suspend fun personWorks(id: Long) = emptyList<SearchMedia>()
        }

        val storage = InMemoryRecentSearchStorage()
        val model = SearchModel(client, this, storage, debounceMs = 10L, spinnerDelayMs = 100L)

        model.setQuery("liu lang di qiu")
        advanceUntilIdle()
        assertEquals(listOf("liu lang di qiu", "liulangdiqiu"), queriesSeen)
        assertEquals("流浪地球", model.state.value.results.best?.title)

        // Recents cap at 10 and deduplicate case-insensitively
        for (i in 1..12) {
            model.submit("term $i")
        }
        advanceUntilIdle()
        assertEquals(10, model.state.value.recents.size)
        assertEquals("term 12", model.state.value.recents.first())

        model.removeRecent("term 12")
        assertEquals(9, model.state.value.recents.size)
        model.clearRecents()
        assertTrue(model.state.value.recents.isEmpty())

        // Scope updates re-run search
        model.setScope(SearchScope(2L, "Movies", "Movies"))
        advanceUntilIdle()
        assertEquals(2L, model.state.value.scope?.sourceId)
        model.clearScope()
        assertNull(model.state.value.scope)
    }
}
