package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import io.github.veloxmediastudio.velox.ui.format.channelLabel
import io.github.veloxmediastudio.velox.ui.format.hdrLabel
import io.github.veloxmediastudio.velox.ui.format.resolutionLabel
import io.github.veloxmediastudio.velox.ui.format.specLabels
import io.github.veloxmediastudio.velox.ui.format.titleFontSize
import io.github.veloxmediastudio.velox.ui.format.titleUnitCount
import io.github.veloxmediastudio.velox.ui.format.versionTitle
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SpecsTest {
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

    private val zh get() = zhStrings()

    @Test fun channelLabels() {
        val s = zh
        assertEquals("单声道", channelLabel(1, s))
        assertEquals("立体声", channelLabel(2, s))
        assertEquals("5.1", channelLabel(6, s))
        assertEquals("6.1", channelLabel(7, s))
        assertEquals("7.1", channelLabel(8, s))
        assertEquals("3 声道", channelLabel(3, s))
        assertNull(channelLabel(0, s))
        assertNull(channelLabel(null, s))
    }

    @Test fun resolutionLabels() {
        assertEquals("4K", resolutionLabel(3840, 1600))
        assertEquals("4K", resolutionLabel(3840, 2160))
        assertEquals("1440p", resolutionLabel(2560, 1440))
        assertEquals("1080p", resolutionLabel(1920, 800))
        assertEquals("720p", resolutionLabel(1280, 720))
        assertEquals("SD", resolutionLabel(640, 480))
        assertEquals("SD", resolutionLabel(1, 1))
        assertNull(resolutionLabel(null, 1080))
        assertNull(resolutionLabel(1920, null))
        assertNull(resolutionLabel(0, 0))
        // Exact thresholds and one pixel below, always based on either dimension.
        assertEquals("4K", resolutionLabel(3800, 100))
        assertEquals("1440p", resolutionLabel(3799, 100))
        assertEquals("4K", resolutionLabel(100, 2100))
        assertEquals("1440p", resolutionLabel(100, 2099))
        assertEquals("1440p", resolutionLabel(2500, 100))
        assertEquals("1080p", resolutionLabel(2499, 100))
        assertEquals("1440p", resolutionLabel(100, 1400))
        assertEquals("1080p", resolutionLabel(100, 1399))
        assertEquals("1080p", resolutionLabel(1900, 100))
        assertEquals("720p", resolutionLabel(1899, 100))
        assertEquals("1080p", resolutionLabel(100, 1000))
        assertEquals("720p", resolutionLabel(100, 999))
        assertEquals("720p", resolutionLabel(1200, 100))
        assertEquals("SD", resolutionLabel(1199, 100))
        assertEquals("720p", resolutionLabel(100, 700))
        assertEquals("SD", resolutionLabel(100, 699))
        assertEquals("SD", resolutionLabel(480, 480))
    }

    @Test fun hdrLabels() {
        val s = zh
        assertEquals("杜比视界", hdrLabel(HdrFormat.DolbyVision, s))
        assertEquals("HDR10", hdrLabel(HdrFormat.Hdr10, s))
        assertEquals("HDR10+", hdrLabel(HdrFormat.Hdr10Plus, s))
        assertEquals("HLG", hdrLabel(HdrFormat.Hlg, s))
        assertNull(hdrLabel(HdrFormat.Sdr, s))
        assertNull(hdrLabel(null, s))
    }

    @Test fun specLabelsTable() {
        val s = zh
        val metadata = FileMetadata(sizeBytes = 10, durationMs = 1000, width = 3840, height = 1600,
            videoCodec = "hevc", hdrFormat = HdrFormat.Hdr10Plus, audioCodec = "atmos", audioChannels = 8)
        assertEquals(listOf("4K", "HDR10+", "全景声"), specLabels(metadata, s))
        assertEquals("4K HDR10+", versionTitle(metadata, s))
        val hd = FileMetadata(sizeBytes = 10, durationMs = 1000, width = 2560, height = 1440,
            videoCodec = "hevc", hdrFormat = HdrFormat.Hlg, audioCodec = "ac3", audioChannels = 6)
        assertEquals(listOf("1440p", "HLG", "5.1"), specLabels(hd, s))
        assertEquals("1440p HLG", versionTitle(hd, s))
        val missing = FileMetadata(sizeBytes = 10, durationMs = 1000)
        assertEquals(emptyList<String>(), specLabels(missing, s))
        assertNull(versionTitle(missing, s))
        assertEquals("missing.mkv", versionTitle(missing, s, "missing.mkv"))
        assertEquals("4K HDR10+", versionTitle(metadata, s, "fallback.mkv"))
        val sdr = FileMetadata(width = 1920, height = 1080, hdrFormat = HdrFormat.Sdr, audioCodec = "ac3", audioChannels = 2)
        assertEquals(listOf("1080p", "立体声"), specLabels(sdr, s))
        assertEquals("1080p", versionTitle(sdr, s))
    }

    @Test fun titleSizeTable() {
        assertEquals(85, titleFontSize("雾港", true))
        assertEquals(95, titleFontSize("雾港", false))
        assertEquals(64, titleFontSize("雾港长夜", true))
        assertEquals(71, titleFontSize("雾港长夜", false))
        assertEquals(55, titleFontSize("雾港长夜航", true))
        assertEquals(62, titleFontSize("雾港长夜航", false))
        assertEquals(47, titleFontSize("一二三四五六", true))
        assertEquals(53, titleFontSize("一二三四五六", false))
        assertEquals(36, titleFontSize("一二三四五六七八九十十一", true))
        assertEquals(44, titleFontSize("一二三四五六七八九十十一", false))
        assertEquals(85, titleFontSize("FOG", true))
        assertEquals(64, titleFontSize("FOG H", true))
        assertEquals(2, titleUnitCount("FOG"))
        assertEquals(3, titleUnitCount("FOG H"))
    }
}
