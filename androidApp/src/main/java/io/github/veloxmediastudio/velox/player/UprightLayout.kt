package io.github.veloxmediastudio.velox.player

import kotlin.math.min
import kotlin.math.roundToInt

/** Which way a phone player page is held, matching iOS `PlayerDirection`. */
enum class PlayerDirection(val storedValue: String) {
    Upright("upright"),
    Sideways("sideways"),
    ;

    val other: PlayerDirection
        get() = if (this == Upright) Sideways else Upright

    companion object {
        fun fromStored(value: String?): PlayerDirection? =
            entries.firstOrNull { it.storedValue == value }
    }
}

/**
 * Turning controller for phone playback matching iOS `PlayerTurning`:
 * - Upright videos open upright; landscape videos open in the remembered direction (default sideways).
 * - Tapping Turn requests the opposite direction and holds it until the phone is physically turned there.
 * - Locking the screen holds the current orientation.
 */
class PlayerTurning(
    videoIsUpright: Boolean?,
    remembered: PlayerDirection?,
    device: PlayerDirection?,
) {
    sealed interface Allowed {
        data object Free : Allowed
        data class Only(val direction: PlayerDirection) : Allowed
        data object Held : Allowed
    }

    var device: PlayerDirection? = device
        private set
    var wanted: PlayerDirection? = null
        private set
    var videoIsUpright: Boolean = videoIsUpright ?: false
        private set
    var locked: Boolean = false

    private var shapeKnown: Boolean = videoIsUpright != null
    private var pressed: Boolean = false

    init {
        ask(opening(videoIsUpright = this.videoIsUpright, remembered = remembered))
    }

    val allowed: Allowed
        get() = when {
            locked -> Allowed.Held
            wanted != null -> Allowed.Only(wanted!!)
            else -> Allowed.Free
        }

    private fun ask(direction: PlayerDirection) {
        wanted = if (direction == device) null else direction
    }

    /** Reports physical device rotation; clears `wanted` once the device reaches it. */
    fun deviceTurned(direction: PlayerDirection) {
        device = direction
        if (wanted == direction) wanted = null
    }

    /** User pressed the Turn button while showing `shown`. Returns the new direction to remember. */
    fun press(shown: PlayerDirection): PlayerDirection {
        val next = shown.other
        pressed = true
        ask(next)
        return next
    }

    /**
     * Reports the actual video shape once loaded.
     * Returns the direction to turn to, or null to stay as-is.
     */
    fun videoShape(isUpright: Boolean, remembered: PlayerDirection?): PlayerDirection? {
        val guessed = !shapeKnown
        shapeKnown = true
        if (isUpright == videoIsUpright) return null
        videoIsUpright = isUpright
        if (guessed && pressed) return null
        val direction = opening(videoIsUpright = isUpright, remembered = remembered)
        ask(direction)
        return if (locked) null else direction
    }

    companion object {
        /** Returns whether the displayed video frame is taller than wide; null until size is known. */
        fun isUpright(width: Int, height: Int, rotation: Int): Boolean? {
            if (width <= 0 || height <= 0) return null
            val quarter = ((rotation % 180) + 180) % 180 == 90
            return if (quarter) width > height else height > width
        }

        fun opening(videoIsUpright: Boolean, remembered: PlayerDirection?): PlayerDirection =
            if (videoIsUpright) PlayerDirection.Upright else remembered ?: PlayerDirection.Sideways

        /**
         * Maps Android `OrientationEventListener` degrees (0..359, or -1 for unknown/flat)
         * to a `PlayerDirection`, ignoring flat/upside-down dead zones.
         */
        fun directionFromSensorDegrees(degrees: Int): PlayerDirection? {
            if (degrees < 0) return null
            val norm = ((degrees % 360) + 360) % 360
            return when {
                norm <= 35 || norm >= 325 -> PlayerDirection.Upright
                norm in 55..125 || norm in 235..305 -> PlayerDirection.Sideways
                else -> null
            }
        }
    }
}

data class LayoutRect(
    val x: Float,
    val y: Float,
    val width: Float,
    val height: Float,
) {
    val midX: Float get() = x + width / 2f
    val midY: Float get() = y + height / 2f
    val maxX: Float get() = x + width
    val maxY: Float get() = y + height
}

data class UprightLayoutResult(
    /** Visible picture bounds in dp relative to the full player container. */
    val picture: LayoutRect,
    /** Video surface layer bounds (includes the 74dp subtitle strip when `subtitlesBelow` is true). */
    val layer: LayoutRect,
    /** Text subtitles sit in the dedicated strip below the picture. */
    val subtitlesBelow: Boolean,
    /** Keep the picture aligned at the top of the layer while a panel is open. */
    val pictureOnTop: Boolean,
    /** Top Y coordinate (dp) of the bottom sheet panel while a panel is open. */
    val panelTop: Float?,
)

/**
 * Pure geometry calculator for upright (portrait) playback on phone and tablet,
 * matching iOS `UprightLayout.swift`. All coordinates are in dp.
 */
object UprightLayout {
    const val HEADER_HEIGHT = 44f
    const val SUBTITLE_STRIP = 74f
    const val STRIP_SPARE = 8f
    const val PHONE_PANEL_PICTURE = 340f
    const val PAD_PANEL_PICTURE = 500f
    const val PAD_PICTURE_TOP = 24f
    const val NARROWEST_PAD = 600f

