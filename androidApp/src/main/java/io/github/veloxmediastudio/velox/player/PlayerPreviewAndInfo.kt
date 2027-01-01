package io.github.veloxmediastudio.velox.player

import android.graphics.Bitmap
import androidx.compose.runtime.Immutable
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.QualityBadge
import io.github.veloxmediastudio.velox.data.model.QualityOutput
import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.roundToLong

enum class ScrubSpeed(val divisor: Double, val label: String) {
    Full(1.0, "1×"),
    Half(2.0, "1/2"),
    Quarter(4.0, "1/4"),
    Tenth(10.0, "1/10"),
}

/**
 * Pure scrub-bar drag state machine matching iOS `ScrubDrag`:
 * - Does not seek while dragging; callers send `previewAt(targetMs)` and seek once on release.
 * - Lifting finger vertically above the bar reduces drag speed to 1/2, 1/4, 1/10 with hysteresis
 *   using relative horizontal deltas so position never jumps.
 * - Releasing within 8 dp of the drag start point snaps back to the original position (no seek).
 */
class ScrubDrag {
    var active: Boolean = false
        private set
    var startMs: Long = 0L
        private set
    var targetMs: Long = 0L
        private set
    var speed: ScrubSpeed = ScrubSpeed.Full
        private set
    var snappedToOrigin: Boolean = true
        private set
    var dragFraction: Float = 0f
        private set

    private var startX: Float = 0f
    private var startY: Float = 0f
    private var lastX: Float = 0f
    private var durationMs: Long = 1L
    private var barWidthPx: Float = 1f

    fun begin(x: Float, y: Float, startMs: Long, durationMs: Long, barWidthPx: Float) {
        this.active = true
        this.startX = x
        this.startY = y
        this.lastX = x
        this.startMs = startMs.coerceIn(0L, durationMs.coerceAtLeast(1L))
        this.targetMs = this.startMs
        this.durationMs = durationMs.coerceAtLeast(1L)
        this.barWidthPx = barWidthPx.coerceAtLeast(1f)
        this.speed = ScrubSpeed.Full
        this.snappedToOrigin = true
        this.dragFraction = (this.targetMs.toFloat() / this.durationMs.toFloat()).coerceIn(0f, 1f)
    }

    fun move(x: Float, y: Float, density: Float): Long {
        if (!active) return targetMs
        val d = density.coerceAtLeast(0.5f)
        val liftDp = (startY - y) / d
        speed = nextSpeed(speed, liftDp)

        val dx = x - lastX
        lastX = x

        val distFromStartDp = abs(x - startX) / d
        if (speed == ScrubSpeed.Full && distFromStartDp <= SNAP_DISTANCE_DP) {
            snappedToOrigin = true
            targetMs = startMs
        } else {
            snappedToOrigin = false
            val deltaMs = (dx.toDouble() / barWidthPx.toDouble()) * durationMs.toDouble() / speed.divisor
            targetMs = (targetMs.toDouble() + deltaMs)
                .roundToLong()
                .coerceIn(0L, durationMs)
        }
        dragFraction = (targetMs.toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
        return targetMs
    }

    /** Returns the final targetMs to seek to, or null if snapped back to origin. */
    fun finish(): Long? {
        if (!active) return null
        val result = if (snappedToOrigin) null else targetMs
        active = false
        speed = ScrubSpeed.Full
        return result
    }

    fun cancel() {
        active = false
        speed = ScrubSpeed.Full
        snappedToOrigin = true
    }

    companion object {
        const val SNAP_DISTANCE_DP = 8f
        private const val HALF_LIFT_DP = 60f
        private const val QUARTER_LIFT_DP = 120f
        private const val TENTH_LIFT_DP = 180f
        private const val HYSTERESIS_DP = 6f

        fun nextSpeed(current: ScrubSpeed, liftDp: Float): ScrubSpeed = when (current) {
            ScrubSpeed.Full -> when {
                liftDp >= TENTH_LIFT_DP -> ScrubSpeed.Tenth
                liftDp >= QUARTER_LIFT_DP -> ScrubSpeed.Quarter
                liftDp >= HALF_LIFT_DP -> ScrubSpeed.Half
                else -> ScrubSpeed.Full
            }
            ScrubSpeed.Half -> when {
                liftDp >= TENTH_LIFT_DP -> ScrubSpeed.Tenth
                liftDp >= QUARTER_LIFT_DP -> ScrubSpeed.Quarter
                liftDp < HALF_LIFT_DP - HYSTERESIS_DP -> ScrubSpeed.Full
                else -> ScrubSpeed.Half
            }
            ScrubSpeed.Quarter -> when {
                liftDp >= TENTH_LIFT_DP -> ScrubSpeed.Tenth
                liftDp < HALF_LIFT_DP - HYSTERESIS_DP -> ScrubSpeed.Full
                liftDp < QUARTER_LIFT_DP - HYSTERESIS_DP -> ScrubSpeed.Half
                else -> ScrubSpeed.Quarter
            }
            ScrubSpeed.Tenth -> when {
                liftDp < HALF_LIFT_DP - HYSTERESIS_DP -> ScrubSpeed.Full
                liftDp < QUARTER_LIFT_DP - HYSTERESIS_DP -> ScrubSpeed.Half
                liftDp < TENTH_LIFT_DP - HYSTERESIS_DP -> ScrubSpeed.Quarter
                else -> ScrubSpeed.Tenth
            }
        }
    }
}

object PreviewPolicyRules {
    /** Prefetch scrub preview thumbnails unless metered (for remote sources), low power, or hot. */
    fun shouldFetchAhead(
        isLocal: Boolean,
        isMetered: Boolean,
        isPowerSave: Boolean,
        isHot: Boolean,
    ): Boolean = (isLocal || !isMetered) && !isPowerSave && !isHot
}

@Immutable
data class PreviewFrameState(
    val bitmap: Bitmap,
    val forMs: Long,
    val timeMs: Long,
    val width: Int,
    val height: Int,
)

/** Rolling 3-second byte throughput meter matching iOS `PlayerSpeedMeter`. */
class PlayerSpeedMeter(private val windowMs: Long = 3_000L) {
    private val samples = ArrayDeque<Pair<Long, Long>>()

