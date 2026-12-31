package io.github.veloxmediastudio.velox.data

import androidx.compose.runtime.Immutable
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SearchMedia
import io.github.veloxmediastudio.velox.data.model.SearchQuery
import io.github.veloxmediastudio.velox.data.model.SearchResults
import io.github.veloxmediastudio.velox.data.model.SearchScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

interface RecentSearchStorage {
    fun load(): List<String>
    fun save(items: List<String>)
}

class InMemoryRecentSearchStorage : RecentSearchStorage {
    private var items: List<String> = emptyList()
    override fun load(): List<String> = items
    override fun save(items: List<String>) { this.items = items }
}

@Immutable
data class SearchUiState(
    val query: String = "",
    val scope: SearchScope? = null,
    val loading: Boolean = false,
    val results: SearchResults = SearchResults(),
    val error: String? = null,
    val recents: List<String> = emptyList(),
    val hasSearched: Boolean = false,
)

/**
 * Unified library/source search model mirroring iOS `SearchModel`:
 * 120ms debounce, 300ms slow-query spinner, Latin Pinyin joined-letters fallback,
 * recent search persistence (max 10), person works & section expansion.
 */
class SearchModel(
    private val client: SearchClient,
    private val coroutineScope: CoroutineScope,
    private val recentStorage: RecentSearchStorage = InMemoryRecentSearchStorage(),
    private val debounceMs: Long = 120L,
    private val spinnerDelayMs: Long = 300L,
) {
    private val _state = MutableStateFlow(SearchUiState(recents = recentStorage.load()))
    val state: StateFlow<SearchUiState> = _state.asStateFlow()

    private var searchJob: Job? = null
    private var spinnerJob: Job? = null

    fun setScope(scope: SearchScope?) {
        _state.update { it.copy(scope = scope) }
        val q = _state.value.query.trim()
        if (q.isNotEmpty()) runSearch(q, immediate = true)
    }

    fun clearScope() = setScope(null)

    fun setQuery(text: String) {
        _state.update { it.copy(query = text) }
        val trimmed = text.trim()
        if (trimmed.isEmpty()) {
            cancelPending()
            _state.update { it.copy(loading = false, results = SearchResults(), error = null, hasSearched = false) }
            return
        }
        runSearch(trimmed, immediate = false)
    }

    fun submit(text: String = _state.value.query) {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return
        recordRecent(trimmed)
        _state.update { it.copy(query = trimmed) }
        runSearch(trimmed, immediate = true)
    }

    fun selectRecent(term: String) {
        _state.update { it.copy(query = term) }
        recordRecent(term)
        runSearch(term, immediate = true)
    }

    fun removeRecent(term: String) {
        val next = _state.value.recents.filterNot { it == term }
        recentStorage.save(next)
        _state.update { it.copy(recents = next) }
    }

    fun clearRecents() {
        recentStorage.save(emptyList())
        _state.update { it.copy(recents = emptyList()) }
    }

    fun refresh() {
        val trimmed = _state.value.query.trim()
        if (trimmed.isNotEmpty()) {
            runSearch(trimmed, immediate = true)
        }
    }

    suspend fun loadPersonWorks(personId: Long): List<SearchMedia> = client.personWorks(personId)

    suspend fun loadExpanded(limit: Int = 200): SearchResults {
        val current = _state.value
        val trimmed = current.query.trim()
        if (trimmed.isEmpty()) return SearchResults()
        return client.search(SearchQuery(text = trimmed, scope = current.scope, limit = limit))
    }

    private fun runSearch(text: String, immediate: Boolean) {
        cancelPending()
        val currentScope = _state.value.scope
        searchJob = coroutineScope.launch {
            if (!immediate && debounceMs > 0L) delay(debounceMs)
            spinnerJob = launch {
                if (spinnerDelayMs > 0L) delay(spinnerDelayMs)
                _state.update { it.copy(loading = true) }
            }
            try {
                var results = client.search(SearchQuery(text = text, scope = currentScope, limit = 20))
                if (results.isEmpty) {
                    val joined = joinedLetters(text)
                    if (joined != null && joined != text) {
                        results = client.search(SearchQuery(text = joined, scope = currentScope, limit = 20))
                    }
                }
                spinnerJob?.cancel()
                _state.update { it.copy(loading = false, results = results, error = null, hasSearched = true) }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                spinnerJob?.cancel()
                _state.update { it.copy(loading = false, error = e.message ?: "error", hasSearched = true) }
            }
        }
    }

    private fun cancelPending() {
        searchJob?.cancel()
        spinnerJob?.cancel()
    }

    private fun recordRecent(term: String) {
        val next = (listOf(term) + _state.value.recents.filterNot { it.equals(term, ignoreCase = true) }).take(MAX_RECENTS)
        recentStorage.save(next)
        _state.update { it.copy(recents = next) }
    }

    companion object {
        private const val MAX_RECENTS = 10

        /**
         * Joins space-separated ASCII letters for Pinyin IME composition
         * (e.g. "liu lang di qiu" -> "liulangdiqiu"). Returns null otherwise.
         */
        fun joinedLetters(text: String): String? {
            if (!text.contains(' ')) return null
            if (text.any { ch -> ch != ' ' && ch !in 'a'..'z' && ch !in 'A'..'Z' }) return null
            val joined = text.filter { it != ' ' }
            return joined.takeIf { it.length >= 2 }
        }
    }
}
