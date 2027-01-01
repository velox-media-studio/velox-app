package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.player.PictureAspect
import io.github.veloxmediastudio.velox.player.PlayerDirection
import io.github.veloxmediastudio.velox.player.PlayerTurning
import io.github.veloxmediastudio.velox.player.UprightLayout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UprightPlayerTest {

    @Test
    fun playerTurningOpensUprightVideoUprightAndWideVideoRemembered() {
        assertEquals(PlayerDirection.Upright, PlayerTurning.opening(videoIsUpright = true, remembered = PlayerDirection.Sideways))
        assertEquals(PlayerDirection.Sideways, PlayerTurning.opening(videoIsUpright = false, remembered = null))
        assertEquals(PlayerDirection.Upright, PlayerTurning.opening(videoIsUpright = false, remembered = PlayerDirection.Upright))

        assertEquals(true, PlayerTurning.isUpright(1080, 1920, 0))
        assertEquals(false, PlayerTurning.isUpright(1920, 1080, 0))
        assertEquals(true, PlayerTurning.isUpright(1920, 1080, 90))
        assertNull(PlayerTurning.isUpright(0, 0, 0))
    }

    @Test
    fun playerTurningClearsWantedWhenPhoneMatchesAndHoldsWhenLocked() {
        val turning = PlayerTurning(videoIsUpright = false, remembered = null, device = PlayerDirection.Upright)
        assertEquals(PlayerTurning.Allowed.Only(PlayerDirection.Sideways), turning.allowed)

        turning.deviceTurned(PlayerDirection.Sideways)
        assertEquals(PlayerTurning.Allowed.Free, turning.allowed)

        val next = turning.press(shown = PlayerDirection.Sideways)
        assertEquals(PlayerDirection.Upright, next)
        assertEquals(PlayerTurning.Allowed.Only(PlayerDirection.Upright), turning.allowed)

        turning.locked = true
        assertEquals(PlayerTurning.Allowed.Held, turning.allowed)
    }

    @Test
    fun playerTurningEarlyPressSurvivesLateVideoShapeDetection() {
        val turning = PlayerTurning(videoIsUpright = null, remembered = null, device = PlayerDirection.Upright)
        turning.press(shown = PlayerDirection.Sideways)
        // Video turns out to be upright, but user already tapped Turn while shape was a guess
        assertNull(turning.videoShape(isUpright = true, remembered = PlayerDirection.Upright))
    }

    @Test
    fun sensorDegreesMapCleanlyWithDeadZones() {
        assertEquals(PlayerDirection.Upright, PlayerTurning.directionFromSensorDegrees(0))
        assertEquals(PlayerDirection.Upright, PlayerTurning.directionFromSensorDegrees(350))
        assertEquals(PlayerDirection.Sideways, PlayerTurning.directionFromSensorDegrees(90))
        assertEquals(PlayerDirection.Sideways, PlayerTurning.directionFromSensorDegrees(270))
        assertNull(PlayerTurning.directionFromSensorDegrees(-1))
        assertNull(PlayerTurning.directionFromSensorDegrees(180))
    }

    @Test
    fun uprightLayoutPhonePlacesSubtitleStripBelowWideVideoAndRaisesOnPanel() {
        val rest = UprightLayout.phone(
            width = 390f,
            height = 844f,
            safeTop = 44f,
            safeBottom = 34f,
            controlsHeight = 250f,
            aspect = 16f / 9f,
            fills = false,
            panelOpen = false,
        )
        assertTrue(rest.subtitlesBelow)
        assertFalse(rest.pictureOnTop)
        assertNull(rest.panelTop)
        assertEquals(rest.picture.height + UprightLayout.SUBTITLE_STRIP, rest.layer.height, 0.01f)

        val withPanel = UprightLayout.phone(
            width = 390f,
            height = 844f,
            safeTop = 44f,
            safeBottom = 34f,
            controlsHeight = 250f,
            aspect = 16f / 9f,
            fills = false,
            panelOpen = true,
        )
        assertFalse(withPanel.subtitlesBelow)
        assertTrue(withPanel.pictureOnTop)
        assertNotNull(withPanel.panelTop)
        assertTrue(withPanel.picture.height <= UprightLayout.PHONE_PANEL_PICTURE)
        assertEquals(44f, withPanel.picture.y, 0.01f)
    }

    @Test
    fun uprightLayoutPadAndSubtitleScaleMatchTargets() {
        val padPanel = UprightLayout.pad(
            width = 820f,
            height = 1180f,
            safeTop = 24f,
            aspect = 16f / 9f,
            fills = false,
            panelOpen = true,
        )
        assertFalse(padPanel.subtitlesBelow)
        assertNotNull(padPanel.panelTop)
        assertTrue(padPanel.picture.height <= UprightLayout.PAD_PANEL_PICTURE)

        val smallPicScale = UprightLayout.subtitleScale(pictureHeight = 220f, panelOpen = false)
        val panelPicScale = UprightLayout.subtitleScale(pictureHeight = 220f, panelOpen = true)
        assertTrue(smallPicScale in 50..400)
        assertTrue(panelPicScale < smallPicScale)

        val rotatedAspect = UprightLayout.effectiveAspect(1920, 1080, 90, PictureAspect.Auto)
        assertEquals(1080f / 1920f, rotatedAspect, 0.001f)
    }
}
