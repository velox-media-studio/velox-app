package io.github.veloxmediastudio.velox.player

import android.content.SharedPreferences
import androidx.compose.runtime.Immutable
import uniffi.velox_ffi.FfiSoundSettings
import uniffi.velox_ffi.FfiSubtitleBackground
import uniffi.velox_ffi.FfiSubtitleStyle
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.roundToInt

/** Five equalizer presets matching iOS `EqualizerPreset`. */
enum class EqualizerPreset(val key: String, val gains: List<Double>) {
    Flat("flat", listOf(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)),
    Bass("bass", listOf(7.0, 6.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)),
    Voice("voice", listOf(-4.0, -3.0, -1.0, 2.0, 5.0, 6.0, 5.0, 2.0, 0.0, -1.0)),
    Cinema("cinema", listOf(5.0, 4.0, 2.0, 0.0, -1.0, 0.0, 2.0, 4.0, 5.0, 4.0)),
    Night("night", listOf(-7.0, -5.0, -3.0, 0.0, 3.0, 5.0, 4.0, 1.0, -2.0, -4.0)),
}

/** Global sound settings shared across films, matching iOS `SoundChoice`. */
@Immutable
data class SoundChoice(
    /** Percent, 100 to 200. */
    val boost: Int = 100,
    val night: Boolean = false,
    /** Ten gains in dB, -12 to 12. */
    val equalizer: List<Double> = EqualizerPreset.Flat.gains,
) {
    val isDefault: Boolean
        get() = boost == 100 && !night && equalizer == EqualizerPreset.Flat.gains

    val checked: SoundChoice
        get() = SoundChoice(
            boost = boost.coerceIn(SoundRules.BOOST_MIN, SoundRules.BOOST_MAX),
            night = night,
            equalizer = if (equalizer.size == SoundRules.BANDS.size) {
                equalizer.map { it.coerceIn(-SoundRules.LIMIT, SoundRules.LIMIT) }
            } else {
                EqualizerPreset.Flat.gains
            },
        )

    fun toFfi(): FfiSoundSettings {
        val c = checked
        return FfiSoundSettings(
            boostPercent = c.boost.toUInt(),
            nightMode = c.night,
            equalizer = c.equalizer,
        )
    }

    companion object {
        fun fromFfi(ffi: FfiSoundSettings): SoundChoice = SoundChoice(
            boost = ffi.boostPercent.toInt(),
            night = ffi.nightMode,
            equalizer = ffi.equalizer,
        ).checked
    }
}

object SoundRules {
    const val BOOST_MIN = 100
    const val BOOST_MAX = 200
    const val BOOST_STEP = 5
    val BANDS: List<Int> = listOf(31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000)
    const val LIMIT = 12.0
    const val SNAP = 0.75
    private const val SPAN = 28.0

    fun boostAtShare(share: Float): Int {
        val clamped = share.coerceIn(0f, 1f)
        val steps = ((clamped * (BOOST_MAX - BOOST_MIN)) / BOOST_STEP).roundToInt()
        return (BOOST_MIN + steps * BOOST_STEP).coerceIn(BOOST_MIN, BOOST_MAX)
    }

    fun shareOfBoost(value: Int): Float =
        ((value - BOOST_MIN).toFloat() / (BOOST_MAX - BOOST_MIN).toFloat()).coerceIn(0f, 1f)

    fun bandAtShare(share: Float): Int =
        (share * BANDS.size).toInt().coerceIn(0, BANDS.lastIndex)

    fun shareOfBand(band: Int): Float =
        (band.toFloat() + 0.5f) / BANDS.size.toFloat()

    fun gainAtShare(share: Float): Double {
        val raw = ((0.5 - share.toDouble()) * SPAN).coerceIn(-LIMIT, LIMIT)
        return if (abs(raw) <= SNAP) 0.0 else (raw * 2.0).roundToInt() / 2.0
    }

    fun shareOfGain(gain: Double): Float =
        (0.5 - gain / SPAN).toFloat().coerceIn(0f, 1f)

