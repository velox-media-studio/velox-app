package io.github.veloxmediastudio.velox.data.model

import androidx.compose.runtime.Immutable
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import java.util.Calendar
import java.util.Date
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** Where the library page gets its data. */
interface LibraryBrowseClient {
    suspend fun overview(): LibraryOverview
    suspend fun page(query: WallQuery, offset: Int, limit: Int): WallPage
    suspend fun sections(query: WallQuery): List<WallSection>
    suspend fun continueWatching(limit: Int): List<ContinueItem>
    fun updates(): Flow<LibraryUpdate>
    suspend fun retryOffline()
}

object EmptyLibraryBrowseClient : LibraryBrowseClient {
    override suspend fun overview(): LibraryOverview = LibraryOverview(hasSources = false)
    override suspend fun page(query: WallQuery, offset: Int, limit: Int): WallPage = WallPage(emptyList(), 0, 0L)
    override suspend fun sections(query: WallQuery): List<WallSection> = emptyList()
    override suspend fun continueWatching(limit: Int): List<ContinueItem> = emptyList()
    override fun updates(): Flow<LibraryUpdate> = emptyFlow()
    override suspend fun retryOffline() {}
}

enum class WallCategory { All, Movie, Show, Animation }

enum class WallSort {
    AddedAt,
    Title,
    Year,
    Rating,
    ;

    val defaultDirection: SortDirection
        get() = if (this == Title) SortDirection.Ascending else SortDirection.Descending
}

enum class SortDirection {
    Ascending,
    Descending,
    ;

    val reversed: SortDirection
        get() = if (this == Ascending) Descending else Ascending
}

@Immutable
data class WallQuery(
    val category: WallCategory = WallCategory.All,
    val unwatched: Boolean = false,
    val longUnwatched: Boolean = false,
    val uhd4K: Boolean = false,
    val hdr: Boolean = false,
    val year: Int? = null,
    val genre: String? = null,
    val sort: WallSort = WallSort.AddedAt,
    val direction: SortDirection = SortDirection.Descending,
    val posterBadges: Boolean = false,
) {
    val isFiltered: Boolean
        get() = category != WallCategory.All || unwatched || longUnwatched || uhd4K || hdr || year != null || genre != null

    val cleared: WallQuery
        get() = WallQuery(sort = sort, direction = direction, posterBadges = posterBadges)
}

@Immutable
data class WallItemKey(
    val mediaType: MediaType,
    val id: Long,
)

@Immutable
data class WallItem(
    val mediaType: MediaType,
    val id: Long,
    val title: String,
    val originalTitle: String? = null,
    val year: Int? = null,
    val overview: String? = null,
    val rating: Double? = null,
    val genres: List<String> = emptyList(),
    val addedAtEpochSec: Long = 0L,
    val watched: Boolean = false,
    val lastPlayedAtEpochSec: Long? = null,
    val available: Boolean = true,
    val indexLetter: String = "#",
    val poster: ImageRef? = null,
    val progressPercent: Int? = null,
    val seasonCount: Int? = null,
    val unwatchedEpisodes: Int? = null,
    val badges: List<QualityBadge> = emptyList(),
) {
    val key: WallItemKey get() = WallItemKey(mediaType, id)
}

@Immutable
data class WallPage(
    val items: List<WallItem>,
    val total: Int,
    val revision: Long,
)

@Immutable
sealed interface WallSectionLabel {
    data class Letter(val value: String) : WallSectionLabel
    data class Year(val value: Int?) : WallSectionLabel
    data class Month(val year: Int, val month: Int) : WallSectionLabel
    data class Rating(val value: Double?) : WallSectionLabel
}

@Immutable
data class WallSection(
    val label: WallSectionLabel,
    val startIndex: Int,
)

@Immutable
data class PlayAction(
    val kind: Kind,
    val fileId: Long,
    val startMs: Long,
    val available: Boolean,
) {
    enum class Kind { Play, Resume, Replay }
}

