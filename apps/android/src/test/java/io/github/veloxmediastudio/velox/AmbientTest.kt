package io.github.veloxmediastudio.velox

import io.github.veloxmediastudio.velox.ui.theme.RgbColor
import io.github.veloxmediastudio.velox.ui.theme.argbToRgb
import io.github.veloxmediastudio.velox.ui.theme.adjustedAmbientAlpha
import io.github.veloxmediastudio.velox.ui.theme.blendSrgb
import io.github.veloxmediastudio.velox.ui.theme.relativeLuminance
import io.github.veloxmediastudio.velox.ui.theme.saturateArgb
import io.github.veloxmediastudio.velox.ui.theme.SampleGrid
import io.github.veloxmediastudio.velox.ui.theme.adjustedAmbientAlphaForViewport
import io.github.veloxmediastudio.velox.ui.theme.centerCropPixels
import io.github.veloxmediastudio.velox.ui.theme.phoneStatusAverageLuminance
import io.github.veloxmediastudio.velox.ui.theme.phoneStatusWhiteIcons
import io.github.veloxmediastudio.velox.ui.theme.statusIconsWhiteForLuminance
import io.github.veloxmediastudio.velox.ui.theme.topScrimAlphaForGrid
import io.github.veloxmediastudio.velox.ui.theme.VeloxDarkColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxLightColors
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AmbientTest {
    private val darkBase = RgbColor(0x0A, 0x0A, 0x0C)
    private val lightBase = RgbColor(0xF5, 0xF3, 0xEF)
    private fun argb(r: Int, g: Int, b: Int) = (0xFF shl 24) or (r shl 16) or (g shl 8) or b

    @Test fun veryBrightImageInDarkThemeLowersOpacity() {
        val pixels = List(100) { argb(250, 248, 240) }
        val alpha = adjustedAmbientAlpha(pixels, darkBase, dark = true, maxAlpha = 0.5f)
        assertTrue("alpha should drop below cap, was $alpha", alpha < 0.5f)
        val lum = relativeLuminance(blendSrgb(darkBase, RgbColor(250, 248, 240), alpha))
        assertTrue("luminance $lum should stay <= 0.045", lum <= 0.045)
        assertEquals(0.5f, adjustedAmbientAlpha(List(100) { argb(4, 5, 8) }, darkBase, dark = true, maxAlpha = 0.5f), 0.0001f)
    }

    @Test fun veryDarkImageInLightThemeLowersOpacity() {
        val pixels = List(100) { argb(5, 5, 7) }
        val alpha = adjustedAmbientAlpha(pixels, lightBase, dark = false, maxAlpha = 0.3f)
        assertTrue("alpha should drop below cap, was $alpha", alpha < 0.3f)
        val lum = relativeLuminance(blendSrgb(lightBase, RgbColor(5, 5, 7), alpha))
        assertTrue("luminance $lum should stay >= 0.70", lum >= 0.70)
        assertEquals(0.3f, adjustedAmbientAlpha(List(100) { argb(250, 248, 240) }, lightBase, dark = false, maxAlpha = 0.3f), 0.0001f)
    }

    @Test fun centerCropUsesViewportSpecificPartOfTheImage() {
        // 10x10 image: bright side columns, dark center.
        val pixels = mutableListOf<Int>()
        for (y in 0 until 10) for (x in 0 until 10) {
            pixels += if (x < 2 || x > 7) argb(250, 248, 240) else argb(5, 5, 7)
        }
        val portraitCrop = centerCropPixels(pixels, 10, 10, 1f, 2f)
        val landscapeCrop = centerCropPixels(pixels, 10, 10, 2f, 1f)
        assertTrue(portraitCrop.isNotEmpty() && landscapeCrop.isNotEmpty())
        val portraitBright = portraitCrop.count { (it and 0xFF) > 128 }
        val landscapeBright = landscapeCrop.count { (it and 0xFF) > 128 }
        assertEquals(0, portraitBright)
        assertTrue(landscapeBright > 0)
        // Portrait crop only sees the dark center, wide crop includes bright sides.
        val portraitAlpha = adjustedAmbientAlphaForViewport(pixels, 10, 10, 1f, 2f, darkBase, dark = true, maxAlpha = 0.5f)
        val wideAlpha = adjustedAmbientAlphaForViewport(pixels, 10, 10, 2f, 1f, darkBase, dark = true, maxAlpha = 0.5f)
        assertEquals(0.5f, portraitAlpha, 0.001f)
        assertTrue("wide crop should lower alpha, was $wideAlpha", wideAlpha < portraitAlpha)
        val blended = blendSrgb(darkBase, RgbColor(250, 248, 240), wideAlpha)
        assertTrue(relativeLuminance(blended) <= 0.045)
        // Light theme: wide dark crop needs lower alpha than portrait dark crop too, bounded by 0.3.
        val lightWide = adjustedAmbientAlphaForViewport(pixels, 10, 10, 10f, 1f, lightBase, dark = false, maxAlpha = 0.3f)
        assertTrue(lightWide <= 0.3f)
    }

    @Test fun topScrimIsJustEnoughForThreeToOneAndCappedAtPointSix() {
        val dark = SampleGrid(1, 1, listOf(RgbColor(20, 20, 22)))
        assertEquals(0f, topScrimAlphaForGrid(dark, 1f), 0.001f)
        val bright = SampleGrid(1, 1, listOf(RgbColor(250, 248, 240)))
        val alpha = topScrimAlphaForGrid(bright, 1f)
        assertTrue(alpha > 0f && alpha <= 0.6f)
        val lum = relativeLuminance(blendSrgb(RgbColor(250, 248, 240), RgbColor(0, 0, 0), alpha))
        assertTrue("white icons need 3:1, lum=$lum", lum <= (1.05 / 3.0) - 0.05 + 0.001)
        val capped = topScrimAlphaForGrid(bright, 1f, maxAlpha = 0.05f)
        assertEquals(0.05f, capped, 0.0001f)
    }

    @Test fun phoneStatusUsesFiftyFourStripAverageAndRecomputesOnScroll() {
        assertTrue(statusIconsWhiteForLuminance(0.05))
        assertTrue(!statusIconsWhiteForLuminance(0.5))
        // Split image: dark top half, bright bottom half.
        val w = 4; val h = 20
        val pixels = List(w * h) { index ->
            val y = index / w
            if (y < 10) argb(8, 8, 10) else argb(250, 248, 240)
        }
        val grid = SampleGrid(w, h, pixels.map { argbToRgb(it) })
        val dark = VeloxDarkColors
        // Top strip is dark -> white icons.
        assertTrue(phoneStatusWhiteIcons(grid, dark, hasBackdrop = true, scrollPx = 0f,
            heroHeightPx = 400f, stripHeightPx = 54f, scrimVisible = false))
        // Scroll so the hero top of the 54 strip lands in the bright bottom half.
        assertTrue(!phoneStatusWhiteIcons(grid, dark, hasBackdrop = true, scrollPx = 300f,
            heroHeightPx = 400f, stripHeightPx = 54f, scrimVisible = false))
        // With the scrolled scrim visible the strip is the solid page background.
        assertTrue(phoneStatusWhiteIcons(grid, dark, hasBackdrop = true, scrollPx = 300f,
            heroHeightPx = 400f, stripHeightPx = 54f, scrimVisible = true))
        assertTrue(!phoneStatusWhiteIcons(grid, VeloxLightColors, hasBackdrop = true, scrollPx = 300f,
            heroHeightPx = 400f, stripHeightPx = 54f, scrimVisible = true))
        // The average luminance is in (0,1) and changes on scroll.
        val atTop = phoneStatusAverageLuminance(grid, dark, hasBackdrop = true, scrollPx = 0f,
            heroHeightPx = 400f, stripHeightPx = 54f, scrimVisible = false)
        val scrolled = phoneStatusAverageLuminance(grid, dark, hasBackdrop = true, scrollPx = 300f,
            heroHeightPx = 400f, stripHeightPx = 54f, scrimVisible = false)
        assertTrue(atTop < scrolled)
    }

    @Test fun ambientAlphaAlsoHoldsForSaturatedRenderedPixels() {
        val raw = List(100) { argb(220, 40, 40) }
        val saturated = raw.map { saturateArgb(it, 1.7f) }
        val alpha = adjustedAmbientAlpha(saturated, darkBase, dark = true, maxAlpha = 0.5f)
        val lum = relativeLuminance(blendSrgb(darkBase, RgbColor(saturated[0] shr 16 and 0xFF, saturated[0] shr 8 and 0xFF, saturated[0] and 0xFF), alpha))
        assertTrue("saturated blend luminance $lum", lum <= 0.045)
    }

    @Test fun statusBarIconColorThresholdsAndScrim() {
        assertTrue(io.github.veloxmediastudio.velox.ui.theme.preferDarkStatusIcons(RgbColor(230, 230, 230)))
        assertTrue(!io.github.veloxmediastudio.velox.ui.theme.preferDarkStatusIcons(RgbColor(15, 18, 22)))
        assertEquals(0f, io.github.veloxmediastudio.velox.ui.theme.whiteIconScrimAlpha(RgbColor(20, 20, 20)), 0.0001f)
        val bright = RgbColor(250, 248, 240)
        val alpha = io.github.veloxmediastudio.velox.ui.theme.whiteIconScrimAlpha(bright)
        assertTrue(alpha > 0f && alpha <= 0.6f)
        val scrimmed = blendSrgb(bright, RgbColor(0, 0, 0), alpha)
        assertTrue(relativeLuminance(scrimmed) <= (1.05 / 3.0) - 0.05 + 0.002)
        assertEquals(0.1f, io.github.veloxmediastudio.velox.ui.theme.whiteIconScrimAlpha(RgbColor(255, 255, 255), maxAlpha = 0.1f), 0.0001f)
    }
}