    /** Interpolates bands passed over during a fast horizontal drag to 0.5 dB steps. */
    fun dragged(gains: List<Double>, from: Int?, toBand: Int, gain: Double): List<Double> {
        if (toBand !in gains.indices) return gains
        val wanted = gains.toMutableList()
        if (from != null && from in gains.indices && abs(toBand - from) > 1) {
            val start = gains[from]
            val step = if (toBand > from) 1 else -1
            var passed = from + step
            while (passed != toBand) {
                val part = (passed - from).toDouble() / (toBand - from).toDouble()
                wanted[passed] = ((start + (gain - start) * part) * 2.0).roundToInt() / 2.0
                passed += step
            }
        }
        wanted[toBand] = gain.coerceIn(-LIMIT, LIMIT)
        return wanted
    }

    fun stepped(gain: Double, up: Boolean): Double =
        (gain + if (up) 1.0 else -1.0).coerceIn(-LIMIT, LIMIT)

    fun presetOf(gains: List<Double>): EqualizerPreset? =
        EqualizerPreset.entries.firstOrNull { it.gains == gains }

    fun shortName(hz: Int): String = if (hz >= 1000) "${hz / 1000}k" else "$hz"
}

/**
 * Throttles continuous slider/curve updates to at most once per 50 ms while guaranteeing
 * the final value is delivered, matching iOS `SendGate`.
 */
class SendGate(private val intervalMs: Long = INTERVAL_MS) {
    sealed interface Answer {
        data object Send : Answer
        data class Wait(val delayMs: Long) : Answer
        data object Covered : Answer
    }

    private var sentMs: Long = Long.MIN_VALUE / 4
    private var waiting: Boolean = false

    fun changed(nowMs: Long): Answer {
        if (waiting) return Answer.Covered
        val left = (sentMs + intervalMs) - nowMs
        if (left > 0L) {
            waiting = true
            return Answer.Wait(left)
        }
        sentMs = nowMs
        return Answer.Send
    }

    fun due(nowMs: Long) {
        waiting = false
        sentMs = nowMs
    }

    companion object {
        const val INTERVAL_MS = 50L
    }
}

class SoundStore(private val prefs: SharedPreferences) {
    fun load(): SoundChoice {
        val boost = prefs.getInt(KEY_BOOST, 100)
        val night = prefs.getBoolean(KEY_NIGHT, false)
        val eqRaw = prefs.getString(KEY_EQ, null)
        val eq = eqRaw?.split(",")?.mapNotNull { it.toDoubleOrNull() }
            ?.takeIf { it.size == SoundRules.BANDS.size }
            ?: EqualizerPreset.Flat.gains
        return SoundChoice(boost = boost, night = night, equalizer = eq).checked
    }

    fun save(choice: SoundChoice) {
        val c = choice.checked
        prefs.edit()
            .putInt(KEY_BOOST, c.boost)
            .putBoolean(KEY_NIGHT, c.night)
            .putString(KEY_EQ, c.equalizer.joinToString(","))
            .apply()
    }

    companion object {
        private const val KEY_BOOST = "sound_boost"
        private const val KEY_NIGHT = "sound_night"
        private const val KEY_EQ = "sound_eq"
    }
}

enum class SubtitleBacking(val storedValue: String) {
    None("none"),
    Translucent("translucent"),
    Black("black"),
    ;

    fun toFfi(): FfiSubtitleBackground = when (this) {
        None -> FfiSubtitleBackground.NONE
        Translucent -> FfiSubtitleBackground.TRANSLUCENT
        Black -> FfiSubtitleBackground.BLACK
    }

    companion object {
        fun fromStored(value: String?): SubtitleBacking =
            entries.firstOrNull { it.storedValue == value } ?: None

        fun fromFfi(ffi: FfiSubtitleBackground): SubtitleBacking = when (ffi) {
            FfiSubtitleBackground.NONE -> None
            FfiSubtitleBackground.TRANSLUCENT -> Translucent
            FfiSubtitleBackground.BLACK -> Black
        }
    }
}

