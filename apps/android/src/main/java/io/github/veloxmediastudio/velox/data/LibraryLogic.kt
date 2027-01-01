package io.github.veloxmediastudio.velox.data

import io.github.veloxmediastudio.velox.data.model.Credit
import io.github.veloxmediastudio.velox.data.model.EpisodeWithProgress
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.MovieVersion
import io.github.veloxmediastudio.velox.data.model.NextUp
import io.github.veloxmediastudio.velox.data.model.Person
import io.github.veloxmediastudio.velox.data.model.PlaybackProgress
import io.github.veloxmediastudio.velox.data.model.Season
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import io.github.veloxmediastudio.velox.ui.format.args
import io.github.veloxmediastudio.velox.ui.format.formatClock
import io.github.veloxmediastudio.velox.ui.format.specLabels

const val MIN_RESUME_MS = 60_000L
const val COMPLETED_RATIO = 0.90f

/** A position between 60 seconds and 90% counts as in progress even when watched is true. */
fun isInProgress(positionMs: Long?, durationMs: Long?): Boolean {
    if (positionMs == null || durationMs == null || durationMs <= 0) return false
    if (positionMs < MIN_RESUME_MS) return false
    return positionMs.toDouble() / durationMs.toDouble() < COMPLETED_RATIO.toDouble()
}

fun isEffectivelyWatched(progress: PlaybackProgress?): Boolean = progress?.effectivelyWatched == true

fun durationForVersion(detail: MovieDetail, version: MovieVersion): Long? =
    version.file.metadata.durationMs ?: detail.movie.runtimeMs

data class VersionPlayState(
    val resumeMs: Long,
    val inProgress: Boolean,
    val watched: Boolean,
    val showFromBeginning: Boolean,
    val playStartMs: Long,
)

fun versionPlayState(detail: MovieDetail, version: MovieVersion): VersionPlayState {
    val resume = (version.resumePositionMs ?: 0L).coerceAtLeast(0L)
    val duration = durationForVersion(detail, version)
    val inProgress = isInProgress(resume, duration)
    val watched = isEffectivelyWatched(detail.progress)
    return VersionPlayState(
        resumeMs = resume,
        inProgress = inProgress,
        watched = watched,
        showFromBeginning = inProgress,
        playStartMs = if (inProgress) resume else 0L,
    )
}

/** A version can play only when both the file and its source are available. */
fun isVersionPlayable(version: MovieVersion): Boolean = version.available && version.sourceAvailable

fun resolutionRank(width: Int?, height: Int?): Int {
    if (width == null || height == null || width <= 0 || height <= 0) return -1
    return when {
        width >= 3800 || height >= 2100 -> 4
        width >= 2500 || height >= 1400 -> 3
        width >= 1900 || height >= 1000 -> 2
        width >= 1200 || height >= 700 -> 1
        else -> 0
    }
}

fun hdrRank(hdr: HdrFormat?): Int = when (hdr) {
    HdrFormat.DolbyVision -> 4
    HdrFormat.Hdr10Plus -> 3
    HdrFormat.Hdr10 -> 2
    HdrFormat.Hlg -> 1
    HdrFormat.Sdr, null -> 0
}

private fun compareQuality(a: MovieVersion, b: MovieVersion): Int {
    val ma = a.file.metadata
    val mb = b.file.metadata
    val resolution = resolutionRank(ma.width, ma.height).compareTo(resolutionRank(mb.width, mb.height))
    if (resolution != 0) return resolution
    val hdr = hdrRank(ma.hdrFormat).compareTo(hdrRank(mb.hdrFormat))
    if (hdr != 0) return hdr
    val pixelsA = (ma.width ?: 0).toLong() * (ma.height ?: 0)
    val pixelsB = (mb.width ?: 0).toLong() * (mb.height ?: 0)
    return pixelsA.compareTo(pixelsB)
}

/** Index of the highest-quality playable version, or null when every version is offline. */
fun bestPlayableVersionIndex(versions: List<MovieVersion>): Int? {
    var best = -1
    for (index in versions.indices) {
        val candidate = versions[index]
        if (!isVersionPlayable(candidate)) continue
        if (best < 0 || compareQuality(candidate, versions[best]) > 0) best = index
    }
    return best.takeIf { it >= 0 }
}

/**
 * The version the user asked for (last played file when present, otherwise the
 * first version). Kept even while it is offline so reconnecting restores it.
 */
fun preferredVersionFileId(versions: List<MovieVersion>, progress: PlaybackProgress?): Long? {
    if (versions.isEmpty()) return null
    val lastFileId = progress?.fileId
    if (lastFileId != null && versions.any { it.file.id == lastFileId }) return lastFileId
    return versions.first().file.id
}

fun audioTracksForVersion(detail: MovieDetail, version: MovieVersion?): List<String> =
    version?.audioTracks?.takeIf { it.isNotEmpty() } ?: detail.audioTracks

