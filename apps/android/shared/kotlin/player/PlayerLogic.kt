package io.github.veloxmediastudio.velox.player

import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import io.github.veloxmediastudio.velox.ui.format.channelLabel
import io.github.veloxmediastudio.velox.ui.format.hdrLabel
import io.github.veloxmediastudio.velox.ui.format.resolutionLabel
import java.util.Locale
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.roundToLong
import kotlin.math.sqrt

/** Logarithmic playback speed helpers matching Rust/iOS SpeedScale golden vectors. */
object SpeedScale {
    const val MIN_RATE = 0.25
    const val MAX_RATE = 4.0
    private const val SNAP = 0.08
    val PRESETS: List<Double> = listOf(0.5, 1.0, 1.25, 1.5, 2.0, 3.0)
    private val STEPS: List<Double> = listOf(0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0)

    fun holdRate(current: Double): Double = if (current >= 2.0) 3.0 else 2.0

    fun positionOf(rate: Double): Double =
        ln(rate.coerceIn(MIN_RATE, MAX_RATE)) / ln(2.0)

    fun rateAt(position: Double): Double {
        if (abs(position) < SNAP) return 1.0
        val raw = exp(position * ln(2.0))
        val snapped = (raw * 20.0).roundToInt() / 20.0
        return snapped.coerceIn(MIN_RATE, MAX_RATE)
    }

    fun rateToSlider(rate: Double): Float {
        val t = (positionOf(rate) + 2.0) / 4.0
        return t.toFloat().coerceIn(0f, 1f)
    }

    fun sliderToRate(fraction: Float): Double {
        val f = fraction.coerceIn(0f, 1f).toDouble()
        return rateAt(f * 4.0 - 2.0)
    }

    fun step(rate: Double, up: Boolean): Double =
        if (up) STEPS.firstOrNull { it > rate + 0.001 } ?: MAX_RATE
        else STEPS.lastOrNull { it < rate - 0.001 } ?: MIN_RATE

    fun formatRate(rate: Double): String {
        val rounded = (rate * 100.0).roundToInt() / 100.0
        return when {
            rounded == rounded.toInt().toDouble() -> "${rounded.toInt()}"
            (rounded * 10.0) == (rounded * 10.0).toInt().toDouble() -> String.format(Locale.US, "%.1f", rounded)
            else -> String.format(Locale.US, "%.2f", rounded)
        }
    }
}

/**
 * Pure gesture state machine mirroring iOS `PlayerGestureMachine`:
 * - Single tap toggles controls (waits 250ms before hiding to allow double-tap)
 * - Double-tap left/right 36% zones skips ±10s (chainable within 600ms)
 * - Double-tap center toggles play/pause
 * - 450ms long-press engages temporary 2x (or 3x) speed
 * - Horizontal drag scrubs (40% of duration, capped at 10 min)
 * - Vertical drag on left half adjusts brightness, right half adjusts volume
 * - Screen lock absorbs gestures and reveals Unlock pill on tap
 */
class PlayerGestureMachine {
    data class Point(val x: Double, val y: Double)

    data class Context(
        val width: Double,
        val height: Double,
        val durationMs: Long,
        val positionMs: Long,
        val rate: Double,
        val controlsVisible: Boolean,
        val locked: Boolean,
    )

    sealed interface Action {
        data object ShowControls : Action
        data object HideControls : Action
        data object TogglePlayPause : Action
        data class Skip(val seconds: Int, val total: Int) : Action
        data class HoldBegan(val rate: Double) : Action
        data class HoldEnded(val restore: Double) : Action
        data class SeekMoved(val targetMs: Long, val offsetMs: Long) : Action
        data class SeekEnded(val targetMs: Long) : Action
        data object SeekCancelled : Action
        data object BrightnessBegan : Action
        data class Brightness(val delta: Double) : Action
        data object VolumeBegan : Action
        data class Volume(val delta: Double) : Action
        data object RevealUnlock : Action
    }