/** Global subtitle appearance & position shared across films, matching iOS `SubtitleChoice`. */
@Immutable
data class SubtitleChoice(
    /** 0 to 100, height from bottom edge. */
    val position: Int = 0,
    /** 60 to 180 percent. */
    val size: Int = 100,
    /** 0xRRGGBB. */
    val color: Int = 0xFFFFFF,
    /** 0 to 6 slider ticks (3 = player default 1.65). */
    val outline: Int = 3,
    val backing: SubtitleBacking = SubtitleBacking.None,
) {
    val playerOutline: Double
        get() = outline * SubtitleRules.OUTLINE_UNIT

    val checked: SubtitleChoice
        get() = SubtitleChoice(
            position = position.coerceIn(0, 100),
            size = size.coerceIn(SubtitleRules.SIZE_MIN, SubtitleRules.SIZE_MAX),
            color = color.coerceIn(0, 0xFFFFFF),
            outline = outline.coerceIn(0, SubtitleRules.OUTLINE_MAX),
            backing = backing,
        )

    fun toFfi(minLift: Int = 0): FfiSubtitleStyle {
        val c = checked
        val effectiveLift = maxOf(c.position, minLift.coerceIn(0, 100))
        return FfiSubtitleStyle(
            font = null,
            sizePercent = c.size.toUInt(),
            lift = effectiveLift.toUInt(),
            color = c.color.toUInt(),
            outline = c.playerOutline,
            background = c.backing.toFfi(),
        )
    }

    companion object {
        fun fromFfi(ffi: FfiSubtitleStyle): SubtitleChoice = SubtitleChoice(
            position = ffi.lift.toInt(),
            size = ffi.sizePercent.toInt(),
            color = ffi.color.toInt(),
            outline = (ffi.outline / SubtitleRules.OUTLINE_UNIT).roundToInt(),
            backing = SubtitleBacking.fromFfi(ffi.background),
        ).checked
    }
}

object SubtitleRules {
    const val SIZE_MIN = 60
    const val SIZE_MAX = 180
    const val SIZE_STEP = 5
    const val OUTLINE_MAX = 6
    const val OUTLINE_UNIT = 0.55
    val COLORS: List<Int> = listOf(0xFFFFFF, 0xFFE2AD, 0xFFE14D, 0x9FE0FF)

    private val GRAPHIC_CODECS = setOf("hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle", "xsub")

    fun sizeAtShare(share: Float): Int {
        val clamped = share.coerceIn(0f, 1f)
        val steps = ((clamped * (SIZE_MAX - SIZE_MIN)) / SIZE_STEP).roundToInt()
        return (SIZE_MIN + steps * SIZE_STEP).coerceIn(SIZE_MIN, SIZE_MAX)
    }

    fun shareOfSize(value: Int): Float =
        ((value - SIZE_MIN).toFloat() / (SIZE_MAX - SIZE_MIN).toFloat()).coerceIn(0f, 1f)

    fun isGraphic(codec: String?): Boolean = codec != null && codec in GRAPHIC_CODECS

    fun keepsOwnStyle(codec: String?): Boolean =
        codec == "ass" || codec == "ssa" || isGraphic(codec)
}

/** Computes minimum subtitle lift (0..100) so primary subtitles sit clear above the player controls. */
object SubtitleLift {
    const val PHONE_SIDEWAYS = 122f
    const val PAD = 136f
    const val UPRIGHT_GAP = 22f
    private const val MARGIN_LINES = 34f

    fun percent(
        windowHeight: Float,
        pictureMaxY: Float,
        pictureHeight: Float,
        controlsHeight: Float,
        scale: Float = 1f,
        styled: Boolean = false,
    ): Float {
        if (controlsHeight <= 0f || pictureHeight <= 0f) return 0f
        val needed = pictureMaxY - (windowHeight - controlsHeight)
        val margin = if (styled) 0f else pictureHeight * MARGIN_LINES / 720f * scale
        if (needed <= margin) return 0f
        val denom = (pictureHeight - margin).coerceAtLeast(1f)
        val share = (needed - margin) / denom
        return (ceil(share * 1000.0) / 10.0).toFloat().coerceIn(0f, 100f)
    }
}

