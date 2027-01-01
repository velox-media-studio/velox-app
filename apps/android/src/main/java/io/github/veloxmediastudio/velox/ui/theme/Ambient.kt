package io.github.veloxmediastudio.velox.ui.theme

import kotlin.math.ceil
import kotlin.math.floor

data class RgbColor(val r: Int, val g: Int, val b: Int)

private fun linearize(channel: Int): Double {
    val c = channel.coerceIn(0, 255) / 255.0
    return if (c <= 0.04045) c / 12.92 else Math.pow((c + 0.055) / 1.055, 2.4)
}

fun relativeLuminance(r: Int, g: Int, b: Int): Double =
    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)

fun relativeLuminance(rgb: RgbColor): Double = relativeLuminance(rgb.r, rgb.g, rgb.b)

fun blendSrgb(base: RgbColor, overlay: RgbColor, alpha: Float): RgbColor {
    val a = alpha.coerceIn(0f, 1f)
    fun mix(b: Int, o: Int): Int = (b * (1f - a) + o * a).toInt().coerceIn(0, 255)
    return RgbColor(mix(base.r, overlay.r), mix(base.g, overlay.g), mix(base.b, overlay.b))
}

fun argbToRgb(argb: Int): RgbColor = RgbColor((argb shr 16) and 0xFF, (argb shr 8) and 0xFF, argb and 0xFF)

/** Approximate the saturation ColorMatrix applied to the ambient image. */
fun saturateArgb(argb: Int, factor: Float): Int {
    val rgb = argbToRgb(argb)
    val lum = 0.2126 * rgb.r + 0.7152 * rgb.g + 0.0722 * rgb.b
    fun channel(c: Int): Int = (lum + (c - lum) * factor).toInt().coerceIn(0, 255)
    return (0xFF shl 24) or (channel(rgb.r) shl 16) or (channel(rgb.g) shl 8) or channel(rgb.b)
}

/** Representative color from the brightest 5% (dark theme) or darkest 5% (light theme) pixels. */
fun ambientQuantileColor(pixels: List<Int>, dark: Boolean): RgbColor? {
    if (pixels.isEmpty()) return null
    val sorted = pixels.map { argbToRgb(it) }.sortedBy { relativeLuminance(it) }
    val take = maxOf(1, ceil(sorted.size * 0.05).toInt())
    val chosen = if (dark) sorted.takeLast(take) else sorted.take(take)
    val r = chosen.sumOf { it.r } / chosen.size
    val g = chosen.sumOf { it.g } / chosen.size
    val b = chosen.sumOf { it.b } / chosen.size
    return RgbColor(r, g, b)
}

/**
 * Highest opacity (capped at [maxAlpha]) whose composite over [base] stays within the
 * readability luminance limit: <= 0.045 in dark mode, >= 0.70 in light mode.
 */
fun adjustedAmbientAlpha(pixels: List<Int>, base: RgbColor, dark: Boolean, maxAlpha: Float): Float {
    val representative = ambientQuantileColor(pixels, dark) ?: return maxAlpha
    fun ok(alpha: Float): Boolean {
        val blended = blendSrgb(base, representative, alpha)
        val lum = relativeLuminance(blended)
        return if (dark) lum <= 0.045 else lum >= 0.70
    }
    if (ok(maxAlpha)) return maxAlpha
    var lo = 0f
    var hi = maxAlpha
    repeat(24) {
        val mid = (lo + hi) / 2f
        if (ok(mid)) lo = mid else hi = mid
    }
    return floor(lo * 1000f) / 1000f
}

data class SampleGrid(val width: Int, val height: Int, val pixels: List<RgbColor>)

fun sampleGridAverageBand(grid: SampleGrid, topFraction: Float, bottomFraction: Float): RgbColor? {
    if (grid.width <= 0 || grid.height <= 0 || grid.pixels.size < grid.width * grid.height) return null
    val top = (topFraction.coerceIn(0f, 1f) * grid.height).toInt().coerceIn(0, grid.height - 1)
    val bottom = (bottomFraction.coerceIn(0f, 1f) * grid.height).toInt().coerceIn(top + 1, grid.height)
    var r = 0L; var g = 0L; var b = 0L; var count = 0
    for (y in top until bottom) {
        for (x in 0 until grid.width) {
            val p = grid.pixels[y * grid.width + x]
            r += p.r; g += p.g; b += p.b; count++
        }
    }
    if (count == 0) return null
    return RgbColor((r / count).toInt(), (g / count).toInt(), (b / count).toInt())
}