@Immutable
data class ContinueItem(
    val movie: Movie? = null,
    val show: Show? = null,
    val episode: Episode? = null,
    val file: LibraryFile? = null,
    val fileId: Long,
    val available: Boolean,
    val positionMs: Long,
    val durationMs: Long,
    val lastActivityAtEpochSec: Long,
    val poster: ImageRef? = null,
    val backdrop: ImageRef? = null,
    val logo: ImageRef? = null,
    val still: ImageRef? = null,
    val pauseFrame: ImageRef? = null,
    val action: PlayAction,
    val previousSeasonNumber: Int? = null,
    val previousEpisodeNumber: Int? = null,
) {
    val isNextEpisode: Boolean get() = episode != null && positionMs == 0L

    val key: WallItemKey
        get() = if (movie != null) {
            WallItemKey(MediaType.Movie, movie.id)
        } else {
            WallItemKey(MediaType.Show, show?.id ?: episode?.showId ?: 0L)
        }

    val title: String
        get() = movie?.title ?: show?.title ?: file?.locator?.substringAfterLast('/') ?: ""

    val originalTitle: String?
        get() = movie?.originalTitle ?: show?.originalTitle

    val remainingMs: Long
        get() = if (durationMs > positionMs) durationMs - positionMs else 0L

    val progressRatio: Float
        get() = if (durationMs > 0L) (positionMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f) else 0f
}

@Immutable
data class YearCount(val year: Int, val count: Int)
@Immutable
data class GenreCount(val genre: String, val count: Int)
@Immutable
data class OfflineSource(val sourceId: Long, val name: String, val affectedCount: Int)

@Immutable
data class ScanProgress(
    val sourceName: String,
    val recognized: Int,
    val scannedFiles: Int,
    val totalFiles: Int?,
)

@Immutable
data class UnrecognizedSummary(
    val sourceId: Long,
    val sourceName: String,
    val folder: String,
    val videoCount: Int,
)

@Immutable
data class LibraryOverview(
    val hasSources: Boolean,
    val allCount: Int = 0,
    val movieCount: Int = 0,
    val showCount: Int = 0,
    val animationCount: Int = 0,
    val years: List<YearCount> = emptyList(),
    val genres: List<GenreCount> = emptyList(),
    val offlineSources: List<OfflineSource> = emptyList(),
    val scan: ScanProgress? = null,
    val unrecognized: UnrecognizedSummary? = null,
) {
    val isBare: Boolean
        get() = hasSources && allCount == 0 && scan == null && unrecognized == null

    val sidebarCategories: List<WallCategory>
        get() = listOf(WallCategory.Movie, WallCategory.Show, WallCategory.Animation).filter { count(it) > 0 }

    fun count(category: WallCategory): Int = when (category) {
        WallCategory.All -> allCount
        WallCategory.Movie -> movieCount
        WallCategory.Show -> showCount
        WallCategory.Animation -> animationCount
    }
}

sealed interface LibraryUpdate {
    data class Changed(val revision: Long) : LibraryUpdate
    data class Scan(val progress: ScanProgress?) : LibraryUpdate
    data object Sources : LibraryUpdate
}

/** How the small line above the hero names the moment playback stopped. */
sealed interface StoppedWhen {
    data object Today : StoppedWhen
    data object LastNight : StoppedWhen
    data object Yesterday : StoppedWhen
    /** 1 = Sunday .. 7 = Saturday (matching Calendar.DAY_OF_WEEK). */
    data class Weekday(val dayOfWeek: Int) : StoppedWhen
    data class CalendarDate(val month: Int, val day: Int) : StoppedWhen

    companion object {
        fun of(stoppedEpochSec: Long, nowEpochSec: Long, calendar: Calendar = Calendar.getInstance()): StoppedWhen {
            val stopCal = (calendar.clone() as Calendar).apply { time = Date(stoppedEpochSec * 1000L) }
            val nowCal = (calendar.clone() as Calendar).apply { time = Date(nowEpochSec * 1000L) }
            val stopHour = stopCal.get(Calendar.HOUR_OF_DAY)
            val stopDow = stopCal.get(Calendar.DAY_OF_WEEK)
            val stopMonth = stopCal.get(Calendar.MONTH) + 1
            val stopDay = stopCal.get(Calendar.DAY_OF_MONTH)

            val stopMidnight = (stopCal.clone() as Calendar).apply {
                set(Calendar.HOUR_OF_DAY, 0)
                set(Calendar.MINUTE, 0)
                set(Calendar.SECOND, 0)
                set(Calendar.MILLISECOND, 0)
            }
            val nowMidnight = (nowCal.clone() as Calendar).apply {
                set(Calendar.HOUR_OF_DAY, 0)
                set(Calendar.MINUTE, 0)
                set(Calendar.SECOND, 0)
                set(Calendar.MILLISECOND, 0)
            }
            val days = ((nowMidnight.timeInMillis - stopMidnight.timeInMillis) / 86_400_000L).toInt()
            return when {
                days <= 0 -> Today
                days == 1 -> if (stopHour >= 18) LastNight else Yesterday
                days in 2..6 -> Weekday(stopDow)
                else -> CalendarDate(month = stopMonth, day = stopDay)
            }
        }
    }
}

