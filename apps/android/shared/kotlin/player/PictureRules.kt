package io.github.veloxmediastudio.velox.player

import android.content.SharedPreferences
import androidx.compose.runtime.Immutable
import io.github.veloxmediastudio.velox.data.model.PlayTarget
import uniffi.velox_ffi.FfiDeinterlace
import uniffi.velox_ffi.FfiPictureSettings
import uniffi.velox_ffi.FfiVideoFit
import kotlin.math.abs

enum class PictureFit(val storedValue: String) {
    Fit("fit"),
    Fill("fill"),
    Stretch("stretch"),
    ;

    fun next(): PictureFit = when (this) {
        Fit -> Fill
        Fill -> Stretch
        Stretch -> Fit
    }

    fun toFfi(): FfiVideoFit = when (this) {
        Fit -> FfiVideoFit.FIT
        Fill -> FfiVideoFit.FILL
        Stretch -> FfiVideoFit.STRETCH
    }

    companion object {
        fun fromStored(value: String?): PictureFit =
            entries.firstOrNull { it.storedValue == value } ?: Fit

        fun fromFfi(ffi: FfiVideoFit): PictureFit = when (ffi) {
            FfiVideoFit.FIT -> Fit
            FfiVideoFit.FILL -> Fill
            FfiVideoFit.STRETCH -> Stretch
        }
    }
}

enum class PictureAspect(val storedValue: String, val ratio: Double?) {
    Auto("auto", null),
    Wide("16:9", 16.0 / 9.0),
    Classic("4:3", 4.0 / 3.0),
    Cinema("21:9", 21.0 / 9.0),
    Flat("1.85", 1.85),
    ;

    companion object {
        fun fromStored(value: String?): PictureAspect =
            entries.firstOrNull { it.storedValue == value } ?: Auto

        fun fromRatio(ratio: Double?): PictureAspect {
            if (ratio == null) return Auto
            return entries
                .filter { it.ratio != null }
                .minByOrNull { abs(it.ratio!! - ratio) }
                ?.takeIf { abs(it.ratio!! - ratio) < 0.05 }
                ?: Auto
        }
    }
}

enum class PictureDeinterlace(val storedValue: String) {
    Auto("auto"),
    On("on"),
    Off("off"),
    ;

    fun toFfi(): FfiDeinterlace = when (this) {
        Auto -> FfiDeinterlace.AUTO
        On -> FfiDeinterlace.ON
        Off -> FfiDeinterlace.OFF
    }

    companion object {
        fun fromStored(value: String?): PictureDeinterlace =
            entries.firstOrNull { it.storedValue == value } ?: Auto

        fun fromFfi(ffi: FfiDeinterlace): PictureDeinterlace = when (ffi) {
            FfiDeinterlace.AUTO -> Auto
            FfiDeinterlace.ON -> On
            FfiDeinterlace.OFF -> Off
        }
    }
}

@Immutable
data class PictureGeneral(
    val fit: PictureFit = PictureFit.Fit,
    val brightness: Int = 0,
    val contrast: Int = 0,
    val saturation: Int = 0,
    val gamma: Int = 0,
    val hue: Int = 0,
    val hdrPassthrough: Boolean = true,
    val deinterlace: PictureDeinterlace = PictureDeinterlace.Auto,
    val hardwareDecoding: Boolean = true,
    val cropBars: Boolean = false,
) {
    val hasColourChanges: Boolean
        get() = brightness != 0 || contrast != 0 || saturation != 0 || gamma != 0 || hue != 0

    fun resetColour(): PictureGeneral = copy(
        brightness = 0,
        contrast = 0,
        saturation = 0,
        gamma = 0,
        hue = 0,
    )
}

enum class BlackBarsStatus {
    Unknown,
    Finding,
    NotFound,
    Found,
    ;

    companion object {
        fun fromFfi(ffi: uniffi.velox_ffi.FfiBarsState): BlackBarsStatus = when (ffi) {
            is uniffi.velox_ffi.FfiBarsState.Unknown -> Unknown
            is uniffi.velox_ffi.FfiBarsState.Finding -> Finding
            is uniffi.velox_ffi.FfiBarsState.NotFound -> NotFound
            is uniffi.velox_ffi.FfiBarsState.Found -> Found
        }
    }
}