fun contrastRatio(l1: Double, l2: Double): Double {
    val hi = maxOf(l1, l2)
    val lo = minOf(l1, l2)
    return (hi + 0.05) / (lo + 0.05)
}

/** True when dark status-bar text has at least as much contrast as white text. */
fun preferDarkStatusIcons(background: RgbColor): Boolean {
    val lum = relativeLuminance(background)
    return contrastRatio(lum, 0.0) >= contrastRatio(lum, 1.0)
}

/** Minimum black scrim opacity (capped at maxAlpha) for white icons to reach 3:1 contrast. */
fun whiteIconScrimAlpha(color: RgbColor, maxAlpha: Float = 0.6f): Float {
    val maxBgLum = (1.05 / 3.0) - 0.05
    if (relativeLuminance(color) <= maxBgLum) return 0f
    val black = RgbColor(0, 0, 0)
    fun ok(alpha: Float) = relativeLuminance(blendSrgb(color, black, alpha)) <= maxBgLum
    if (!ok(maxAlpha)) return maxAlpha
    var lo = 0f; var hi = maxAlpha
    repeat(20) {
        val mid = (lo + hi) / 2f
        if (ok(mid)) hi = mid else lo = mid
    }
    return ((hi * 1000f) + 0.999f).toInt() / 1000f
}

/** Keep only the pixels inside a center-cropped viewport (ContentScale.Crop geometry). */
fun centerCropPixels(
    pixels: List<Int>,
    sourceWidth: Int,
    sourceHeight: Int,
    viewportWidth: Float,
    viewportHeight: Float,
): List<Int> {
    if (sourceWidth <= 0 || sourceHeight <= 0 || viewportWidth <= 0f || viewportHeight <= 0f) return pixels
    if (pixels.size < sourceWidth * sourceHeight) return pixels
    val sourceAspect = sourceWidth.toFloat() / sourceHeight
    val viewAspect = viewportWidth / viewportHeight
    val cropW: Float
    val cropH: Float
    if (sourceAspect > viewAspect) {
        cropH = sourceHeight.toFloat()
        cropW = cropH * viewAspect
    } else {
        cropW = sourceWidth.toFloat()
        cropH = cropW / viewAspect
    }
    val startX = (sourceWidth - cropW) / 2f
    val startY = (sourceHeight - cropH) / 2f
    val endX = startX + cropW
    val endY = startY + cropH
    val result = ArrayList<Int>()
    for (y in 0 until sourceHeight) {
        val cy = y + 0.5f
        if (cy < startY || cy >= endY) continue
        for (x in 0 until sourceWidth) {
            val cx = x + 0.5f
            if (cx >= startX && cx < endX) result += pixels[y * sourceWidth + x]
        }
    }
    return result.ifEmpty { pixels }
}

/** Ambient opacity for the part of the image actually visible in this viewport. */
fun adjustedAmbientAlphaForViewport(
    pixels: List<Int>,
    sourceWidth: Int,
    sourceHeight: Int,
    viewportWidth: Float,
    viewportHeight: Float,
    base: RgbColor,
    dark: Boolean,
    maxAlpha: Float,
): Float = adjustedAmbientAlpha(
    centerCropPixels(pixels, sourceWidth, sourceHeight, viewportWidth, viewportHeight),
    base,
    dark,
    maxAlpha,
)

/** Sample a top fraction of a [SampleGrid] into pixel colors. */
fun topGridPixels(grid: SampleGrid, topFraction: Float): List<Int> {
    if (grid.width <= 0 || grid.height <= 0) return emptyList()
    val rows = (grid.height * topFraction.coerceIn(0f, 1f)).toInt().coerceIn(1, grid.height)
    val result = ArrayList<Int>(rows * grid.width)
    for (y in 0 until rows) {
        for (x in 0 until grid.width) {
            val p = grid.pixels[y * grid.width + x]
            result += (0xFF shl 24) or (p.r shl 16) or (p.g shl 8) or p.b
        }
    }
    return result
}

/** Minimal black-scrim opacity (<= [maxAlpha]) for white icons to reach 3:1 over the top band. */
fun topScrimAlphaForGrid(grid: SampleGrid, topFraction: Float, maxAlpha: Float = 0.6f): Float {
    val pixels = topGridPixels(grid, topFraction)
    if (pixels.isEmpty()) return 0f
    val representative = ambientQuantileColor(pixels, dark = true) ?: return 0f
    return whiteIconScrimAlpha(representative, maxAlpha)
}