    fun reset() {
        samples.clear()
    }

    fun record(nowMs: Long, totalBytes: Long): Long? {
        if (samples.isNotEmpty() && totalBytes < samples.last().second) {
            samples.clear()
        }
        samples.addLast(nowMs to totalBytes)
        while (samples.size > 2 && nowMs - samples.first().first > windowMs) {
            samples.removeFirst()
        }
        if (samples.size < 2) return null
        val first = samples.first()
        val last = samples.last()
        val elapsedMs = last.first - first.first
        if (elapsedMs < 300L) return null
        val deltaBytes = (last.second - first.second).coerceAtLeast(0L)
        return (deltaBytes * 1_000L) / elapsedMs
    }

    companion object {
        const val BUFFERING_DELAY_MS = 2_000L

        fun formatSpeed(bytesPerSec: Long): String {
            val clamped = bytesPerSec.coerceAtLeast(0L)
            return when {
                clamped >= 1_000_000L -> String.format(Locale.US, "%.1f MB/s", clamped / 1_000_000.0)
                else -> "${(clamped / 1_000.0).roundToInt()} KB/s"
            }
        }
    }
}

/** Keeps the last 60 bitrate samples for the live sparkline in PlayerInfoCard. */
class PlayerBitrateHistory(private val maxSamples: Int = 60) {
    private val values = ArrayDeque<Long>(maxSamples)

    fun reset() {
        values.clear()
    }

    fun add(bps: Long?): List<Long> {
        if (bps != null && bps > 0L) {
            if (values.size >= maxSamples) values.removeFirst()
            values.addLast(bps)
        }
        return values.toList()
    }
}

@Immutable
data class PlayerDetailsSnapshot(
    val badges: List<QualityBadge> = emptyList(),
    val videoCodec: String? = null,
    val videoProfile: String? = null,
    val videoBitDepth: Int? = null,
    val videoWidth: Int? = null,
    val videoHeight: Int? = null,
    val videoFps: Double? = null,
    val videoBitrateBps: Long? = null,
    val videoHdr: HdrFormat? = null,
    val outputIsHdr: Boolean? = null,
    val dolbyVisionProfile: Int? = null,
    val hardwareDecoder: String? = null,
    val hardwareDecoding: Boolean? = null,
    val droppedFrames: Long? = null,
    val audioCodec: String? = null,
    val audioChannels: Int? = null,
    val audioSampleRate: Int? = null,
    val audioBitrateBps: Long? = null,
    val outputAudioChannels: Int? = null,
    val container: String? = null,
    val fileSizeBytes: Long? = null,
) {
    val isVideoHdr: Boolean
        get() = videoHdr != null && videoHdr != HdrFormat.Sdr

    val isPlayedAsStereo: Boolean
        get() = outputAudioChannels == 2 && (audioChannels ?: 0) > 2

    fun effectiveQualityOutput(screenShowsHdr: Boolean, hdrPassthrough: Boolean): QualityOutput? {
        if (!isVideoHdr) return null
        return when {
            !screenShowsHdr || !hdrPassthrough -> QualityOutput.Sdr
            outputIsHdr == true -> QualityOutput.Hdr
            outputIsHdr == false -> QualityOutput.Sdr
            else -> null
        }
    }

    companion object {
        fun formatBitrate(bps: Long): String = when {
            bps >= 1_000_000L -> String.format(Locale.US, "%.1f Mbps", bps / 1_000_000.0)
            else -> "${(bps / 1_000.0).roundToInt()} kbps"
        }

        fun formatFps(fps: Double): String {
            val rounded = fps.roundToInt()
            return if (abs(fps - rounded.toDouble()) < 0.005) {
                rounded.toString()
            } else {
                String.format(Locale.US, "%.3f", fps).trimEnd('0').trimEnd('.')
            }
        }
    }
}