    private enum class Zone { Back, Middle, Forward }

    private sealed interface Drag {
        data object Undecided : Drag
        data class Seek(val targetMs: Long) : Drag
        data object Brightness : Drag
        data object Volume : Drag
        data object Ignored : Drag
    }

    private data class Touch(
        val start: Point,
        val startTimeSec: Double,
        val context: Context,
        var drag: Drag = Drag.Undecided,
        var holding: Boolean = false,
    )

    private var touch: Touch? = null
    private var lastTap: Pair<Double, Zone>? = null
    private var chain: Triple<Double, Zone, Int>? = null
    private var hideAtSec: Double? = null

    val nextDeadlineSec: Double?
        get() {
            val deadlines = buildList {
                hideAtSec?.let(::add)
                touch?.takeIf(::canHold)?.let { add(it.startTimeSec + HOLD_DELAY_SEC) }
            }
            return deadlines.minOrNull()
        }

    private fun canHold(t: Touch): Boolean =
        t.drag == Drag.Undecided && !t.holding && !t.context.locked && t.context.durationMs > 0L

    fun down(point: Point, atSec: Double, context: Context): List<Action> {
        if (touch != null) {
            val actions = cancel()
            touch = Touch(point, atSec, context, drag = Drag.Ignored)
            return actions
        }
        val prev = lastTap
        if (prev != null && atSec - prev.first <= DOUBLE_TAP_WINDOW_SEC) {
            hideAtSec = null
        }
        touch = Touch(point, atSec, context)
        return emptyList()
    }

    fun move(point: Point, atSec: Double): List<Action> {
        val current = touch ?: return emptyList()
        if (current.holding) return emptyList()
        val dx = point.x - current.start.x
        val dy = point.y - current.start.y
        val actions = mutableListOf<Action>()

        if (current.drag == Drag.Undecided) {
            if (sqrt(dx * dx + dy * dy) <= SLOP_PX) return emptyList()
            lastTap = null
            chain = null
            val ctx = current.context
            val s = current.start
            val nearEdge = s.x < EDGE_PX || s.y < EDGE_PX ||
                s.x > ctx.width - EDGE_PX || s.y > ctx.height - EDGE_PX
            current.drag = when {
                ctx.locked || nearEdge || ctx.width <= 0.0 || ctx.height <= 0.0 -> Drag.Ignored
                abs(dx) > abs(dy) -> if (ctx.durationMs > 0L) Drag.Seek(ctx.positionMs) else Drag.Ignored
                s.x < ctx.width / 2.0 -> {
                    actions.add(Action.BrightnessBegan)
                    Drag.Brightness
                }
                else -> {
                    actions.add(Action.VolumeBegan)
                    Drag.Volume
                }
            }
        }

        when (current.drag) {
            is Drag.Seek -> {
                val target = seekTarget(dx, current.context)
                current.drag = Drag.Seek(target)
                actions.add(Action.SeekMoved(targetMs = target, offsetMs = target - current.context.positionMs))
            }
            Drag.Brightness -> actions.add(Action.Brightness(verticalDelta(dy, current.context.height)))
            Drag.Volume -> actions.add(Action.Volume(verticalDelta(dy, current.context.height)))
            Drag.Undecided, Drag.Ignored -> Unit
        }
        return actions
    }

    fun up(point: Point, atSec: Double): List<Action> {
        val current = touch ?: return emptyList()
        touch = null
        if (current.holding) return listOf(Action.HoldEnded(current.context.rate))
        return when (val d = current.drag) {
            is Drag.Seek -> listOf(Action.SeekEnded(d.targetMs))
            Drag.Brightness, Drag.Volume, Drag.Ignored -> emptyList()
            Drag.Undecided -> tap(current.start, current.startTimeSec, atSec, current.context)
        }
    }