@Immutable
data class PictureShape(
    val aspect: PictureAspect = PictureAspect.Auto,
    val rotation: Int = 0,
) {
    val normalizedRotation: Int get() = ((rotation % 360) + 360) % 360
    val isDefault: Boolean get() = aspect == PictureAspect.Auto && normalizedRotation == 0

    fun rotatedClockwise(): PictureShape = copy(rotation = (normalizedRotation + 90) % 360)
}

@Immutable
data class PictureSettings(
    val general: PictureGeneral = PictureGeneral(),
    val shape: PictureShape = PictureShape(),
) {
    fun toFfi(): FfiPictureSettings = FfiPictureSettings(
        fit = general.fit.toFfi(),
        aspect = shape.aspect.ratio,
        rotation = shape.normalizedRotation.toUInt(),
        brightness = general.brightness.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        contrast = general.contrast.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        saturation = general.saturation.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        gamma = general.gamma.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        hue = general.hue.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        hdrPassthrough = general.hdrPassthrough,
        deinterlace = general.deinterlace.toFfi(),
        hardwareDecoding = general.hardwareDecoding,
        cropBars = general.cropBars,
    )

    companion object {
        fun fromFfi(ffi: FfiPictureSettings): PictureSettings = PictureSettings(
            general = PictureGeneral(
                fit = PictureFit.fromFfi(ffi.fit),
                brightness = ffi.brightness.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
                contrast = ffi.contrast.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
                saturation = ffi.saturation.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
                gamma = ffi.gamma.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
                hue = ffi.hue.coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
                hdrPassthrough = ffi.hdrPassthrough,
                deinterlace = PictureDeinterlace.fromFfi(ffi.deinterlace),
                hardwareDecoding = ffi.hardwareDecoding,
                cropBars = ffi.cropBars,
            ),
            shape = PictureShape(
                aspect = PictureAspect.fromRatio(ffi.aspect),
                rotation = (ffi.rotation.toInt() % 360),
            ),
        )
    }
}

object PictureRules {
    const val MIN_COLOUR = -50
    const val MAX_COLOUR = 50
    const val ZERO_SNAP_THRESHOLD = 2
    const val PINCH_FILL_SCALE = 1.15f
    const val PINCH_FIT_SCALE = 0.87f
    const val MAX_SHAPES_LRU = 200

    /** Clamps a colour adjustment to [-50, 50] and snaps values within ±2 to 0. */
    fun snapColour(raw: Int): Int {
        val clamped = raw.coerceIn(MIN_COLOUR, MAX_COLOUR)
        return if (abs(clamped) <= ZERO_SNAP_THRESHOLD) 0 else clamped
    }

    /** Two-finger pinch scale ratio -> Fit or Fill when crossing hysteresis thresholds. */
    fun pinched(scale: Float): PictureFit? = when {
        scale > PINCH_FILL_SCALE -> PictureFit.Fill
        scale < PINCH_FIT_SCALE -> PictureFit.Fit
        else -> null
    }

    /** Stable per-title key for remembering aspect ratio & rotation (show/movie/file/local). */
    fun shapeKey(target: PlayTarget?): String? = when (target) {
        is PlayTarget.Episode -> "show:${target.showId}"
        is PlayTarget.Movie -> "movie:${target.movieId}"
        is PlayTarget.SourceFile -> target.fileId?.let { "file:$it" } ?: "source:${target.sourceId}:${target.path}"
        is PlayTarget.LocalUri -> "local:${target.uriString}"
        null -> null
    }

    /** Pure LRU update for remembered per-title shapes (max [MAX_SHAPES_LRU] entries, omits defaults). */
    fun updateShapesLru(
        entries: List<Pair<String, PictureShape>>,
        key: String,
        shape: PictureShape,
        maxEntries: Int = MAX_SHAPES_LRU,
    ): List<Pair<String, PictureShape>> {
        val filtered = entries.filterNot { it.first == key }
        if (shape.isDefault) return filtered
        val updated = filtered + (key to shape)
        return if (updated.size > maxEntries) updated.takeLast(maxEntries) else updated
    }
}

