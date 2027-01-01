package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import io.github.veloxmediastudio.velox.ui.format.formatClock
import io.github.veloxmediastudio.velox.ui.format.formatDuration
import io.github.veloxmediastudio.velox.ui.format.formatEpisodeLabel
import io.github.veloxmediastudio.velox.ui.format.formatEpisodeNumber
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.formatRemaining
import io.github.veloxmediastudio.velox.ui.format.formatSeasonLabel
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Test

class FormattersTest {
    private fun loadStrings(path: String): FormatStrings {
        val doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(File(path))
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

    private fun en() = loadStrings("src/main/res/values/strings.xml")
    private fun zh() = loadStrings("src/main/res/values-zh-rCN/strings.xml")

    @Test fun durationEnglish() {
        val s = en()
        assertEquals("1h 58m", formatDuration(7_080_000, s))
        assertEquals("2h", formatDuration(7_200_000, s))
        assertEquals("50 min", formatDuration(3_000_000, s))
        assertEquals("", formatDuration(null, s))
        assertEquals("", formatDuration(0, s))
    }

    @Test fun durationChinese() {
        val s = zh()
        assertEquals("1 小时 58 分", formatDuration(7_080_000, s))
        assertEquals("2 小时", formatDuration(7_200_000, s))
        assertEquals("50 分钟", formatDuration(3_000_000, s))
        assertEquals("", formatDuration(null, s))
    }

    @Test fun remainingBothLanguages() {
        val e = en()
        val z = zh()
        assertEquals("46 min left", formatRemaining(7_080_000L - 4_360_000L, e))
        assertEquals("还剩 46 分钟", formatRemaining(7_080_000L - 4_360_000L, z))
        assertEquals("45 sec left", formatRemaining(45_000, e))
        assertEquals("还剩 45 秒", formatRemaining(45_000, z))
        // One hour or more splits into hours and minutes; whole hours omit minutes.
        assertEquals("1h 21m left", formatRemaining(4_860_000, e))
        assertEquals("还剩 1 小时 21 分", formatRemaining(4_860_000, z))
        assertEquals("2h left", formatRemaining(7_200_000, e))
        assertEquals("还剩 2 小时", formatRemaining(7_200_000, z))
        assertEquals("1h left", formatRemaining(3_600_000, e))
        assertEquals("还剩 1 小时", formatRemaining(3_600_000, z))
        // Ceil to the next minute.
        assertEquals("2 min left", formatRemaining(60_001, e))
        assertEquals("还剩 2 分钟", formatRemaining(60_001, z))
        assertEquals("1 min left", formatRemaining(60_000, e))
        assertEquals("还剩 1 分钟", formatRemaining(60_000, z))
        assertEquals("1h 22m left", formatRemaining(4_860_001, e))
        assertEquals("还剩 1 小时 22 分", formatRemaining(4_860_001, z))
        assertEquals("59 sec left", formatRemaining(58_001, e))
        assertEquals("还剩 59 秒", formatRemaining(58_001, z))
    }

    @Test fun durationRoundsToMinutesWithMinimumOne() {
        val e = en()
        val z = zh()
        assertEquals("1 min", formatDuration(1, e))
        assertEquals("1 分钟", formatDuration(1, z))
        assertEquals("1 min", formatDuration(29_999, e))
        assertEquals("1 分钟", formatDuration(29_999, z))
        assertEquals("1 min", formatDuration(30_000, e))
        assertEquals("1 min", formatDuration(89_999, e))
        assertEquals("2 min", formatDuration(90_000, e))
        assertEquals("2 min", formatDuration(90_001, e))
        assertEquals("2 分钟", formatDuration(119_999, z))
    }

    @Test fun fileSizeBothLanguages() {
        val e = en()
        val z = zh()
        assertEquals("62.4 GB", formatFileSize(62_400_000_000, e))
        assertEquals("62.4 GB", formatFileSize(62_400_000_000, z))
        assertEquals("812 MB", formatFileSize(812_000_000, e))
        assertEquals("812 MB", formatFileSize(812_000_000, z))
        assertEquals("1.5 KB", formatFileSize(1_500, e))
        assertEquals("1 KB", formatFileSize(1_000, e))
        assertEquals("58 GB", formatFileSize(58_000_000_000, e))
        assertEquals("58 GB", formatFileSize(58_000_000_000, z))
        assertEquals("1.4 GB", formatFileSize(1_400_000_000, e))
        assertEquals("58.4 GB", formatFileSize(58_400_000_000, e))
        assertEquals("123.4 GB", formatFileSize(123_400_000_000, e))
        assertEquals("999 B", formatFileSize(999, e))
        assertEquals("1 MB", formatFileSize(1_000_000, e))
        assertEquals("812.5 MB", formatFileSize(812_500_000, e))
    }

    @Test fun episodeAndSeasonBothLanguages() {
        val e = en()
        val z = zh()
        assertEquals("Season 1, Episode 6", formatEpisodeLabel(1, 6, e))
        assertEquals("第 1 季第 6 集", formatEpisodeLabel(1, 6, z))
        assertEquals("Episode 4", formatEpisodeNumber(4, e))
        assertEquals("第 4 集", formatEpisodeNumber(4, z))
        assertEquals("Season 2", formatSeasonLabel(2, e))
        assertEquals("第 2 季", formatSeasonLabel(2, z))
        assertEquals("1:12:40", formatClock(4360))
        assertEquals("0:45", formatClock(45))
    }
}