fun subtitleTracksForVersion(detail: MovieDetail, version: MovieVersion?): List<String> =
    version?.subtitleTracks?.takeIf { it.isNotEmpty() } ?: detail.subtitleTracks

data class VersionSelection(
    val preferredIndex: Int,
    val effectiveIndex: Int,
    val autoSwitched: Boolean,
)

fun resolveVersionSelection(versions: List<MovieVersion>, preferredFileId: Long?): VersionSelection {
    if (versions.isEmpty()) return VersionSelection(-1, -1, false)
    val preferredIndex = versions.indexOfFirst { it.file.id == preferredFileId }.takeIf { it >= 0 } ?: 0
    if (isVersionPlayable(versions[preferredIndex])) {
        return VersionSelection(preferredIndex, preferredIndex, false)
    }
    val fallback = bestPlayableVersionIndex(versions) ?: 0
    return VersionSelection(preferredIndex, fallback, fallback != preferredIndex)
}

/** Default version: preferred if playable, otherwise the best playable one, otherwise the first. */
fun defaultVersionIndex(versions: List<MovieVersion>, progress: PlaybackProgress?): Int {
    if (versions.isEmpty()) return -1
    return resolveVersionSelection(versions, preferredVersionFileId(versions, progress)).effectiveIndex
}

enum class MainAction { Play, Resume, Replay, Reconnect }

data class MoviePresentation(
    val selection: VersionSelection,
    val preferredVersion: MovieVersion?,
    val effectiveVersion: MovieVersion?,
    val mainAction: MainAction,
    val buttonLabel: String,
    val enabled: Boolean,
    val inProgress: Boolean,
    val watched: Boolean,
    val showFromBeginning: Boolean,
    val offlineNotice: String?,
    val specLabels: List<String>,
)

fun moviePresentation(detail: MovieDetail, preferredFileId: Long?, fmt: FormatStrings): MoviePresentation {
    val versions = detail.versions
    val preferredId = preferredFileId ?: preferredVersionFileId(versions, detail.progress)
    val selection = resolveVersionSelection(versions, preferredId)
    val preferredVersion = versions.getOrNull(selection.preferredIndex)
    val effectiveVersion = versions.getOrNull(selection.effectiveIndex)
    val spec = effectiveVersion?.let { specLabels(it.file.metadata, fmt) } ?: emptyList()
    val playableIndex = bestPlayableVersionIndex(versions)
    val progressVersion = preferredVersion ?: effectiveVersion
    val playState = progressVersion?.let { versionPlayState(detail, it) }
    val watched = detail.progress?.let { it.watched || it.effectivelyWatched } == true
    if (playableIndex == null) {
        val source = versions
            .filter { !isVersionPlayable(it) }
            .map { it.sourceName }
            .filter { it.isNotBlank() }
            .distinct()
            .joinToString("、")
            .ifBlank { versions.firstOrNull()?.sourceName.orEmpty() }
        val progressPart = if (playState?.inProgress == true) {
            fmt.offlineNoticeMovieProgress.args(formatClock(playState.resumeMs / 1000))
        } else {
            fmt.offlineNoticePlay
        }
        val last = detail.sourceLastConnected
        val notice = if (last.isNullOrBlank()) {
            fmt.offlineNoticeSourceNoDate.args(source, progressPart)
        } else {
            fmt.offlineNoticeSource.args(source, last, progressPart)
        }
        return MoviePresentation(
            selection = selection,
            preferredVersion = preferredVersion,
            effectiveVersion = effectiveVersion,
            mainAction = MainAction.Reconnect,
            buttonLabel = fmt.reconnect,
            enabled = true,
            inProgress = false,
            watched = watched,
            showFromBeginning = false,
            offlineNotice = notice,
            specLabels = spec,
        )
    }
    val inProgress = playState?.inProgress == true
    val action = when {
        inProgress -> MainAction.Resume
        watched -> MainAction.Replay
        else -> MainAction.Play
    }
    val label = when (action) {
        MainAction.Resume -> fmt.continueFrom.args(formatClock((playState?.resumeMs ?: 0L) / 1000))
        MainAction.Replay -> fmt.replay
        else -> fmt.play
    }
    return MoviePresentation(
        selection = selection,
        preferredVersion = preferredVersion,
        effectiveVersion = effectiveVersion,
        mainAction = action,
        buttonLabel = label,
        enabled = effectiveVersion != null,
        inProgress = inProgress,
        watched = watched,
        showFromBeginning = inProgress,
        offlineNotice = null,
        specLabels = spec,
    )
}

data class SeriesPresentation(
    val allOffline: Boolean,
    val mainAction: MainAction,
    val buttonLabel: String,
    val offlineNotice: String?,
    val canMarkWatched: Boolean,
)