    fun cancel(): List<Action> {
        hideAtSec = null
        lastTap = null
        chain = null
        val current = touch ?: return emptyList()
        touch = null
        if (current.holding) return listOf(Action.HoldEnded(current.context.rate))
        if (current.drag is Drag.Seek) return listOf(Action.SeekCancelled)
        return emptyList()
    }

    fun tick(atSec: Double): List<Action> {
        val actions = mutableListOf<Action>()
        val hide = hideAtSec
        if (hide != null && atSec >= hide) {
            hideAtSec = null
            actions.add(Action.HideControls)
        }
        val current = touch
        if (current != null && canHold(current) && atSec >= current.startTimeSec + HOLD_DELAY_SEC) {
            current.holding = true
            lastTap = null
            chain = null
            actions.add(Action.HoldBegan(SpeedScale.holdRate(current.context.rate)))
        }
        return actions
    }

    private fun tap(point: Point, downSec: Double, upSec: Double, ctx: Context): List<Action> {
        if (ctx.locked) {
            hideAtSec = null
            lastTap = null
            chain = null
            return listOf(Action.RevealUnlock)
        }
        val zone = when {
            point.x < ctx.width * SIDE_SHARE -> Zone.Back
            point.x > ctx.width * (1.0 - SIDE_SHARE) -> Zone.Forward
            else -> Zone.Middle
        }
        val activeChain = chain
        if (activeChain != null && activeChain.second == zone && downSec - activeChain.first <= CHAIN_WINDOW_SEC) {
            val total = activeChain.third + SKIP_SECONDS
            chain = Triple(upSec, zone, total)
            hideAtSec = null
            val delta = if (zone == Zone.Back) -SKIP_SECONDS else SKIP_SECONDS
            return listOf(Action.Skip(delta, total))
        }
        chain = null
        val prev = lastTap
        if (prev != null && prev.second == zone && downSec - prev.first <= DOUBLE_TAP_WINDOW_SEC) {
            lastTap = null
            hideAtSec = null
            if (zone == Zone.Middle) return listOf(Action.TogglePlayPause)
            chain = Triple(upSec, zone, SKIP_SECONDS)
            val delta = if (zone == Zone.Back) -SKIP_SECONDS else SKIP_SECONDS
            return listOf(Action.Skip(delta, SKIP_SECONDS))
        }
        lastTap = upSec to zone
        if (!ctx.controlsVisible) return listOf(Action.ShowControls)
        hideAtSec = upSec + DOUBLE_TAP_WINDOW_SEC
        return emptyList()
    }

    companion object {
        const val SLOP_PX = 9.0
        const val EDGE_PX = 20.0
        const val HOLD_DELAY_SEC = 0.45
        const val DOUBLE_TAP_WINDOW_SEC = 0.25
        const val CHAIN_WINDOW_SEC = 0.60
        const val SKIP_SECONDS = 10
        const val SIDE_SHARE = 0.36

        fun seekTarget(dx: Double, ctx: Context): Long {
            val span = min(ctx.durationMs.toDouble() * 0.4, 600_000.0)
            val target = ctx.positionMs.toDouble() + dx / ctx.width * span
            return target.coerceIn(0.0, ctx.durationMs.toDouble()).roundToLong()
        }

        fun verticalDelta(dy: Double, height: Double): Double = -dy / height * 1.3
    }
}

/** Coalesces rapid drag seeks to at most one fast seek per 30ms and sends exact seek on release. */
class ScrubCoalescer(private val intervalMs: Long = 30L) {
    private var lastSentAtMs: Long = -intervalMs
    private var active: Boolean = false
    private var pendingTargetMs: Long? = null

    val isScrubbing: Boolean get() = active

    fun begin(initialMs: Long) {
        active = true
        pendingTargetMs = initialMs
        lastSentAtMs = -intervalMs
    }

