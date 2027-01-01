package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.data.model.PlayTarget
import io.github.veloxmediastudio.velox.player.PictureAspect
import io.github.veloxmediastudio.velox.player.PictureFit
import io.github.veloxmediastudio.velox.player.PictureGeneral
import io.github.veloxmediastudio.velox.player.PictureRules
import io.github.veloxmediastudio.velox.player.PictureShape
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PictureRulesTest {
    @Test fun fitCyclesInOrder() {
        assertEquals(PictureFit.Fill, PictureFit.Fit.next())
        assertEquals(PictureFit.Stretch, PictureFit.Fill.next())
        assertEquals(PictureFit.Fit, PictureFit.Stretch.next())
    }

    @Test fun colourSnapsNearZeroAndClamps() {
        assertEquals(0, PictureRules.snapColour(0))
        assertEquals(0, PictureRules.snapColour(2))
        assertEquals(0, PictureRules.snapColour(-2))
        assertEquals(3, PictureRules.snapColour(3))
        assertEquals(-3, PictureRules.snapColour(-3))
        assertEquals(50, PictureRules.snapColour(99))
        assertEquals(-50, PictureRules.snapColour(-99))
    }

    @Test fun colourResetClearsAllSliders() {
        val edited = PictureGeneral(brightness = 12, contrast = -8, saturation = 5, gamma = 4, hue = -10)
        assertTrue(edited.hasColourChanges)
        val reset = edited.resetColour()
        assertFalse(reset.hasColourChanges)
        assertEquals(0, reset.brightness)
        assertEquals(0, reset.hue)
    }

    @Test fun pinchGestureDetectsFillAndFitThresholds() {
        assertEquals(PictureFit.Fill, PictureRules.pinched(1.2f))
        assertEquals(PictureFit.Fit, PictureRules.pinched(0.8f))
        assertNull(PictureRules.pinched(1.0f))
        assertNull(PictureRules.pinched(1.10f))
        assertNull(PictureRules.pinched(0.90f))
    }

    @Test fun rotationWrapsClockwiseBy90() {
        var shape = PictureShape()
        assertTrue(shape.isDefault)
        shape = shape.rotatedClockwise()
        assertEquals(90, shape.normalizedRotation)
        assertFalse(shape.isDefault)
        shape = shape.rotatedClockwise().rotatedClockwise().rotatedClockwise()
        assertEquals(0, shape.normalizedRotation)
        assertTrue(shape.isDefault)
    }

    @Test fun shapeLruDropsDefaultsAndCapsEntries() {
        var list = emptyList<Pair<String, PictureShape>>()
        for (i in 1..5) {
            list = PictureRules.updateShapesLru(
                list,
                key = "movie:$i",
                shape = PictureShape(aspect = PictureAspect.Cinema, rotation = 0),
                maxEntries = 3,
            )
        }
        assertEquals(listOf("movie:3", "movie:4", "movie:5"), list.map { it.first })

        // Setting back to default removes the entry
        list = PictureRules.updateShapesLru(list, key = "movie:4", shape = PictureShape(), maxEntries = 3)
        assertEquals(listOf("movie:3", "movie:5"), list.map { it.first })
    }

    @Test fun shapeKeyGroupsEpisodesByShow() {
        val ep = PlayTarget.Episode(showId = 42L, episodeId = 101L, fileId = 500L, displayTitle = "Ep 1")
        val movie = PlayTarget.Movie(movieId = 7L, fileId = 8L, displayTitle = "Film")
        assertEquals("show:42", PictureRules.shapeKey(ep))
        assertEquals("movie:7", PictureRules.shapeKey(movie))
    }

    @Test fun cropBarsAndBlackBarsStatusRoundTrip() {
        val defaultPic = io.github.veloxmediastudio.velox.player.PictureSettings()
        assertFalse(defaultPic.general.cropBars)
        assertFalse(defaultPic.toFfi().cropBars)

        val cropped = defaultPic.copy(general = defaultPic.general.copy(cropBars = true))
        val roundTripped = io.github.veloxmediastudio.velox.player.PictureSettings.fromFfi(cropped.toFfi())
        assertTrue(roundTripped.general.cropBars)

        assertEquals(
            io.github.veloxmediastudio.velox.player.BlackBarsStatus.Finding,
            io.github.veloxmediastudio.velox.player.BlackBarsStatus.fromFfi(uniffi.velox_ffi.FfiBarsState.Finding),
        )
        assertEquals(
            io.github.veloxmediastudio.velox.player.BlackBarsStatus.NotFound,
            io.github.veloxmediastudio.velox.player.BlackBarsStatus.fromFfi(uniffi.velox_ffi.FfiBarsState.NotFound),
        )
    }
}