/** Persists global picture settings and per-title aspect/rotation shapes in SharedPreferences. */
class PictureStore(private val prefs: SharedPreferences) {
    fun loadGeneral(): PictureGeneral = PictureGeneral(
        fit = PictureFit.fromStored(prefs.getString(KEY_FIT, null)),
        brightness = prefs.getInt(KEY_BRIGHTNESS, 0).coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        contrast = prefs.getInt(KEY_CONTRAST, 0).coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        saturation = prefs.getInt(KEY_SATURATION, 0).coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        gamma = prefs.getInt(KEY_GAMMA, 0).coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        hue = prefs.getInt(KEY_HUE, 0).coerceIn(PictureRules.MIN_COLOUR, PictureRules.MAX_COLOUR),
        hdrPassthrough = prefs.getBoolean(KEY_HDR_PASSTHROUGH, true),
        deinterlace = PictureDeinterlace.fromStored(prefs.getString(KEY_DEINTERLACE, null)),
        hardwareDecoding = prefs.getBoolean(KEY_HARDWARE_DECODING, true),
        cropBars = prefs.getBoolean(KEY_CROP_BARS, false),
    )

    fun saveGeneral(general: PictureGeneral) {
        prefs.edit()
            .putString(KEY_FIT, general.fit.storedValue)
            .putInt(KEY_BRIGHTNESS, general.brightness)
            .putInt(KEY_CONTRAST, general.contrast)
            .putInt(KEY_SATURATION, general.saturation)
            .putInt(KEY_GAMMA, general.gamma)
            .putInt(KEY_HUE, general.hue)
            .putBoolean(KEY_HDR_PASSTHROUGH, general.hdrPassthrough)
            .putString(KEY_DEINTERLACE, general.deinterlace.storedValue)
            .putBoolean(KEY_HARDWARE_DECODING, general.hardwareDecoding)
            .putBoolean(KEY_CROP_BARS, general.cropBars)
            .apply()
    }

    fun loadShape(key: String?): PictureShape {
        if (key.isNullOrBlank()) return PictureShape()
        return parseShapes(prefs.getString(KEY_SHAPES, null)).firstOrNull { it.first == key }?.second ?: PictureShape()
    }

    fun saveShape(key: String?, shape: PictureShape) {
        if (key.isNullOrBlank()) return
        val current = parseShapes(prefs.getString(KEY_SHAPES, null))
        val updated = PictureRules.updateShapesLru(current, key, shape)
        prefs.edit().putString(KEY_SHAPES, encodeShapes(updated)).apply()
    }

    private fun parseShapes(raw: String?): List<Pair<String, PictureShape>> {
        if (raw.isNullOrBlank()) return emptyList()
        return raw.split('\n').mapNotNull { line ->
            val parts = line.split('\t')
            if (parts.size != 3) return@mapNotNull null
            val key = parts[0].takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val aspect = PictureAspect.fromStored(parts[1])
            val rot = parts[2].toIntOrNull()?.let { ((it % 360) + 360) % 360 } ?: 0
            key to PictureShape(aspect = aspect, rotation = rot)
        }
    }

    private fun encodeShapes(entries: List<Pair<String, PictureShape>>): String =
        entries.joinToString("\n") { (k, s) -> "${k.replace('\t', ' ').replace('\n', ' ')}\t${s.aspect.storedValue}\t${s.normalizedRotation}" }

    companion object {
        private const val KEY_FIT = "picture.general.fit"
        private const val KEY_BRIGHTNESS = "picture.general.brightness"
        private const val KEY_CONTRAST = "picture.general.contrast"
        private const val KEY_SATURATION = "picture.general.saturation"
        private const val KEY_GAMMA = "picture.general.gamma"
        private const val KEY_HUE = "picture.general.hue"
        private const val KEY_HDR_PASSTHROUGH = "picture.general.hdrPassthrough"
        private const val KEY_DEINTERLACE = "picture.general.deinterlace"
        private const val KEY_HARDWARE_DECODING = "picture.general.hardwareDecoding"
        private const val KEY_CROP_BARS = "picture.general.cropBars"
        private const val KEY_SHAPES = "picture.shapes"
    }
}
