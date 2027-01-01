package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.LibraryBrowseStore
import io.github.veloxmediastudio.velox.data.model.ContinueItem
import io.github.veloxmediastudio.velox.data.model.ContinueSplit
import io.github.veloxmediastudio.velox.data.model.ImageRef
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.LibraryOverview
import io.github.veloxmediastudio.velox.data.model.LibraryUpdate
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.OfflineSource
import io.github.veloxmediastudio.velox.data.model.PlayAction
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.StoppedWhen
import io.github.veloxmediastudio.velox.data.model.WallCategory
import io.github.veloxmediastudio.velox.data.model.WallDevice
import io.github.veloxmediastudio.velox.data.model.WallItem
import io.github.veloxmediastudio.velox.data.model.WallLayout
import io.github.veloxmediastudio.velox.data.model.WallPage
import io.github.veloxmediastudio.velox.data.model.WallQuery
import io.github.veloxmediastudio.velox.data.model.WallSection
import io.github.veloxmediastudio.velox.data.model.WallSectionLabel
import io.github.veloxmediastudio.velox.data.model.WallSectioning
import io.github.veloxmediastudio.velox.data.model.WallSort
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Calendar
import java.util.TimeZone

class LibraryBrowseLogicTest {
    @Test fun stoppedWhenClassifiesRelativeDaysAndEvening() {
        val tz = TimeZone.getTimeZone("UTC")
        fun epoch(year: Int, month: Int, day: Int, hour: Int): Long {
            val cal = Calendar.getInstance(tz).apply {
                set(year, month - 1, day, hour, 0, 0)
                set(Calendar.MILLISECOND, 0)
            }
            return cal.timeInMillis / 1000L
        }
        val cal = Calendar.getInstance(tz)
        val now = epoch(2026, 6, 15, 14)

        assertEquals(StoppedWhen.Today, StoppedWhen.of(epoch(2026, 6, 15, 9), now, cal))
        assertEquals(StoppedWhen.LastNight, StoppedWhen.of(epoch(2026, 6, 14, 21), now, cal))
        assertEquals(StoppedWhen.Yesterday, StoppedWhen.of(epoch(2026, 6, 14, 15), now, cal))
        assertTrue(StoppedWhen.of(epoch(2026, 6, 12, 10), now, cal) is StoppedWhen.Weekday)
        assertEquals(StoppedWhen.CalendarDate(6, 1), StoppedWhen.of(epoch(2026, 6, 1, 10), now, cal))
    }

    @Test fun continueSplitSelectsHeroImagePriority() {
        val withPause = ContinueItem(
            movie = Movie(1L, "Alpha"),
            fileId = 10L,
            available = true,
            positionMs = 1000L,
            durationMs = 5000L,
            lastActivityAtEpochSec = 100L,
            backdrop = ImageRef.Core(1L),
            still = ImageRef.Core(2L),
            pauseFrame = ImageRef.Core(3L),
            action = PlayAction(PlayAction.Kind.Resume, 10L, 1000L, true),
        )
        val second = withPause.copy(movie = Movie(2L, "Beta"), fileId = 11L)
        val split = ContinueSplit.from(listOf(withPause, second))
        assertEquals(withPause, split.hero)
        assertEquals(ImageRef.Core(3L), split.heroImage)
        assertEquals(listOf(second), split.others)

        val noHeroImage = withPause.copy(backdrop = null, still = null, pauseFrame = null)
        val noHeroSplit = ContinueSplit.from(listOf(noHeroImage, second))
        assertNull(noHeroSplit.hero)
        assertEquals(2, noHeroSplit.others.size)
    }

    @Test fun wallLayoutMatchesResponsiveColumnRules() {
        assertEquals(3, WallLayout.columns(WallDevice.Phone, 390f, landscape = false))
        assertEquals(5, WallLayout.columns(WallDevice.Tablet, 768f, landscape = false))
        assertEquals(6, WallLayout.columns(WallDevice.Tablet, 1024f, landscape = true))
        val layout = WallLayout.create(WallDevice.Phone, 360f, landscape = false)
        assertEquals(3, layout.columns)
        assertEquals(2, layout.rows(4))
    }

