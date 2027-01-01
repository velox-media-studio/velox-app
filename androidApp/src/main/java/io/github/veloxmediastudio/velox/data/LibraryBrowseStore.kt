package io.github.veloxmediastudio.velox.data

import androidx.compose.runtime.Immutable
import io.github.veloxmediastudio.velox.data.model.ContinueItem
import io.github.veloxmediastudio.velox.data.model.ContinueSplit
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.LibraryOverview
import io.github.veloxmediastudio.velox.data.model.LibraryUpdate
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.WallCategory
import io.github.veloxmediastudio.velox.data.model.WallItem
import io.github.veloxmediastudio.velox.data.model.WallQuery
import io.github.veloxmediastudio.velox.data.model.WallSection
import io.github.veloxmediastudio.velox.data.model.WallSort
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

@Immutable
data class LibraryBrowseUiState(
    val loading: Boolean = true,
    val error: String? = null,
    val overview: LibraryOverview = LibraryOverview(hasSources = false),
    val query: WallQuery = WallQuery(),
    val items: List<WallItem> = emptyList(),
    val totalCount: Int = 0,
    val sections: List<WallSection> = emptyList(),
    val continueWatching: List<ContinueItem> = emptyList(),
    val loadingMore: Boolean = false,
    val retryingOffline: Boolean = false,
    val stillOfflineNotice: Boolean = false,
    val revision: Long = 0L,
) {
    val continueSplit: ContinueSplit
        get() = if (!query.isFiltered && overview.scan == null) {
            ContinueSplit.from(continueWatching)
        } else {
            ContinueSplit(null, null, emptyList())
        }

    val resumeItem: ContinueItem?
        get() = continueSplit.hero ?: continueWatching.firstOrNull()
}

interface SortPreferencesStore {
    fun loadSort(): Pair<WallSort, SortDirection>
    fun saveSort(sort: WallSort, direction: SortDirection)
}

object InMemorySortPreferences : SortPreferencesStore {
    private var sort = WallSort.AddedAt
    private var dir = SortDirection.Descending
    override fun loadSort(): Pair<WallSort, SortDirection> = sort to dir
    override fun saveSort(sort: WallSort, direction: SortDirection) {
        this.sort = sort
        this.dir = direction
    }
}

/**
 * Manages the full Library Wall state: overview, Hero/Continue Watching,
 * paged wall items, categories, filters, sorting, scrubber sections,
 * first-scan progress, and offline retry.
 */