/**
 * Controls scrim gradient stops matching iOS `SubtitleShade`:
 * stays light (`<= 0.15` alpha) over subtitle text when a subtitle is active, then darkens cleanly below.
 */
object SubtitleShade {
    enum class Layout { Sideways, Upright, Pad }

    data class Stop(val location: Float, val opacity: Float)

    const val OVER_TEXT = 0.15f
    private const val LINES = 90f
    private const val UPRIGHT_TITLE = 36f

    fun plain(layout: Layout): List<Stop> = if (layout == Layout.Upright) {
        listOf(
            Stop(0f, 0.60f),
            Stop(0.18f, 0f),
            Stop(0.46f, 0f),
            Stop(0.62f, 0.72f),
            Stop(1f, 0.88f),
        )
    } else {
        listOf(
            Stop(0f, 0.66f),
            Stop(0.30f, 0f),
            Stop(0.48f, 0f),
            Stop(1f, 0.82f),
        )
    }

    fun stops(height: Float, foot: Float?, layout: Layout): List<Stop> {
        val base = plain(layout)
        if (foot == null || height <= 0f || foot <= 0f || foot >= height) return base
        val top = base[1].location
        val end = base.last().opacity
        val below: List<Pair<Float, Float>> = when (layout) {
            Layout.Upright -> listOf((foot - UPRIGHT_TITLE) to 0.70f, (foot - 2f * UPRIGHT_TITLE) to 0.78f)
            Layout.Sideways -> listOf(96f to 0.52f, 76f to 0.60f)
            Layout.Pad -> listOf(105f to 0.52f, 83f to 0.60f)
        }
        val footAt = maxOf(1f - foot / height, top)
        val clear = maxOf(top, minOf(base[2].location, 1f - (foot + LINES) / height))
        val result = mutableListOf(base[0], base[1], Stop(clear, 0f))

        fun easeTo(location: Float, opacity: Float) {
            val from = result.last()
            if (location <= from.location || location >= 1f) return
            for (step in floatArrayOf(0.25f, 0.5f, 0.75f, 1f)) {
                val curve = step * step * (3f - 2f * step)
                result.add(
                    Stop(
                        location = from.location + (location - from.location) * step,
                        opacity = from.opacity + (opacity - from.opacity) * curve,
                    ),
                )
            }
        }

        easeTo(footAt, OVER_TEXT)
        below.firstOrNull()?.let { (pts, op) -> easeTo(1f - pts / height, op) }
        for ((pts, op) in below.drop(1)) {
            val loc = 1f - pts / height
            if (loc > result.last().location && loc < 1f) {
                result.add(Stop(loc, op))
            }
        }
        result.add(Stop(1f, end))
        return result
    }
}

class SubtitleStore(private val prefs: SharedPreferences) {
    fun load(): SubtitleChoice = SubtitleChoice(
        position = prefs.getInt(KEY_POSITION, 0),
        size = prefs.getInt(KEY_SIZE, 100),
        color = prefs.getInt(KEY_COLOR, 0xFFFFFF),
        outline = prefs.getInt(KEY_OUTLINE, 3),
        backing = SubtitleBacking.fromStored(prefs.getString(KEY_BACKING, null)),
    ).checked

    fun save(choice: SubtitleChoice) {
        val c = choice.checked
        prefs.edit()
            .putInt(KEY_POSITION, c.position)
            .putInt(KEY_SIZE, c.size)
            .putInt(KEY_COLOR, c.color)
            .putInt(KEY_OUTLINE, c.outline)
            .putString(KEY_BACKING, c.backing.storedValue)
            .apply()
    }

    companion object {
        private const val KEY_POSITION = "sub_position"
        private const val KEY_SIZE = "sub_size"
        private const val KEY_COLOR = "sub_color"
        private const val KEY_OUTLINE = "sub_outline"
        private const val KEY_BACKING = "sub_backing"
    }
}
