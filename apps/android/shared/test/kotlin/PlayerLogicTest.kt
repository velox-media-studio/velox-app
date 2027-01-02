package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.player.PlayerChromeConditions
import io.github.veloxmediastudio.velox.player.PlayerGestureMachine
import io.github.veloxmediastudio.velox.player.PlayerLane
import io.github.veloxmediastudio.velox.player.PlayerOpenGate
import io.github.veloxmediastudio.velox.player.SoftwareDecodeRules
import io.github.veloxmediastudio.velox.player.SoftwareDecodeWatch
import io.github.veloxmediastudio.velox.player.PlayerTrackFormatter
import io.github.veloxmediastudio.velox.player.ScrubCoalescer
import io.github.veloxmediastudio.velox.player.SpeedScale
import io.github.veloxmediastudio.velox.player.SystemPauseRules
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PlayerLogicTest {
    private val enStrings: FormatStrings by lazy {
        val doc = javax.xml.parsers.DocumentBuilderFactory.newInstance().newDocumentBuilder()
            .parse(java.io.File("shared/res/values/strings.xml"))
        val map = mutableMapOf<String, String>()
        val nodes = doc.getElementsByTagName("string")
        for (i in 0 until nodes.length) {
            val el = nodes.item(i) as org.w3c.dom.Element
            map[el.getAttribute("name")] = el.textContent
        }
        fun get(name: String): String = map.getValue(name)
        FormatStrings(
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

    @Test fun speedScaleLogRoundtripAndHoldRate() {
        assertEquals(2.0, SpeedScale.holdRate(1.0), 0.001)
        assertEquals(3.0, SpeedScale.holdRate(2.0), 0.001)
        assertEquals(1.0, SpeedScale.sliderToRate(SpeedScale.rateToSlider(1.0)), 0.001)
        assertEquals(0.25, SpeedScale.sliderToRate(0f), 0.001)
        assertEquals(4.0, SpeedScale.sliderToRate(1f), 0.001)
        assertEquals("1", SpeedScale.formatRate(1.0))
        assertEquals("1.25", SpeedScale.formatRate(1.25))
        assertEquals("1.5", SpeedScale.formatRate(1.5))
    }

    @Test fun gestureMachineHandlesTapDoubleTapChainHoldSeekAndLock() {
        val m = PlayerGestureMachine()
        val ctxHidden = PlayerGestureMachine.Context(1000.0, 500.0, 600_000L, 100_000L, 1.0, controlsVisible = false, locked = false)
        val ctxVisible = ctxHidden.copy(controlsVisible = true)

        // Single tap when hidden immediately shows controls
        m.down(PlayerGestureMachine.Point(500.0, 250.0), 1.0, ctxHidden)
        assertEquals(listOf(PlayerGestureMachine.Action.ShowControls), m.up(PlayerGestureMachine.Point(500.0, 250.0), 1.05))

        // Double-tap center toggles play/pause
        m.down(PlayerGestureMachine.Point(500.0, 250.0), 2.0, ctxVisible)
        assertTrue(m.up(PlayerGestureMachine.Point(500.0, 250.0), 2.05).isEmpty())
        m.down(PlayerGestureMachine.Point(500.0, 250.0), 2.15, ctxVisible)
        assertEquals(listOf(PlayerGestureMachine.Action.TogglePlayPause), m.up(PlayerGestureMachine.Point(500.0, 250.0), 2.20))

        // Double-tap right skips +10s and chains to +20s
        m.down(PlayerGestureMachine.Point(850.0, 250.0), 3.0, ctxVisible)
        m.up(PlayerGestureMachine.Point(850.0, 250.0), 3.02)
        m.down(PlayerGestureMachine.Point(850.0, 250.0), 3.12, ctxVisible)
        assertEquals(listOf(PlayerGestureMachine.Action.Skip(10, 10)), m.up(PlayerGestureMachine.Point(850.0, 250.0), 3.15))
        m.down(PlayerGestureMachine.Point(850.0, 250.0), 3.40, ctxVisible)
        assertEquals(listOf(PlayerGestureMachine.Action.Skip(10, 20)), m.up(PlayerGestureMachine.Point(850.0, 250.0), 3.45))

        // Long press enters 2x and restores on lift
        m.down(PlayerGestureMachine.Point(500.0, 250.0), 5.0, ctxVisible)
        assertEquals(listOf(PlayerGestureMachine.Action.HoldBegan(2.0)), m.tick(5.50))
        assertEquals(listOf(PlayerGestureMachine.Action.HoldEnded(1.0)), m.up(PlayerGestureMachine.Point(500.0, 250.0), 6.0))

        // Horizontal drag scrubs
        m.down(PlayerGestureMachine.Point(400.0, 250.0), 7.0, ctxVisible)
        val moves = m.move(PlayerGestureMachine.Point(500.0, 252.0), 7.1)
        assertTrue(moves.any { it is PlayerGestureMachine.Action.SeekMoved && it.targetMs > 100_000L })
        val ended = m.up(PlayerGestureMachine.Point(500.0, 252.0), 7.2)
        assertTrue(ended.single() is PlayerGestureMachine.Action.SeekEnded)

        // Locked screen reveals unlock on tap
        val ctxLocked = ctxHidden.copy(locked = true)
        m.down(PlayerGestureMachine.Point(500.0, 250.0), 8.0, ctxLocked)
        assertEquals(listOf(PlayerGestureMachine.Action.RevealUnlock), m.up(PlayerGestureMachine.Point(500.0, 250.0), 8.05))
    }

    @Test fun aVideoBeyond4kWithoutAHardwareDecoderIsGivenUp() {
        assertTrue(SoftwareDecodeRules.tooLargeToPlay("no", 7680, 4320))
        assertFalse(SoftwareDecodeRules.tooLargeToPlay("mediacodec", 7680, 4320))
        assertFalse(SoftwareDecodeRules.tooLargeToPlay("mediacodec-copy", 7680, 4320))
        assertFalse(SoftwareDecodeRules.tooLargeToPlay(null, 7680, 4320))
        assertFalse(SoftwareDecodeRules.tooLargeToPlay("no", 4096, 2160))
        assertFalse(SoftwareDecodeRules.tooLargeToPlay("no", 2160, 3840))

        val watch = SoftwareDecodeWatch()
        assertFalse(watch.giveUp("no", 7680, 4320))
        assertFalse(watch.giveUp("mediacodec", 7680, 4320))
        assertFalse(watch.giveUp("no", 7680, 4320))
        assertTrue(watch.giveUp("no", 7680, 4320))
        watch.reset()
        assertFalse(watch.giveUp("no", 7680, 4320))
    }

    @Test fun seekPicturesDoNotOpenASecondSoftwareDecoderAboveFullHd() {
        assertFalse(SoftwareDecodeRules.allowsSeekPictures("no", 3840, 2160))
        assertTrue(SoftwareDecodeRules.allowsSeekPictures("no", 1920, 1080))
        assertTrue(SoftwareDecodeRules.allowsSeekPictures("mediacodec", 3840, 2160))
        assertTrue(SoftwareDecodeRules.allowsSeekPictures(null, 3840, 2160))
    }

    @Test fun aCloseThatNeverReturnsHoldsUpNeitherTheCallerNorTheNextOpen() {
        val abandoned = AtomicInteger()
        val threads = AtomicInteger()
        val never = CountDownLatch(1)
        val lane = PlayerLane("test", 200L, { abandoned.incrementAndGet() }, { threads.incrementAndGet() })
        val began = System.nanoTime()
        // A native call takes no notice of an interrupt.
        lane.close {
            while (never.count > 0) runCatching { never.await() }
        }
        val opened = CountDownLatch(1)
        lane.execute { opened.countDown() }
        assertTrue("close and open return at once", System.nanoTime() - began < 150_000_000L)
        assertFalse("a wait behind it is bounded", lane.runAndWait(20L) {})
        assertTrue("the next open still runs", opened.await(2, TimeUnit.SECONDS))
        assertEquals(1, abandoned.get())
        assertEquals(2, threads.get())
        never.countDown()
    }

    @Test fun aCloseThatReturnsKeepsItsThread() {
        val abandoned = AtomicInteger()
        val lane = PlayerLane("test", 100L, { abandoned.incrementAndGet() })
        lane.close {}
        Thread.sleep(250L)
        assertTrue(lane.runAndWait(1_000L) {})
        assertEquals(0, abandoned.get())
    }

    @Test fun scrubCoalescerAndOpenGateAndSystemPauseRules() {
        val scrub = ScrubCoalescer(intervalMs = 30L)
        scrub.begin(1000L)
        assertEquals(1500L, scrub.move(1500L, 100L))
        assertEquals(null, scrub.move(1800L, 110L))
        assertEquals(2000L, scrub.move(2000L, 135L))
        assertEquals(2200L, scrub.end(2200L))
        assertFalse(scrub.isScrubbing)

        val gate = PlayerOpenGate()
        gate.expect(5L)
        assertFalse(gate.accepts(4L))
        assertTrue(gate.accepts(5L))
        assertTrue(gate.accepts(6L))

        val pause = SystemPauseRules()
        assertTrue(pause.onBackground(currentlyPlaying = true))
        assertTrue(pause.onForeground())
        assertFalse(pause.onForeground())

        assertTrue(pause.onAudioBecomingNoisy(currentlyPlaying = true))
        assertFalse(pause.onAudioFocusGained()) // headphones unplugged must not auto-resume

        assertTrue(pause.onAudioFocusLost(transientLoss = true, currentlyPlaying = true))
        assertTrue(pause.onAudioFocusGained())
    }

    @Test fun trackFormatterAndChromeConditions() {
        val headline = PlayerTrackFormatter.headline(3840, 2160, HdrFormat.DolbyVision, atmos = true, strings = enStrings)
        assertEquals("4K Dolby Vision · Dolby Atmos", headline)

        val (audioName, audioDetail) = PlayerTrackFormatter.audioRow("en", "Director Commentary", "truehd", "Dolby Atmos", 8, enStrings)
        assertEquals("Director Commentary", audioName)
        assertTrue(audioDetail.contains("Dolby Atmos"))

        assertTrue(PlayerChromeConditions.canAutoHide(false, false, false, false, false, false, false))
        assertFalse(PlayerChromeConditions.canAutoHide(true, false, false, false, false, false, false))
        assertFalse(PlayerChromeConditions.canAutoHide(false, false, false, false, true, false, false))
    }
}