    fun move(targetMs: Long, nowMs: Long): Long? {
        if (!active) begin(targetMs)
        pendingTargetMs = targetMs
        return if (nowMs - lastSentAtMs >= intervalMs) {
            lastSentAtMs = nowMs
            targetMs
        } else {
            null
        }
    }

    fun end(targetMs: Long): Long {
        active = false
        pendingTargetMs = null
        return targetMs
    }

    fun cancel(): Long? {
        active = false
        val target = pendingTargetMs
        pendingTargetMs = null
        return target
    }
}

/**
 * What to do when the device has no hardware decoder for a video and the
 * playback library decodes it on the processor instead, without saying so.
 * [decoder] is `hwdec-current`: "no" for the processor, null until known.
 */
object SoftwareDecodeRules {
    private const val SOFTWARE = "no"

    /** Beyond 4K. Decoding this on the processor leaves nothing for the rest of the app. */
    fun tooLargeToPlay(decoder: String?, width: Int, height: Int): Boolean =
        decoder == SOFTWARE && width.toLong() * height > 4096L * 2304L

    /** Seek bar pictures open a second decoder for the same file. */
    fun allowsSeekPictures(decoder: String?, width: Int, height: Int): Boolean =
        decoder != SOFTWARE || !isAboveFullHd(width, height)

    fun isAboveFullHd(width: Int, height: Int): Boolean = width.toLong() * height > 1920L * 1088L
}

/**
 * Says to give up only when [SoftwareDecodeRules.tooLargeToPlay] holds twice in
 * a row, so that a decoder being set up again is not taken for the answer.
 */
class SoftwareDecodeWatch {
    private var seen = 0

    fun giveUp(decoder: String?, width: Int, height: Int): Boolean {
        seen = if (SoftwareDecodeRules.tooLargeToPlay(decoder, width, height)) seen + 1 else 0
        return seen >= 2
    }

    fun reset() {
        seen = 0
    }
}

/** Filters stale snapshots/positions from previous opens by openId. */
class PlayerOpenGate {
    private var currentOpenId: Long = 0L

    fun expect(openId: Long) {
        if (openId > currentOpenId) currentOpenId = openId
    }

    fun accepts(openId: Long): Boolean = openId >= currentOpenId

    fun reset() {
        currentOpenId = 0L
    }
}

/** System interruption rules (audio focus, headphones unplugged, backgrounding). */
class SystemPauseRules {
    private var pausedBySystem = false

    fun onBackground(currentlyPlaying: Boolean): Boolean {
        if (!currentlyPlaying) return false
        pausedBySystem = true
        return true // caller should pause
    }

    fun onForeground(): Boolean {
        val shouldResume = pausedBySystem
        pausedBySystem = false
        return shouldResume
    }

    fun onAudioFocusLost(transientLoss: Boolean, currentlyPlaying: Boolean): Boolean {
        if (!currentlyPlaying) return false
        pausedBySystem = transientLoss
        return true // caller should pause
    }

    fun onAudioFocusGained(): Boolean {
        val shouldResume = pausedBySystem
        pausedBySystem = false
        return shouldResume
    }

    fun onAudioBecomingNoisy(currentlyPlaying: Boolean): Boolean {
        pausedBySystem = false
        return currentlyPlaying // pause, do NOT auto-resume on replug
    }

    fun onUserAction() {
        pausedBySystem = false
    }
}

object PlayerChromeConditions {
    fun canAutoHide(
        paused: Boolean,
        ended: Boolean,
        loading: Boolean,
        scrubbing: Boolean,
        panelOpen: Boolean,
        hasError: Boolean,
        locked: Boolean,
    ): Boolean = !paused && !ended && !loading && !scrubbing && !panelOpen && !hasError && !locked
}

