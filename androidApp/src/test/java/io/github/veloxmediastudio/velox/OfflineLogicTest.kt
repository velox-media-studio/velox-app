package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.MainAction
import io.github.veloxmediastudio.velox.data.bestPlayableVersionIndex
import io.github.veloxmediastudio.velox.data.moviePresentation
import io.github.veloxmediastudio.velox.data.preferredVersionFileId
import io.github.veloxmediastudio.velox.data.resolveVersionSelection
import io.github.veloxmediastudio.velox.data.seriesPresentation
import io.github.veloxmediastudio.velox.data.model.Artwork
import io.github.veloxmediastudio.velox.data.model.Episode
import io.github.veloxmediastudio.velox.data.model.EpisodeWithProgress
import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.LibraryFile
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.MovieVersion
import io.github.veloxmediastudio.velox.data.model.PlaybackProgress
import io.github.veloxmediastudio.velox.data.model.Season
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.Show
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OfflineLogicTest {
    private fun zhStrings(): FormatStrings {
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File("src/main/res/values-zh-rCN/strings.xml"))
        val map = mutableMapOf<String, String>()
        val nodes = doc.getElementsByTagName("string")
        for (i in 0 until nodes.length) {
            val el = nodes.item(i) as org.w3c.dom.Element
            map[el.getAttribute("name")] = el.textContent
        }
        fun get(name: String): String = map.getValue(name)
        return FormatStrings(
            durationHoursMinutes = get("duration_hours_minutes"),
            durationHours = get("duration_hours"),
            durationMinutes = get("duration_minutes"),
            remainingMinutes = get("remaining_minutes"),
            remainingSeconds = get("remaining_seconds"),
            remainingHoursMinutes = get("remaining_hours_minutes"),
            remainingHours = get("remaining_hours"),
            fileSizeGb = get("file_size_gb"),
            fileSizeMb = get("file_size_mb"),
            fileSizeKb = get("file_size_kb"),
            fileSizeBytes = get("file_size_bytes"),
            episodeSeasonLabel = get("episode_season_label"),
            episodeShort = get("episode_short"),
            seasonLabel = get("season_label"),
            channelMono = get("channel_mono"),
            channelStereo = get("channel_stereo"),
            channelCount = get("channel_count"),
            specDolbyVision = get("spec_dolby_vision"),
            specAtmos = get("spec_atmos"),
            seasonSpecial = get("season_special"),
            reconnect = get("reconnect"),
            offlineVersionLabel = get("offline_version_label"),
            offlineCannotPlay = get("offline_cannot_play"),
            versionSourceDescriptionOffline = get("version_source_description_offline"),
            offlineNoticeSource = get("offline_notice_source"),
            offlineNoticeSourceNoDate = get("offline_notice_source_no_date"),
            offlineNoticeMovieProgress = get("offline_notice_movie_progress"),
            offlineNoticeSeriesProgress = get("offline_notice_series_progress"),
            offlineNoticePlay = get("offline_notice_play"),
            play = get("play"),
            replay = get("replay"),
            continueFrom = get("continue_from"),
        )
    }

    private val fmt get() = zhStrings()

    private fun version(
        id: Long,
        width: Int,
        height: Int,
        hdr: HdrFormat = HdrFormat.Sdr,
        available: Boolean = true,
        sourceAvailable: Boolean = available,
        source: String = "书房 Jellyfin",
        resume: Long? = null,
    ): MovieVersion = MovieVersion(
        file = LibraryFile(id, 1, "movies/file-$id.mkv", FileMetadata(
            sizeBytes = 10_000_000_000L, durationMs = 7_080_000L,
            width = width, height = height, hdrFormat = hdr,
            audioCodec = "ac3", audioChannels = 6,
        )),
        sourceName = source,
        sourceAvailable = sourceAvailable,
        available = available,
        resumePositionMs = resume,
    )

    private fun movieDetail(versions: List<MovieVersion>, progress: PlaybackProgress? = null) = MovieDetail(
        movie = Movie(1, "雾港", year = 2025, runtimeMs = 7_080_000L),
        versions = versions,
        people = emptyList(),
        progress = progress,
    )

    @Test fun offlinePreferredVersionAutoSwitchesToBestPlayableAndKeepsProgress() {
        val preferred = version(1, 3840, 2160, HdrFormat.DolbyVision, available = false,
            source = "老家 WebDAV", resume = 4_360_000L)
        val small = version(2, 1920, 1080, HdrFormat.Sdr, resume = 1_200_000L)
        val best = version(3, 3840, 2160, HdrFormat.Hdr10, resume = 600_000L)
        val versions = listOf(preferred, small, best)
        val detail = movieDetail(versions, PlaybackProgress(4_360_000L, 7_080_000L, false, fileId = 1))
        val preferredId = preferredVersionFileId(versions, detail.progress)
        assertEquals(1L, preferredId)
        val selection = resolveVersionSelection(versions, preferredId)
        assertTrue(selection.autoSwitched)
        assertEquals(0, selection.preferredIndex)
        assertEquals(2, selection.effectiveIndex)
        assertEquals(2, bestPlayableVersionIndex(versions))

        val presentation = moviePresentation(detail, preferredId, fmt)
        assertEquals(MainAction.Resume, presentation.mainAction)
        assertEquals("从 1:12:40 接着放", presentation.buttonLabel)
        assertTrue(presentation.inProgress)
        assertTrue(presentation.showFromBeginning)
        assertEquals(versions[2], presentation.effectiveVersion)
        assertEquals(listOf("4K", "HDR10", "5.1"), presentation.specLabels)
    }

    @Test fun reconnectReturnsToPreviouslySelectedVersion() {
        val offline = version(1, 3840, 2160, HdrFormat.DolbyVision, available = false,
            source = "老家 WebDAV", resume = 4_360_000L)
        val fallback = version(2, 1920, 1080, resume = 1_200_000L)
        val offlineList = listOf(offline, fallback)
        val offlineSelection = resolveVersionSelection(offlineList, offline.file.id)
        assertTrue(offlineSelection.autoSwitched)
        assertEquals(1, offlineSelection.effectiveIndex)

        val online = offline.copy(available = true, sourceAvailable = true)
        val onlineSelection = resolveVersionSelection(listOf(online, fallback), offline.file.id)
        assertFalse(onlineSelection.autoSwitched)
        assertEquals(0, onlineSelection.effectiveIndex)
        assertEquals(0, onlineSelection.preferredIndex)
        assertEquals("4K", moviePresentation(movieDetail(listOf(online, fallback), PlaybackProgress(4_360_000L, 7_080_000L, false, fileId = 1)), 1L, fmt).specLabels.first())
    }

    @Test fun wholeMovieOfflineShowsReconnectAndNotice() {
        val v1 = version(1, 3840, 2160, HdrFormat.DolbyVision, available = false, source = "老家 WebDAV", resume = 4_360_000L)
        val v2 = version(2, 1920, 1080, available = false, source = "老家 WebDAV", resume = 4_360_000L)
        val detail = movieDetail(listOf(v1, v2), PlaybackProgress(4_360_000L, 7_080_000L, false, fileId = 1))
            .copy(sourceLastConnected = "12 月 26 日")
        val p = moviePresentation(detail, 1L, fmt)
        assertEquals(MainAction.Reconnect, p.mainAction)
        assertEquals("重新连接", p.buttonLabel)
        assertFalse(p.showFromBeginning)
        assertEquals(
            "老家 WebDAV 离线，上次连上是 12 月 26 日。看到 1:12:40，连上就能接着放。",
            p.offlineNotice,
        )
    }

    @Test fun movieOfflineWithoutProgressUsesPlainNotice() {
        val v1 = version(1, 3840, 2160, available = false, source = "老家 WebDAV", resume = 0L)
        val detail = movieDetail(listOf(v1), null).copy(sourceLastConnected = "12 月 26 日")
        val p = moviePresentation(detail, 1L, fmt)
        assertEquals("老家 WebDAV 离线，上次连上是 12 月 26 日。连上就能放。", p.offlineNotice)
        val noDate = moviePresentation(detail.copy(sourceLastConnected = null), 1L, fmt)
        assertEquals("老家 WebDAV 离线。连上就能放。", noDate.offlineNotice)
    }

    @Test fun seriesOfflineShowsReconnectNoticeAndKeepsMarkWatched() {
        fun ep(number: Int, available: Boolean) = EpisodeWithProgress(
            Episode(number.toLong(), 9, 901, 1, number, "第 $number 集", runtimeMs = 3_000_000L),
            progress = if (number == 4) PlaybackProgress(1_620_000L, 3_000_000L, false, 104) else null,
            available = available,
            fileId = 100L + number,
            sourceName = "老家 WebDAV",
        )
        val show = ShowDetail(
            show = Show(9, "第七个信号"),
            seasons = listOf(SeasonDetail(Season(901, 9, 1), listOf(ep(1, false), ep(2, false), ep(3, false), ep(4, false)))),
            people = emptyList(),
            artwork = Artwork("art_signal", "art_signal"),
            nextUp = null,
            sourceLastConnected = "12 月 26 日",
        )
        val p = seriesPresentation(show, fmt)
        assertEquals(MainAction.Reconnect, p.mainAction)
        assertEquals("重新连接", p.buttonLabel)
        assertTrue(p.allOffline)
        assertTrue(p.canMarkWatched)
        assertEquals("老家 WebDAV 离线，上次连上是 12 月 26 日。看到第 4 集，连上就能接着放。", p.offlineNotice)

        val online = show.copy(seasons = show.seasons.map { s -> s.copy(episodes = s.episodes.map { it.copy(available = true) }) })
        assertFalse(seriesPresentation(online, fmt).allOffline)
    }

    @Test fun seriesNoticeWithoutProgress() {
        val ep = EpisodeWithProgress(
            Episode(1, 9, 901, 1, 1, "静默", runtimeMs = 3_000_000L),
            progress = null, available = false, fileId = 101, sourceName = "老家 WebDAV",
        )
        val show = ShowDetail(Show(9, "第七个信号"), listOf(SeasonDetail(Season(901, 9, 1), listOf(ep))), emptyList(),
            sourceLastConnected = "12 月 26 日")
        assertEquals("老家 WebDAV 离线，上次连上是 12 月 26 日。连上就能放。", seriesPresentation(show, fmt).offlineNotice)
    }
}
