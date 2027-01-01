package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.audioTracksForVersion
import io.github.veloxmediastudio.velox.data.castPeople
import io.github.veloxmediastudio.velox.data.subtitleTracksForVersion
import io.github.veloxmediastudio.velox.data.computeNextUp
import io.github.veloxmediastudio.velox.data.defaultVersionIndex
import io.github.veloxmediastudio.velox.data.isInProgress
import io.github.veloxmediastudio.velox.data.recomputeNextUp
import io.github.veloxmediastudio.velox.data.versionPlayState
import io.github.veloxmediastudio.velox.data.model.Credit
import io.github.veloxmediastudio.velox.data.model.Episode
import io.github.veloxmediastudio.velox.data.model.EpisodeWithProgress
import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.LibraryFile
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.MovieVersion
import io.github.veloxmediastudio.velox.data.model.Person
import io.github.veloxmediastudio.velox.data.model.PlaybackProgress
import io.github.veloxmediastudio.velox.data.model.Season
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.Show
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LibraryLogicTest {
    private val runtime = 3_000_000L

    private fun version(id: Long, height: Int, available: Boolean = true, resume: Long? = null, duration: Long? = runtime): MovieVersion =
        MovieVersion(
            file = LibraryFile(id, 1, "movies/file-$id.mkv", FileMetadata(
                sizeBytes = 1_000_000_000L, durationMs = duration, width = height * 16 / 9, height = height,
            )),
            sourceName = "source-$id",
            sourceAvailable = available,
            available = available,
            resumePositionMs = resume,
        )

    private fun movie(progress: PlaybackProgress?, versions: List<MovieVersion>) = MovieDetail(
        movie = Movie(1, "片", runtimeMs = runtime),
        versions = versions,
        people = emptyList(),
        progress = progress,
    )

    private fun episode(id: Long, number: Int, season: Int = 1, watched: Boolean? = null,
                        positionMs: Long = 0, updated: Long? = null, available: Boolean = true,
                        seasonId: Long = season.toLong() * 100): EpisodeWithProgress {
        val progress = watched?.let {
            val position = if (it && positionMs == 0L) runtime else positionMs
            PlaybackProgress(position, runtime, it, id + 100, updated)
        }
        return EpisodeWithProgress(
            episode = Episode(id, 50, seasonId, season, number, "E$number", runtimeMs = runtime),
            progress = progress,
            available = available,
            fileId = id + 100,
        )
    }

    private fun show(vararg seasons: SeasonDetail) = ShowDetail(
        show = Show(50, "剧"),
        seasons = seasons.toList(),
        people = emptyList(),
    )

    private fun season(number: Int, episodes: List<EpisodeWithProgress>) = SeasonDetail(
        Season(number.toLong() * 100, 50, number),
        episodes,
    )

    @Test fun inProgressThreshold() {
        assertFalse(isInProgress(59_999, runtime))
        assertTrue(isInProgress(60_000, runtime))
        assertTrue(isInProgress((runtime * 0.89).toLong(), runtime))
        assertFalse(isInProgress((runtime * 0.90).toLong(), runtime))
        assertFalse(isInProgress(null, runtime))
        assertFalse(isInProgress(60_000, null))
    }

    @Test fun defaultVersionSelection() {
        val v1 = version(1, 2160)
        val v2 = version(2, 1080)
        assertEquals(0, defaultVersionIndex(listOf(v1, v2), null))
        assertEquals(1, defaultVersionIndex(listOf(v1, v2), PlaybackProgress(1, 10, false, fileId = 2)))
        val offline2 = v2.copy(available = false, sourceAvailable = false)
        assertEquals(0, defaultVersionIndex(listOf(v1, offline2), PlaybackProgress(1, 10, false, fileId = 2)))
        val offline1 = v1.copy(available = false)
        assertEquals(0, defaultVersionIndex(listOf(offline1, offline2), PlaybackProgress(1, 10, false, fileId = 2)))
        assertEquals(1, defaultVersionIndex(listOf(offline1, v2), PlaybackProgress(1, 10, false, fileId = 2)))
        assertEquals(-1, defaultVersionIndex(emptyList(), null))
    }

    @Test fun versionPlayStateRewatchAndWatched() {
        val progressWatched = PlaybackProgress(runtime, runtime, watched = true)
        val detailWatched = movie(progressWatched, listOf(version(1, 2160, resume = 0)))
        val completed = versionPlayState(detailWatched, detailWatched.versions[0])
        assertTrue(completed.watched)
        assertFalse(completed.inProgress)
        assertFalse(completed.showFromBeginning)
        assertEquals(0L, completed.playStartMs)

        val rewatch = versionPlayState(detailWatched, version(1, 2160, resume = 900_000))
        assertTrue(rewatch.inProgress)
        assertTrue(rewatch.showFromBeginning)
        assertEquals(900_000L, rewatch.playStartMs)

        val unwatched = movie(null, listOf(version(1, 2160, resume = 0)))
        val fresh = versionPlayState(unwatched, unwatched.versions[0])
        assertFalse(fresh.watched)
        assertFalse(fresh.inProgress)
        assertFalse(fresh.showFromBeginning)
    }

    @Test fun tracksFollowSelectedVersionWithFallback() {
        val v4k = version(1, 2160).copy(audioTracks = listOf("国语 全景声 7.1"), subtitleTracks = listOf("简英双语"))
        val v1080 = version(2, 1080).copy(audioTracks = listOf("国语 5.1"), subtitleTracks = listOf("简体中文"))
        val detail = movie(null, listOf(v4k, v1080)).copy(
            audioTracks = listOf("旧音轨"), subtitleTracks = listOf("旧字幕"),
        )
        assertEquals(listOf("国语 全景声 7.1"), audioTracksForVersion(detail, v4k))
        assertEquals(listOf("国语 5.1"), audioTracksForVersion(detail, v1080))
        assertEquals(listOf("简体中文"), subtitleTracksForVersion(detail, v1080))
        val fallbackDetail = detail.copy(audioTracks = listOf("默认音轨"), subtitleTracks = listOf("默认字幕"))
        assertEquals(listOf("默认音轨"), audioTracksForVersion(fallbackDetail, version(3, 1080)))
        assertEquals(listOf("默认字幕"), subtitleTracksForVersion(fallbackDetail, version(3, 1080)))
    }

    @Test fun castOnlyActorsDeduplicated() {
        val people = listOf(
            Credit(Person(1, "导演"), role = "director", department = "Directing", order = 0),
            Credit(Person(2, "演员甲"), role = "cast", department = "Acting", order = 1),
            Credit(Person(2, "演员甲"), role = "cast", department = "Acting", order = 2),
            Credit(Person(1, "导演"), role = "cast", department = "Acting", order = 3),
            Credit(Person(3, "演员乙"), role = "actor", order = 4),
        )
        val actors = castPeople(people)
        assertEquals(listOf(2L, 1L, 3L), actors.map { it.id })
    }

    @Test fun nextUpAllBranches() {
        // Watching, not finished: resume the latest episode.
        val e1 = episode(1, 1, watched = true, updated = 10)
        val e2 = episode(2, 2, watched = false, positionMs = 1_800_000, updated = 20)
        val e3 = episode(3, 3, watched = null)
        val d1 = recomputeNextUp(show(season(1, listOf(e1, e2, e3))))
        assertEquals(2, d1.nextUp?.episodeNumber)
        assertTrue(d1.nextUp!!.inProgress)
        assertEquals(1_800_000L, d1.nextUp!!.startMs)

        // Watched but rewatched halfway still counts as in progress.
        val rewatch = episode(4, 2, watched = true, positionMs = 1_500_000, updated = 30)
        val dRewatch = recomputeNextUp(show(season(1, listOf(e1, rewatch, e3))))
        assertEquals(2, dRewatch.nextUp?.episodeNumber)
        assertTrue(dRewatch.nextUp!!.inProgress)
        assertEquals(1_500_000L, dRewatch.nextUp!!.startMs)

        // A record that is neither in progress nor watched starts that episode from zero.
        val reset = episode(5, 2, watched = false, positionMs = 0, updated = 40)
        val dReset = recomputeNextUp(show(season(1, listOf(e1, reset, e3))))
        assertEquals(2, dReset.nextUp?.episodeNumber)
        assertFalse(dReset.nextUp!!.inProgress)
        assertEquals(0L, dReset.nextUp!!.startMs)

        // Short position (<60s) is not in progress.
        val short = episode(6, 2, watched = false, positionMs = 30_000, updated = 41)
        val dShort = recomputeNextUp(show(season(1, listOf(e1, short, e3))))
        assertEquals(2, dShort.nextUp?.episodeNumber)
        assertFalse(dShort.nextUp!!.inProgress)
        assertEquals(0L, dShort.nextUp!!.startMs)

        // Watched episode advances to first unwatched across seasons.
        val s1e1 = episode(11, 1, season = 1, watched = true, updated = 10)
        val s2e1 = episode(12, 1, season = 2, watched = null, available = false, seasonId = 20)
        val dAcross = recomputeNextUp(show(season(1, listOf(s1e1)), season(2, listOf(s2e1))))
        assertEquals(2, dAcross.nextUp?.seasonNumber)
        assertEquals(1, dAcross.nextUp?.episodeNumber)
        assertFalse(dAcross.nextUp!!.available)
        assertEquals(112L, dAcross.nextUp!!.fileId)

        // All watched -> nextUp is empty.
        val allWatched = show(season(1, listOf(
            episode(21, 1, watched = true, updated = 1),
            episode(22, 2, watched = true, updated = 2),
        )))
        assertNull(recomputeNextUp(allWatched).nextUp)

        // Never watched -> first episode of season 1.
        val unseen = show(season(1, listOf(episode(31, 1), episode(32, 2))))
        assertEquals(1, computeNextUp(unseen)?.episodeNumber)

        // Season 0 specials are excluded when regular seasons exist.
        val special = episode(41, 1, season = 0, updated = null, seasonId = 0)
        val regular = episode(42, 1, season = 1, updated = null)
        val withSpecial = show(season(0, listOf(special)), season(1, listOf(regular)))
        assertEquals(1, computeNextUp(withSpecial)?.seasonNumber)
        assertEquals(42L, computeNextUp(withSpecial)?.episodeId)

        // Only specials -> specials participate.
        val onlySpecial = show(season(0, listOf(special)))
        assertEquals(0, computeNextUp(onlySpecial)?.seasonNumber)
        assertEquals(41L, computeNextUp(onlySpecial)?.episodeId)
    }

    @Test fun nextUpWithOnlyManuallyWatchedEpisodes() {
        val episodes = (1..6).map { n ->
            val watched = n <= 5
            episode(100L + n, n, watched = if (watched) true else null,
                updated = if (watched) 1000L + n else null)
        }
        val detail = recomputeNextUp(show(season(1, episodes)))
        assertEquals(6, detail.nextUp?.episodeNumber)
        assertFalse(detail.nextUp!!.inProgress)

        // Irregular manual watched still yields the first unwatched episode.
        val irregular = listOf(
            episode(201, 1, watched = null),
            episode(202, 2, watched = true, updated = 1002),
            episode(203, 3, watched = null),
        )
        val detailIrregular = recomputeNextUp(show(season(1, irregular)))
        assertEquals(1, detailIrregular.nextUp?.episodeNumber)

        // Manually watched markers without a playback timestamp.
        val noTimestamp = listOf(
            EpisodeWithProgress(Episode(301, 50, 100, 1, 1, "E1", runtimeMs = runtime),
                PlaybackProgress(runtime, runtime, true, 401, null), true, 401),
            EpisodeWithProgress(Episode(302, 50, 100, 1, 2, "E2"),
                PlaybackProgress(runtime, runtime, true, 402, null), true, 402),
            EpisodeWithProgress(Episode(303, 50, 100, 1, 3, "E3"), null, true, 403),
        )
        assertEquals(3, recomputeNextUp(show(season(1, noTimestamp))).nextUp?.episodeNumber)
    }
}