    @Test fun wallSectioningBuildsSectionsAndBinarySearchesIndex() {
        val items = listOf(
            WallItem(MediaType.Movie, 1L, "Alpha", indexLetter = "A", year = 2024, rating = 8.46),
            WallItem(MediaType.Movie, 2L, "Apex", indexLetter = "a", year = 2024, rating = 8.44),
            WallItem(MediaType.Movie, 3L, "99", indexLetter = "9", year = 2023, rating = null),
        )
        val letterSections = WallSectioning.sections(items, WallSort.Title)
        assertEquals(2, letterSections.size)
        assertEquals(WallSectionLabel.Letter("A"), WallSectioning.labelAt(1, letterSections))
        assertEquals(WallSectionLabel.Letter("#"), WallSectioning.labelAt(2, letterSections))

        val yearSections = WallSectioning.sections(items, WallSort.Year)
        assertEquals(WallSectionLabel.Year(2024), WallSectioning.labelAt(0, yearSections))
        assertEquals(WallSectionLabel.Year(2023), WallSectioning.labelAt(2, yearSections))
    }

    @Test fun libraryBrowseStoreLoadsFiltersSortsPaginatesAndRetriesOffline() = runTest {
        val updates = MutableSharedFlow<LibraryUpdate>(extraBufferCapacity = 4)
        var offlineStill = true
        val fakeClient = object : LibraryBrowseClient {
            override suspend fun overview() = LibraryOverview(
                hasSources = true,
                allCount = 4,
                movieCount = 3,
                showCount = 1,
                offlineSources = if (offlineStill) listOf(OfflineSource(1L, "NAS", 2)) else emptyList(),
            )
            override suspend fun page(query: WallQuery, offset: Int, limit: Int): WallPage {
                val base = (1..4).map { i ->
                    WallItem(
                        mediaType = if (i == 4) MediaType.Show else MediaType.Movie,
                        id = i.toLong(),
                        title = "Title $i",
                        year = 2020 + i,
                    )
                }.filter { query.category == WallCategory.All || (query.category == WallCategory.Show && it.mediaType == MediaType.Show) }
                return WallPage(items = base.drop(offset).take(limit), total = base.size, revision = 1L)
            }
            override suspend fun sections(query: WallQuery) = listOf(WallSection(WallSectionLabel.Letter("T"), 0))
            override suspend fun continueWatching(limit: Int) = emptyList<ContinueItem>()
            override fun updates(): Flow<LibraryUpdate> = updates
            override suspend fun retryOffline() { offlineStill = false }
        }

        val storeScope = kotlinx.coroutines.CoroutineScope(coroutineContext + kotlinx.coroutines.SupervisorJob())
        try {
            val store = LibraryBrowseStore(fakeClient, storeScope, pageSize = 2)
            store.start()
            advanceUntilIdle()

            assertFalse(store.state.value.loading)
            assertEquals(2, store.state.value.items.size)
            assertEquals(4, store.state.value.totalCount)

            store.loadMoreIfNeeded(1)
            advanceUntilIdle()
            assertEquals(4, store.state.value.items.size)

            store.setSort(WallSort.Title)
            advanceUntilIdle()
            assertEquals(WallSort.Title, store.state.value.query.sort)
            assertEquals(SortDirection.Ascending, store.state.value.query.direction)

            store.setSort(WallSort.Title)
            advanceUntilIdle()
            assertEquals(SortDirection.Descending, store.state.value.query.direction)

            store.setCategory(WallCategory.Show)
            advanceUntilIdle()
            assertEquals(1, store.state.value.items.size)
            assertTrue(store.state.value.query.isFiltered)

            store.clearFilters()
            advanceUntilIdle()
            assertFalse(store.state.value.query.isFiltered)

            store.retryOffline()
            advanceUntilIdle()
            assertTrue(store.state.value.overview.offlineSources.isEmpty())
            assertFalse(store.state.value.stillOfflineNotice)

            store.stop()
        } finally {
            storeScope.coroutineContext[kotlinx.coroutines.Job]?.cancel()
        }
    }
}