class LibraryBrowseStore(
    private val client: LibraryBrowseClient,
    private val scope: CoroutineScope,
    private val sortPrefs: SortPreferencesStore = InMemorySortPreferences,
    private val pageSize: Int = 60,
) {
    private val initialSort = sortPrefs.loadSort()
    private val _state = MutableStateFlow(
        LibraryBrowseUiState(
            query = WallQuery(sort = initialSort.first, direction = initialSort.second),
        ),
    )
    val state: StateFlow<LibraryBrowseUiState> = _state.asStateFlow()

    private var refreshJob: Job? = null
    private var pageJob: Job? = null
    private var observeJob: Job? = null

    fun start() {
        if (observeJob == null) {
            observeJob = scope.launch {
                client.updates().collect { update ->
                    when (update) {
                        is LibraryUpdate.Changed -> reload(silent = true)
                        is LibraryUpdate.Sources -> reload(silent = true)
                        is LibraryUpdate.Scan -> {
                            _state.update { s ->
                                s.copy(overview = s.overview.copy(scan = update.progress))
                            }
                            if (update.progress == null) {
                                reload(silent = true)
                            }
                        }
                    }
                }
            }
        }
        reload(silent = false)
    }

    fun stop() {
        observeJob?.cancel()
        observeJob = null
        refreshJob?.cancel()
        pageJob?.cancel()
    }

    fun reload(silent: Boolean = false) {
        refreshJob?.cancel()
        pageJob?.cancel()
        if (!silent) {
            _state.update { it.copy(loading = it.items.isEmpty() && !it.overview.hasSources, error = null) }
        }
        val query = effectiveQuery(_state.value)
        refreshJob = scope.launch {
            try {
                coroutineScope {
                    val overviewDeferred = async { client.overview() }
                    val pageDeferred = async { client.page(query, offset = 0, limit = pageSize) }
                    val sectionsDeferred = async { client.sections(query) }
                    val cwDeferred = async { client.continueWatching(limit = 12) }

                    val overview = overviewDeferred.await()
                    val page = pageDeferred.await()
                    val sections = sectionsDeferred.await()
                    val cw = cwDeferred.await()

                    _state.update { current ->
                        current.copy(
                            loading = false,
                            error = null,
                            overview = overview,
                            items = page.items,
                            totalCount = page.total,
                            sections = sections,
                            continueWatching = cw,
                            loadingMore = false,
                            revision = page.revision,
                        )
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                _state.update { it.copy(loading = false, error = e.message ?: "error") }
            }
        }
    }

    fun loadMoreIfNeeded(visibleLastIndex: Int) {
        val current = _state.value
        if (current.loading || current.loadingMore) return
        if (current.items.size >= current.totalCount) return
        if (visibleLastIndex < current.items.size - 18) return

        val offset = current.items.size
        val query = effectiveQuery(current)
        _state.update { it.copy(loadingMore = true) }
        pageJob?.cancel()
        pageJob = scope.launch {
            try {
                val page = client.page(query, offset = offset, limit = pageSize)
                _state.update { s ->
                    if (s.items.size != offset) return@update s.copy(loadingMore = false)
                    s.copy(
                        items = s.items + page.items,
                        totalCount = page.total,
                        loadingMore = false,
                        revision = page.revision,
                    )
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Throwable) {
                _state.update { it.copy(loadingMore = false) }
            }
        }
    }

    fun setCategory(category: WallCategory) = updateQuery { it.copy(category = category) }
    fun toggleUnwatched() = updateQuery { it.copy(unwatched = !it.unwatched, longUnwatched = false) }
    fun toggleLongUnwatched() = updateQuery { it.copy(longUnwatched = !it.longUnwatched, unwatched = false) }
    fun toggleUhd4K() = updateQuery { it.copy(uhd4K = !it.uhd4K) }
    fun toggleHdr() = updateQuery { it.copy(hdr = !it.hdr) }
    fun setYear(year: Int?) = updateQuery { it.copy(year = if (it.year == year) null else year) }
    fun setGenre(genre: String?) = updateQuery { it.copy(genre = if (it.genre == genre) null else genre) }

    fun setSort(sort: WallSort) {
        val current = _state.value.query
        val nextDir = if (current.sort == sort) current.direction.reversed else sort.defaultDirection
        sortPrefs.saveSort(sort, nextDir)
        updateQuery { it.copy(sort = sort, direction = nextDir) }
    }

    fun clearFilters() = updateQuery { it.cleared }

    fun setPosterBadges(enabled: Boolean) {
        if (_state.value.query.posterBadges == enabled) return
        _state.update { it.copy(query = it.query.copy(posterBadges = enabled)) }
        if (!_state.value.loading) {
            reload(silent = true)
        }
    }

    fun retryOffline() {
        if (_state.value.retryingOffline) return
        _state.update { it.copy(retryingOffline = true, stillOfflineNotice = false) }
        scope.launch {
            try {
                client.retryOffline()
                val overview = client.overview()
                _state.update {
                    it.copy(
                        retryingOffline = false,
                        overview = overview,
                        stillOfflineNotice = overview.offlineSources.isNotEmpty(),
                    )
                }
                reload(silent = true)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Throwable) {
                _state.update { it.copy(retryingOffline = false, stillOfflineNotice = true) }
            }
        }
    }

    fun dismissStillOfflineNotice() {
        _state.update { it.copy(stillOfflineNotice = false) }
    }

    private fun updateQuery(transform: (WallQuery) -> WallQuery) {
        _state.update { it.copy(query = transform(it.query), items = emptyList(), totalCount = 0) }
        reload(silent = false)
    }

    private fun effectiveQuery(state: LibraryBrowseUiState): WallQuery =
        if (state.overview.scan != null && !state.query.isFiltered) {
            state.query.copy(sort = WallSort.AddedAt, direction = SortDirection.Ascending)
        } else {
            state.query
        }
}