    private const val SUBTITLE_POINTS = 18.0
    private const val PANEL_SUBTITLE_POINTS = 15.0
    private const val POINTS_PER_PICTURE_HEIGHT = 46.0 / 720.0 * 0.72

    fun topInset(safeTop: Float): Float = maxOf(safeTop, 20f)

    fun bottomInset(safeBottom: Float): Float = if (safeBottom > 0f) safeBottom else 16f

    fun headerBottom(safeTop: Float): Float = topInset(safeTop) + HEADER_HEIGHT

    fun fitted(width: Float, height: Float, aspect: Float): Pair<Float, Float> {
        if (width <= 0f || height <= 0f || aspect <= 0f) return width to height
        val boxAspect = width / height
        return if (aspect >= boxAspect) {
            width to (width / aspect)
        } else {
            (height * aspect) to height
        }
    }

    /** Computes effective display aspect ratio taking aspect override and quarter rotations into account. */
    fun effectiveAspect(
        videoWidth: Int,
        videoHeight: Int,
        rotation: Int,
        pictureAspect: PictureAspect,
    ): Float {
        val base = pictureAspect.ratio?.toFloat() ?: if (videoWidth > 0 && videoHeight > 0) {
            videoWidth.toFloat() / videoHeight.toFloat()
        } else {
            16f / 9f
        }
        val quarter = ((rotation % 180) + 180) % 180 == 90
        return if (quarter && pictureAspect == PictureAspect.Auto) 1f / base else base
    }

    fun phone(
        width: Float,
        height: Float,
        safeTop: Float,
        safeBottom: Float,
        controlsHeight: Float,
        aspect: Float,
        fills: Boolean,
        panelOpen: Boolean,
    ): UprightLayoutResult {
        val page = LayoutRect(0f, 0f, width, height)
        var rest = page
        var layer = page
        var strip = false
        if (!fills) {
            val (fitW, fitH) = fitted(width, height, aspect)
            val top = headerBottom(safeTop)
            val titleTop = height - bottomInset(safeBottom) - controlsHeight
            val x = (width - fitW) / 2f
            if (aspect < 1f || fitH > titleTop - top) {
                rest = LayoutRect(x, (height - fitH) / 2f, fitW, fitH)
            } else {
                var y = (top + titleTop - fitH) / 2f
                strip = fitH + SUBTITLE_STRIP + STRIP_SPARE <= titleTop - top
                if (strip) {
                    y = min(y, titleTop - SUBTITLE_STRIP - STRIP_SPARE - fitH)
                }
                rest = LayoutRect(x, y, fitW, fitH)
                layer = if (strip) {
                    LayoutRect(x, y, fitW, fitH + SUBTITLE_STRIP)
                } else {
                    rest
                }
            }
        }
        var picture = rest
        var panelTop: Float? = null
        if (panelOpen) {
            picture = raised(rest, width = width, top = topInset(safeTop), limit = PHONE_PANEL_PICTURE)
            panelTop = picture.maxY + 8f
        }
        return UprightLayoutResult(
            picture = picture,
            layer = if (panelOpen) picture else layer,
            subtitlesBelow = strip && !panelOpen,
            pictureOnTop = strip && panelOpen,
            panelTop = panelTop,
        )
    }

    fun pad(
        width: Float,
        height: Float,
        safeTop: Float,
        aspect: Float,
        fills: Boolean,
        panelOpen: Boolean,
    ): UprightLayoutResult {
        val page = LayoutRect(0f, 0f, width, height)
        var rest = page
        if (!fills) {
            val (fitW, fitH) = fitted(width, height, aspect)
            rest = LayoutRect((width - fitW) / 2f, (height - fitH) / 2f, fitW, fitH)
        }
        var picture = rest
        var panelTop: Float? = null
        if (panelOpen) {
            picture = raised(rest, width = width, top = maxOf(PAD_PICTURE_TOP, safeTop), limit = PAD_PANEL_PICTURE)
            panelTop = picture.maxY + 12f
        }
        return UprightLayoutResult(
            picture = picture,
            layer = if (panelOpen) picture else page,
            subtitlesBelow = false,
            pictureOnTop = false,
            panelTop = panelTop,
        )
    }

    private fun raised(picture: LayoutRect, width: Float, top: Float, limit: Float): LayoutRect {
        if (picture.height <= 0f) return picture
        val scale = min(1f, limit / picture.height)
        val w = picture.width * scale
        val h = picture.height * scale
        return LayoutRect((width - w) / 2f, top, w, h)
    }

    /** Subtitle scale percentage (50..400) so subtitles keep steady visual size regardless of picture height. */
    fun subtitleScale(pictureHeight: Float, panelOpen: Boolean): Int {
        if (pictureHeight <= 0f) return 100
        val wanted = if (panelOpen) PANEL_SUBTITLE_POINTS else SUBTITLE_POINTS
        val percent = wanted / (pictureHeight.toDouble() * POINTS_PER_PICTURE_HEIGHT) * 100.0
        return percent.roundToInt().coerceIn(50, 400)
    }
}
