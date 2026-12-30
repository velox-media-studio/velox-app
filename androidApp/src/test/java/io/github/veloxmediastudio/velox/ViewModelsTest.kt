package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.LoadUiState
import io.github.veloxmediastudio.velox.data.LoadViewModel
import io.github.veloxmediastudio.velox.data.model.Artwork
import io.github.veloxmediastudio.velox.data.model.LibraryEntry
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.Season
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.Show
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ViewModelsTest {
    private val dispatcher = StandardTestDispatcher()

    @Before fun setUp() { Dispatchers.setMain(dispatcher) }
    @After fun tearDown() { Dispatchers.resetMain() }

    private fun movieDetail() = MovieDetail(
        movie = Movie(1, "雾港"),
        versions = emptyList(),
        people = emptyList(),
        progress = null,
        artwork = Artwork("art_fog", "art_fog", null),
    )

    private fun showDetail() = ShowDetail(
        show = Show(9, "第七个信号"),
        seasons = listOf(SeasonDetail(Season(901, 9, 1), emptyList())),
        people = emptyList(),
    )

    @Test fun succeedsAndRetriesAfterFailure() = runTest(dispatcher) {
        var calls = 0
        val vm = LoadViewModel {
            calls++
            if (calls == 1) throw IOException("offline")
            movieDetail()
        }
        advanceUntilIdle()
        assertEquals(LoadUiState.Error, vm.state.value)
        vm.retry()
        advanceUntilIdle()
        assertTrue(vm.state.value is LoadUiState.Success)
        assertEquals("雾港", (vm.state.value as LoadUiState.Success).detail.movie.title)
        assertEquals(2, calls)
    }

    @Test fun retryCancelsPreviousRequest() = runTest(dispatcher) {
        var cancelled = false
        var calls = 0
        val vm = LoadViewModel {
            calls++
            if (calls == 1) {
                try {
                    awaitCancellation()
                } finally {
                    cancelled = true
                }
            }
            movieDetail()
        }
        advanceUntilIdle()
        assertEquals(LoadUiState.Loading, vm.state.value)
        vm.retry()
        advanceUntilIdle()
        assertTrue(cancelled)
        assertTrue(vm.state.value is LoadUiState.Success)
        assertEquals(2, calls)
    }

    @Test fun silentRefreshUpdatesAndFailureKeepsContent() = runTest(dispatcher) {
        var calls = 0
        val original = movieDetail()
        val updated = original.copy(movie = original.movie.copy(title = "新标题"))
        val vm = LoadViewModel {
            calls++
            when (calls) {
                1 -> original
                2 -> throw IOException("offline")
                else -> updated
            }
        }
        advanceUntilIdle()
        assertTrue(vm.state.value is LoadUiState.Success)

        val emissions = mutableListOf<LoadUiState<MovieDetail>>()
        val collector = launch { vm.state.toList(emissions) }
        vm.refreshSilently()
        advanceUntilIdle()
        assertEquals(original, (vm.state.value as LoadUiState.Success).detail)
        assertTrue("silent refresh must not show loading", emissions.none { it is LoadUiState.Loading })

        vm.refreshSilently()
        advanceUntilIdle()
        assertEquals("新标题", (vm.state.value as LoadUiState.Success).detail.movie.title)
        collector.cancel()
    }

    @Test fun saveSuccessAndFailureRestoresContent() = runTest(dispatcher) {
        val original = movieDetail()
        val watched = original.copy(movie = original.movie.copy(title = "已看"))
        var fail = true
        val vm = LoadViewModel { original }
        advanceUntilIdle()
        var errors = 0
        val gate = CompletableDeferred<Unit>()
        vm.save({ gate.await(); if (fail) throw IOException("fail") else watched }, onError = { errors++ })
        advanceUntilIdle()
        assertTrue(vm.saving.value)
        // Second click while saving is ignored.
        vm.save({ watched }, onError = { errors++ })
        gate.complete(Unit)
        advanceUntilIdle()
        assertEquals(1, errors)
        assertFalse(vm.saving.value)
        assertEquals(original, (vm.state.value as LoadUiState.Success).detail)

        fail = false
        vm.save({ watched }, onError = { errors++ })
        advanceUntilIdle()
        assertEquals(1, errors)
        assertEquals("已看", (vm.state.value as LoadUiState.Success).detail.movie.title)
    }

    @Test fun saveCancelsInFlightRefreshSoStaleDataCannotOverwriteIt() = runTest(dispatcher) {
        val original = movieDetail()
        val saved = original.copy(movie = original.movie.copy(title = "已保存"))
        val stale = original.copy(movie = original.movie.copy(title = "旧数据"))
        var fetchCalls = 0
        val refreshGate = CompletableDeferred<MovieDetail>()
        val saveGate = CompletableDeferred<Unit>()
        val vm = LoadViewModel {
            fetchCalls++
            if (fetchCalls == 1) original else refreshGate.await()
        }
        advanceUntilIdle()
        vm.refreshSilently()
        advanceUntilIdle()
        assertTrue(vm.state.value is LoadUiState.Success)

        vm.save({ saveGate.await(); saved }, onError = {})
        advanceUntilIdle()
        saveGate.complete(Unit)
        advanceUntilIdle()
        assertEquals("已保存", (vm.state.value as LoadUiState.Success).detail.movie.title)

        // Even if the old refresh request returns later, it must not overwrite the save.
        refreshGate.complete(stale)
        advanceUntilIdle()
        assertEquals("已保存", (vm.state.value as LoadUiState.Success).detail.movie.title)
    }

    @Test fun refreshDuringSaveRunsOnceAfterSaveCompletes() = runTest(dispatcher) {
        val original = movieDetail()
        val saved = original.copy(movie = original.movie.copy(title = "已保存"))
        val refreshed = original.copy(movie = original.movie.copy(title = "刷新后"))
        var fetchCalls = 0
        val saveGate = CompletableDeferred<Unit>()
        val vm = LoadViewModel {
            fetchCalls++
            if (fetchCalls == 1) original else refreshed
        }
        advanceUntilIdle()
        assertEquals(1, fetchCalls)

        vm.save({ saveGate.await(); saved }, onError = {})
        advanceUntilIdle()
        assertTrue(vm.saving.value)
        vm.refreshSilently()
        vm.refreshSilently()
        advanceUntilIdle()
        assertEquals("Refresh must wait while saving", 1, fetchCalls)
        assertEquals("雾港", (vm.state.value as LoadUiState.Success).detail.movie.title)

        saveGate.complete(Unit)
        advanceUntilIdle()
        assertFalse(vm.saving.value)
        assertEquals("One coalesced refresh runs after saving", 2, fetchCalls)
        assertEquals("刷新后", (vm.state.value as LoadUiState.Success).detail.movie.title)
    }

    @Test fun libraryEmptyClientTypesCompile() {
        // Ensures generic state can also represent library lists.
        val state: LoadUiState<List<LibraryEntry>> = LoadUiState.Success(emptyList())
        assertTrue(state is LoadUiState.Success)
        assertTrue(EmptyClientCheck.client is LibraryClient)
    }

    private object EmptyClientCheck {
        val client: LibraryClient = object : LibraryClient {
            override suspend fun libraryEntries(): List<LibraryEntry> = emptyList()
            override suspend fun movieDetail(id: Long): MovieDetail = error("empty")
            override suspend fun showDetail(id: Long): ShowDetail = error("empty")
            override suspend fun setMovieWatched(id: Long, watched: Boolean): MovieDetail = error("empty")
            override suspend fun setShowWatched(id: Long, watched: Boolean): ShowDetail = error("empty")
        }
    }
}