fun seriesPresentation(detail: ShowDetail, fmt: FormatStrings): SeriesPresentation {
    val flat = flatEpisodes(detail)
    val allOffline = flat.isNotEmpty() && flat.none { it.second.available }
    if (!allOffline) {
        return SeriesPresentation(
            allOffline = false,
            mainAction = MainAction.Play,
            buttonLabel = "",
            offlineNotice = null,
            canMarkWatched = true,
        )
    }
    val source = flat
        .mapNotNull { it.second.sourceName }
        .filter { it.isNotBlank() }
        .distinct()
        .joinToString("、")
    val inProgressEpisode = flat.firstOrNull { (_, item) ->
        val p = item.progress ?: return@firstOrNull false
        isInProgress(p.positionMs, p.durationMs)
    }?.second
    val progressPart = if (inProgressEpisode != null) {
        fmt.offlineNoticeSeriesProgress.args(inProgressEpisode.episode.episodeNumber)
    } else {
        fmt.offlineNoticePlay
    }
    val last = detail.sourceLastConnected
    val notice = if (last.isNullOrBlank()) {
        fmt.offlineNoticeSourceNoDate.args(source, progressPart)
    } else {
        fmt.offlineNoticeSource.args(source, last, progressPart)
    }
    return SeriesPresentation(
        allOffline = true,
        mainAction = MainAction.Reconnect,
        buttonLabel = fmt.reconnect,
        offlineNotice = notice,
        canMarkWatched = true,
    )
}

/** Only cast credits, one entry per person, preserving billing order. */
fun castPeople(people: List<Credit>): List<Person> {
    val result = LinkedHashMap<Long, Person>()
    for (credit in people.sortedBy { it.order }) {
        val role = credit.role.lowercase()
        val dept = credit.department?.lowercase()
        val isCast = role == "cast" || role == "actor" || role == "actress" ||
            dept == "acting" || dept == "cast"
        if (!isCast) continue
        result.putIfAbsent(credit.person.id, credit.person)
    }
    return result.values.toList()
}

/** Seasons that participate in nextUp: season 0 only when the show has nothing else. */
fun orderedSeasons(detail: ShowDetail): List<SeasonDetail> {
    val nonSpecial = detail.seasons.filter { it.season.seasonNumber != 0 }
    return if (nonSpecial.any { it.episodes.isNotEmpty() } || detail.seasons.none { it.episodes.isNotEmpty() }) {
        if (nonSpecial.isNotEmpty()) nonSpecial else detail.seasons
    } else {
        detail.seasons
    }
}

fun flatEpisodes(detail: ShowDetail): List<Pair<Season, EpisodeWithProgress>> =
    orderedSeasons(detail).flatMap { season ->
        season.episodes.map { season.season to it }
    }

fun computeNextUp(detail: ShowDetail): NextUp? {
    val flat = flatEpisodes(detail)
    if (flat.isEmpty()) return null

    val latestIndex = flat.indices
        .mapNotNull { index ->
            val progress = flat[index].second.progress ?: return@mapNotNull null
            val updated = progress.updatedAtEpochSec ?: return@mapNotNull null
            index to updated
        }
        .maxWithOrNull(compareBy<Pair<Int, Long>> { it.second }.thenBy { it.first })
        ?.first

    fun nextUpAt(index: Int, startMs: Long, inProgress: Boolean): NextUp {
        val (season, episode) = flat[index]
        val progress = episode.progress
        return NextUp(
            seasonId = season.id,
            episodeId = episode.episode.id,
            seasonNumber = season.seasonNumber,
            episodeNumber = episode.episode.episodeNumber,
            fileId = episode.fileId ?: episode.file?.id ?: progress?.fileId,
            startMs = startMs,
            inProgress = inProgress,
            available = episode.available,
        )
    }

    if (latestIndex != null) {
        val (_, latest) = flat[latestIndex]
        val progress = latest.progress!!
        if (isInProgress(progress.positionMs, progress.durationMs)) {
            return nextUpAt(latestIndex, progress.positionMs, inProgress = true)
        }
        val watched = progress.effectivelyWatched
        if (!watched) {
            return nextUpAt(latestIndex, 0L, inProgress = false)
        }
        val nextIndex = flat.indexOfFirst { !isEffectivelyWatched(it.second.progress) }
        return nextIndex.takeIf { it >= 0 }?.let { nextUpAt(it, 0L, inProgress = false) }
    }

    val firstUnwatched = flat.indexOfFirst { !isEffectivelyWatched(it.second.progress) }
    return firstUnwatched.takeIf { it >= 0 }?.let { nextUpAt(it, 0L, inProgress = false) }
}

fun recomputeNextUp(detail: ShowDetail): ShowDetail = detail.copy(nextUp = computeNextUp(detail))

fun libraryFileName(locator: String): String = locator.substringAfterLast('/')

fun libraryParentPath(locator: String): String {
    val parent = locator.substringBeforeLast('/', "")
    return parent.split('/').filter { it.isNotBlank() }.joinToString(" / ")
}