/** Splits continue-watching items into the full-bleed hero and the horizontal row beneath it. */
data class ContinueSplit(
    val hero: ContinueItem?,
    val heroImage: ImageRef?,
    val others: List<ContinueItem>,
) {
    companion object {
        fun from(items: List<ContinueItem>): ContinueSplit {
            val first = items.firstOrNull()
            val image = first?.let { it.pauseFrame ?: it.still ?: it.backdrop }
            return if (first != null && image != null) {
                ContinueSplit(hero = first, heroImage = image, others = items.drop(1))
            } else {
                ContinueSplit(hero = null, heroImage = null, others = items)
            }
        }
    }
}

enum class WallDevice { Phone, Tablet }

/** Pure wall layout geometry matching iOS WallLayout. */
data class WallLayout(
    val columns: Int,
    val widthDp: Float,
    val spacingXDp: Float,
    val spacingYDp: Float,
    val captionHeightDp: Float = 0f,
) {
    val posterHeightDp: Float get() = widthDp * POSTER_RATIO
    val rowStrideDp: Float get() = posterHeightDp + captionHeightDp + spacingYDp

    fun rows(count: Int): Int = if (count <= 0) 0 else (count + columns - 1) / columns

    fun heightDp(count: Int): Float =
        if (count <= 0) 0f else rows(count) * rowStrideDp - spacingYDp

    companion object {
        const val POSTER_RATIO = 1.5f
        const val MIN_FREE_WIDTH_DP = 112f

        fun spacing(device: WallDevice): Pair<Float, Float> =
            if (device == WallDevice.Phone) 10f to 10f else 16f to 22f

        fun columns(device: WallDevice, contentWidthDp: Float, landscape: Boolean): Int {
            val gap = spacing(device).first
            return when {
                device == WallDevice.Phone && contentWidthDp < 560f -> 3
                device == WallDevice.Tablet && contentWidthDp >= 620f -> if (landscape) 6 else 5
                else -> max(3, floor(((contentWidthDp + gap) / (MIN_FREE_WIDTH_DP + gap)).toDouble()).toInt())
            }
        }

        fun create(
            device: WallDevice,
            contentWidthDp: Float,
            landscape: Boolean,
            captionHeightDp: Float = 0f,
        ): WallLayout {
            val (gx, gy) = spacing(device)
            val cols = columns(device, contentWidthDp, landscape)
            val width = max(1f, (contentWidthDp - gx * (cols - 1)) / cols)
            return WallLayout(cols, width, gx, gy, captionHeightDp)
        }
    }
}

object WallSectioning {
    fun sections(items: List<WallItem>, sort: WallSort, calendar: Calendar = Calendar.getInstance()): List<WallSection> {
        val result = mutableListOf<WallSection>()
        items.forEachIndexed { index, item ->
            val label = label(item, sort, calendar)
            if (result.lastOrNull()?.label != label) {
                result.add(WallSection(label, index))
            }
        }
        return result
    }

    fun label(item: WallItem, sort: WallSort, calendar: Calendar = Calendar.getInstance()): WallSectionLabel =
        when (sort) {
            WallSort.Title -> {
                val ch = item.indexLetter.uppercase().firstOrNull()
                if (ch != null && ch in 'A'..'Z') WallSectionLabel.Letter(ch.toString())
                else WallSectionLabel.Letter("#")
            }
            WallSort.Year -> WallSectionLabel.Year(item.year)
            WallSort.AddedAt -> {
                val cal = (calendar.clone() as Calendar).apply { time = Date(item.addedAtEpochSec * 1000L) }
                WallSectionLabel.Month(cal.get(Calendar.YEAR), cal.get(Calendar.MONTH) + 1)
            }
            WallSort.Rating -> WallSectionLabel.Rating(item.rating?.let { (it * 10.0).roundToInt() / 10.0 })
        }

    fun labelAt(index: Int, sections: List<WallSection>): WallSectionLabel? {
        if (sections.isEmpty()) return null
        var low = 0
        var high = sections.size
        while (low < high) {
            val mid = (low + high) / 2
            if (sections[mid].startIndex <= index) low = mid + 1 else high = mid
        }
        return if (low == 0) sections.first().label else sections[min(low - 1, sections.lastIndex)].label
    }
}