/** White icons when they give at least as much contrast as black icons against [averageLuminance]. */
fun statusIconsWhiteForLuminance(averageLuminance: Double): Boolean {
    val lum = averageLuminance.coerceIn(0.0, 1.0)
    val whiteContrast = (1.0 + 0.05) / (lum + 0.05)
    val blackContrast = (lum + 0.05) / (0.0 + 0.05)
    return whiteContrast >= blackContrast
}

private fun interpolateAlpha(fraction: Float, stops: List<Pair<Float, Float>>): Float {
    val f = fraction.coerceIn(0f, 1f)
    if (f <= stops.first().first) return stops.first().second
    for (i in 0 until stops.size - 1) {
        val (x0, y0) = stops[i]
        val (x1, y1) = stops[i + 1]
        if (f <= x1) {
            val t = if (x1 == x0) 0f else (f - x0) / (x1 - x0)
            return y0 + (y1 - y0) * t
        }
    }
    return stops.last().second
}

private fun gridSampleAt(grid: SampleGrid, xFraction: Float, yFraction: Float): RgbColor {
    val x = (xFraction.coerceIn(0f, 0.9999f) * grid.width).toInt().coerceIn(0, grid.width - 1)
    val y = (yFraction.coerceIn(0f, 0.9999f) * grid.height).toInt().coerceIn(0, grid.height - 1)
    return grid.pixels[y * grid.width + x]
}

/**
 * Average luminance of what sits behind the phone's top 54dp strip, including
 * the hero image parallax and the shade/scrim overlays drawn on top of it.
 */
fun phoneStatusAverageLuminance(
    grid: SampleGrid?,
    colors: VeloxColors,
    hasBackdrop: Boolean,
    scrollPx: Float,
    heroHeightPx: Float,
    stripHeightPx: Float,
    scrimVisible: Boolean,
): Double {
    val pageRgb = RgbColor(
        (colors.g.red * 255f).toInt().coerceIn(0, 255),
        (colors.g.green * 255f).toInt().coerceIn(0, 255),
        (colors.g.blue * 255f).toInt().coerceIn(0, 255),
    )
    val pageLum = relativeLuminance(pageRgb)
    if (!hasBackdrop || scrimVisible || grid == null || heroHeightPx <= 0f || stripHeightPx <= 0f) return pageLum
    val darkTop = RgbColor(10, 10, 12)
    val localTop = 0.72f * scrollPx
    val cols = 40
    val rows = 8
    var total = 0.0
    var count = 0
    for (j in 0 until rows) {
        val screenY = (j + 0.5f) / rows * stripHeightPx
        val heroY = localTop + screenY
        if (heroY <= 0f || heroY >= heroHeightPx) {
            total += pageLum
            count++
            continue
        }
        val heroFraction = heroY / heroHeightPx
        for (i in 0 until cols) {
            val xFraction = (i + 0.5f) / cols
            var color = gridSampleAt(grid, xFraction, heroFraction)
            if (colors.isDark) {
                val a = interpolateAlpha(heroFraction, listOf(0f to 0.42f, 0.22f to 0f, 0.46f to 0f, 0.78f to 0.5f, 1f to 0f))
                color = blendSrgb(color, pageRgb, a)
            } else {
                val aTop = interpolateAlpha(heroFraction, listOf(0f to 0.5f, 0.34f to 0f))
                color = blendSrgb(color, darkTop, aTop)
                val aBottom = interpolateAlpha(heroFraction, listOf(0f to 0f, 0.46f to 0f, 0.78f to 0.5f, 1f to 0f))
                color = blendSrgb(color, pageRgb, aBottom)
            }
            total += relativeLuminance(color)
            count++
        }
    }
    return if (count == 0) pageLum else total / count
}

/** Whether the phone strip should use white status-bar icons after its overlays. */
fun phoneStatusWhiteIcons(
    grid: SampleGrid?,
    colors: VeloxColors,
    hasBackdrop: Boolean,
    scrollPx: Float,
    heroHeightPx: Float,
    stripHeightPx: Float,
    scrimVisible: Boolean,
): Boolean {
    if (!hasBackdrop || scrimVisible || grid == null) return colors.isDark
    val lum = phoneStatusAverageLuminance(grid, colors, hasBackdrop, scrollPx, heroHeightPx, stripHeightPx, scrimVisible)
    return statusIconsWhiteForLuminance(lum)
}