object PlayerTrackFormatter {
    fun headline(
        width: Int,
        height: Int,
        hdr: HdrFormat?,
        atmos: Boolean,
        strings: FormatStrings,
    ): String? {
        val picture = buildList {
            resolutionLabel(width, height)?.let(::add)
            hdrLabel(hdr, strings)?.let(::add)
        }.joinToString(" ")
        val parts = buildList {
            if (picture.isNotEmpty()) add(picture)
            if (atmos) add(strings.specAtmos)
        }
        return parts.joinToString(" · ").ifEmpty { null }
    }

    fun audioRow(
        language: String?,
        title: String?,
        codec: String?,
        profile: String?,
        channels: Int?,
        strings: FormatStrings,
    ): Pair<String, String> {
        val langName = language?.takeIf { it.isNotBlank() }?.let { code ->
            val loc = Locale.forLanguageTag(code)
            loc.getDisplayLanguage(Locale.getDefault()).ifBlank { code.uppercase(Locale.ROOT) }
        }
        val primary = title?.takeIf { it.isNotBlank() && isCommentary(it) }
            ?: langName
            ?: title?.takeIf { it.isNotBlank() }
            ?: "Audio"
        val atmos = saysAtmos(profile, title)
        val details = buildList {
            if (atmos) add(strings.specAtmos)
            else codecLabel(codec, profile)?.let(::add)
            channelLabel(channels, strings)?.let(::add)
            if (!title.isNullOrBlank() && title != primary && !title.equals(langName, ignoreCase = true)) {
                add(title)
            }
        }
        return primary to details.joinToString(" · ")
    }

    fun subtitleRow(
        language: String?,
        title: String?,
        codec: String?,
        isExternal: Boolean,
        externalFilename: String?,
        isForced: Boolean,
        hearingImpaired: Boolean,
    ): Pair<String, String> {
        val langName = language?.takeIf { it.isNotBlank() }?.let { code ->
            val loc = Locale.forLanguageTag(code)
            loc.getDisplayLanguage(Locale.getDefault()).ifBlank { code.uppercase(Locale.ROOT) }
        }
        val primary = langName
            ?: title?.takeIf { it.isNotBlank() }
            ?: externalFilename?.substringAfterLast('/')
            ?: "Subtitle"
        val details = buildList {
            if (isExternal) {
                val ext = externalFilename?.substringAfterLast('.', "")?.lowercase(Locale.ROOT).orEmpty()
                add(if (ext.isNotEmpty()) "External .$ext" else "External")
            } else {
                val c = codec?.lowercase(Locale.ROOT).orEmpty()
                when {
                    c == "ass" || c == "ssa" -> add("ASS")
                    c.contains("pgs") || c.contains("vobsub") || c.contains("dvdsub") -> add("Image")
                    c.isNotEmpty() -> add(c.uppercase(Locale.ROOT))
                }
            }
            if (isForced) add("Forced")
            if (hearingImpaired) add("SDH")
            if (!title.isNullOrBlank() && title != primary && !title.equals(langName, ignoreCase = true)) {
                add(title)
            }
        }
        return primary to details.joinToString(" · ")
    }

    fun saysAtmos(profile: String?, title: String?): Boolean =
        listOfNotNull(profile, title).any {
            it.contains("atmos", ignoreCase = true) || it.contains("全景声")
        }

    private fun isCommentary(title: String): Boolean =
        listOf("commentary", "讲解", "评论", "解说").any { title.contains(it, ignoreCase = true) }

    private fun codecLabel(codec: String?, profile: String?): String? {
        if (!profile.isNullOrBlank() && profile.uppercase(Locale.ROOT).startsWith("DTS")) return profile
        val c = codec?.lowercase(Locale.ROOT)?.takeIf { it.isNotBlank() } ?: return null
        if (c.startsWith("pcm")) return "PCM"
        return when (c) {
            "ac3" -> "Dolby Digital"
            "eac3" -> "Dolby Digital+"
            "truehd" -> "TrueHD"
            "dts" -> "DTS"
            "opus" -> "Opus"
            "vorbis" -> "Vorbis"
            else -> c.uppercase(Locale.ROOT)
        }
    }
}
