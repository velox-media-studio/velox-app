package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.player.EqualizerPreset
import io.github.veloxmediastudio.velox.player.SendGate
import io.github.veloxmediastudio.velox.player.SoundChoice
import io.github.veloxmediastudio.velox.player.SoundRules
import io.github.veloxmediastudio.velox.player.SubtitleChoice
import io.github.veloxmediastudio.velox.player.SubtitleLift
import io.github.veloxmediastudio.velox.player.SubtitleRules
import io.github.veloxmediastudio.velox.player.SubtitleShade
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SoundAndSubtitleRulesTest {

    @Test
    fun soundBoostAndEqualizerSnapAndInterpolate() {
        assertEquals(100, SoundRules.boostAtShare(0f))
        assertEquals(150, SoundRules.boostAtShare(0.5f))
        assertEquals(200, SoundRules.boostAtShare(1f))

        // Near zero snaps to exact 0.0
        assertEquals(0.0, SoundRules.gainAtShare(0.5f), 0.001)
        assertEquals(0.0, SoundRules.gainAtShare(SoundRules.shareOfGain(0.5)), 0.001)
        assertEquals(12.0, SoundRules.gainAtShare(0f), 0.001)
        assertEquals(-12.0, SoundRules.gainAtShare(1f), 0.001)

        // Sweeping from band 1 (0 dB) to band 4 (6 dB) interpolates bands 2 and 3
        val swept = SoundRules.dragged(EqualizerPreset.Flat.gains, from = 1, toBand = 4, gain = 6.0)
        assertEquals(2.0, swept[2], 0.001)
        assertEquals(4.0, swept[3], 0.001)
        assertEquals(6.0, swept[4], 0.001)

        assertEquals(EqualizerPreset.Cinema, SoundRules.presetOf(EqualizerPreset.Cinema.gains))
        assertNull(SoundRules.presetOf(swept))
        assertEquals("31", SoundRules.shortName(31))
        assertEquals("16k", SoundRules.shortName(16000))
    }

    @Test
    fun sendGateThrottlesAt50MsAndCoversInFlight() {
        val gate = SendGate(intervalMs = 50L)
        assertEquals(SendGate.Answer.Send, gate.changed(1000L))
        assertEquals(SendGate.Answer.Wait(30L), gate.changed(1020L))
        assertEquals(SendGate.Answer.Covered, gate.changed(1035L))
        gate.due(1050L)
        assertEquals(SendGate.Answer.Send, gate.changed(1100L))
    }

    @Test
    fun soundAndSubtitleChoiceClampAndTrackDefaults() {
        assertTrue(SoundChoice().isDefault)
        assertFalse(SoundChoice(night = true).isDefault)
        val clampedSound = SoundChoice(boost = 999, equalizer = listOf(1.0)).checked
        assertEquals(200, clampedSound.boost)
        assertEquals(10, clampedSound.equalizer.size)

        val style = SubtitleChoice(position = 15, size = 125, outline = 3)
        assertEquals(1.65, style.playerOutline, 0.001)
        assertEquals(30u, style.toFfi(minLift = 30).lift)
        assertEquals(15u, style.toFfi(minLift = 5).lift)
    }

    @Test
    fun subtitleRulesDetectAssAndGraphicCodecs() {
        assertTrue(SubtitleRules.keepsOwnStyle("ass"))
        assertTrue(SubtitleRules.keepsOwnStyle("ssa"))
        assertTrue(SubtitleRules.keepsOwnStyle("hdmv_pgs_subtitle"))
        assertTrue(SubtitleRules.isGraphic("dvd_subtitle"))
        assertFalse(SubtitleRules.keepsOwnStyle("subrip"))
        assertFalse(SubtitleRules.keepsOwnStyle(null))
        assertEquals(60, SubtitleRules.sizeAtShare(0f))
        assertEquals(120, SubtitleRules.sizeAtShare(0.5f))
        assertEquals(180, SubtitleRules.sizeAtShare(1f))
    }

    @Test
    fun subtitleLiftAndShadeProtectSubtitlesAboveControls() {
        val lift = SubtitleLift.percent(
            windowHeight = 400f,
            pictureMaxY = 400f,
            pictureHeight = 400f,
            controlsHeight = 122f,
            scale = 1f,
            styled = false,
        )
        assertTrue(lift > 20f && lift < 40f)

        val shade = SubtitleShade.stops(height = 400f, foot = 122f, layout = SubtitleShade.Layout.Sideways)
        assertTrue(shade.size > SubtitleShade.plain(SubtitleShade.Layout.Sideways).size)
        // Locations must be strictly non-decreasing from 0 to 1
        for (i in 1 until shade.size) {
            assertTrue(shade[i].location >= shade[i - 1].location)
        }
        assertEquals(0f, shade.first().location, 0.001f)
        assertEquals(1f, shade.last().location, 0.001f)
    }
}
