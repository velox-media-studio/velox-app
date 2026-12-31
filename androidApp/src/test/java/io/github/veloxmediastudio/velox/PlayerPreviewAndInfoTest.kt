package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.QualityOutput
import io.github.veloxmediastudio.velox.player.PlayerBitrateHistory
import io.github.veloxmediastudio.velox.player.PlayerDetailsSnapshot
import io.github.veloxmediastudio.velox.player.PlayerSpeedMeter
import io.github.veloxmediastudio.velox.player.PreviewPolicyRules
import io.github.veloxmediastudio.velox.player.ScrubDrag
import io.github.veloxmediastudio.velox.player.ScrubSpeed
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PlayerPreviewAndInfoTest {
    @Test fun scrubDragSnapsWithin8DpAndSeeksWhenMoved() {
        val drag = ScrubDrag()
        drag.begin(x = 500f, y = 200f, startMs = 60_000L, durationMs = 120_000L, barWidthPx = 1000f)
        // Small move within 8dp (density = 2f => 16px)
        assertEquals(60_000L, drag.move(x = 510f, y = 200f, density = 2f))
        assertTrue(drag.snappedToOrigin)
        assertNull(drag.finish())

        // Drag right by 250px on 1000px bar = +30s
        drag.begin(x = 500f, y = 200f, startMs = 60_000L, durationMs = 120_000L, barWidthPx = 1000f)
        val moved = drag.move(x = 750f, y = 200f, density = 2f)
        assertFalse(drag.snappedToOrigin)
        assertEquals(90_000L, moved)
        assertEquals(90_000L, drag.finish())
    }

    @Test fun scrubDragVerticalLiftSlowsSpeedWithoutJumping() {
        val drag = ScrubDrag()
        drag.begin(x = 500f, y = 400f, startMs = 60_000L, durationMs = 100_000L, barWidthPx = 1000f)
        // Lift finger 130dp (density = 2 => 260px up) => Quarter speed (1/4)
        val first = drag.move(x = 600f, y = 140f, density = 2f)
        assertEquals(ScrubSpeed.Quarter, drag.speed)
        // 100px / 1000px * 100_000ms / 4 = 2_500ms
        assertEquals(62_500L, first)

        // Move slightly down inside 6dp hysteresis band (117dp) -> stays Quarter
        drag.move(x = 600f, y = 166f, density = 2f)
        assertEquals(ScrubSpeed.Quarter, drag.speed)
    }

    @Test fun previewPolicyDisablesPrefetchOnMeteredLowPowerOrHot() {
        assertTrue(PreviewPolicyRules.shouldFetchAhead(isLocal = false, isMetered = false, isPowerSave = false, isHot = false))
        assertFalse(PreviewPolicyRules.shouldFetchAhead(isLocal = false, isMetered = true, isPowerSave = false, isHot = false))
        assertTrue(PreviewPolicyRules.shouldFetchAhead(isLocal = true, isMetered = true, isPowerSave = false, isHot = false))
        assertFalse(PreviewPolicyRules.shouldFetchAhead(isLocal = true, isMetered = false, isPowerSave = true, isHot = false))
        assertFalse(PreviewPolicyRules.shouldFetchAhead(isLocal = true, isMetered = false, isPowerSave = false, isHot = true))
    }

    @Test fun speedMeterCalculatesRollingThroughputAndFormats() {
        val meter = PlayerSpeedMeter(windowMs = 3_000L)
        assertNull(meter.record(0L, 0L))
        assertNull(meter.record(100L, 100_000L)) // < 300ms window
        val bps = meter.record(1_000L, 1_500_000L)
        assertEquals(1_500_000L, bps)
        assertEquals("1.5 MB/s", PlayerSpeedMeter.formatSpeed(bps!!))
        assertEquals("320 KB/s", PlayerSpeedMeter.formatSpeed(320_000L))
    }

    @Test fun bitrateHistoryCapsAtSixtySamples() {
        val history = PlayerBitrateHistory(maxSamples = 4)
        history.add(1_000_000L)
        history.add(2_000_000L)
        history.add(3_000_000L)
        history.add(4_000_000L)
        val list = history.add(5_000_000L)
        assertEquals(listOf(2_000_000L, 3_000_000L, 4_000_000L, 5_000_000L), list)
    }

    @Test fun detailsSnapshotComputesHdrOutputAndStereoDownmix() {
        val hdrDetails = PlayerDetailsSnapshot(
            videoHdr = HdrFormat.DolbyVision,
            outputIsHdr = true,
            audioChannels = 6,
            outputAudioChannels = 2,
        )
        assertEquals(QualityOutput.Hdr, hdrDetails.effectiveQualityOutput(screenShowsHdr = true, hdrPassthrough = true))
        assertEquals(QualityOutput.Sdr, hdrDetails.effectiveQualityOutput(screenShowsHdr = false, hdrPassthrough = true))
        assertEquals(QualityOutput.Sdr, hdrDetails.effectiveQualityOutput(screenShowsHdr = true, hdrPassthrough = false))
        assertTrue(hdrDetails.isPlayedAsStereo)

        assertEquals("14.2 Mbps", PlayerDetailsSnapshot.formatBitrate(14_200_000L))
        assertEquals("820 kbps", PlayerDetailsSnapshot.formatBitrate(820_000L))
        assertEquals("24", PlayerDetailsSnapshot.formatFps(24.0))
        assertEquals("23.976", PlayerDetailsSnapshot.formatFps(23.976))
    }
}
