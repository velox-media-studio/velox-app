package io.github.veloxmediastudio.velox.data.model

import androidx.compose.runtime.Immutable

enum class QualityBadgeGroup {
    Resolution,
    DynamicRange,
    Sound,
    Channels,
    FrameRate,
}

enum class QualityOutput {
    Hdr,
    Sdr,
}

enum class PosterBadgeChoice(val storedValue: String) {
    Off("off"),
    UhdAndHdr("uhdAndHDR"),
    ;

    val isEnabled: Boolean get() = this == UhdAndHdr

    companion object {
        fun fromStored(value: String?): PosterBadgeChoice =
            entries.firstOrNull { it.storedValue == value } ?: Off
    }
}

@Immutable
sealed interface QualityBadge {
    data object Uhd8k : QualityBadge
    data object Uhd4k : QualityBadge
    data object Qhd1440 : QualityBadge
    data object Hd1080 : QualityBadge
    data object Hd720 : QualityBadge
    data object Sd : QualityBadge
    data object DolbyVision : QualityBadge
    data object Hdr10Plus : QualityBadge
    data object Hdr10 : QualityBadge
    data object Hlg : QualityBadge
    data object DolbyAtmos : QualityBadge
    data object DtsX : QualityBadge
    data object TrueHd : QualityBadge
    data object DtsHd : QualityBadge
    data object Surround71 : QualityBadge
    data object Surround61 : QualityBadge
    data object Surround51 : QualityBadge
    data class FrameRate(val fps: Int) : QualityBadge

    val group: QualityBadgeGroup
        get() = when (this) {
            Uhd8k, Uhd4k, Qhd1440, Hd1080, Hd720, Sd -> QualityBadgeGroup.Resolution
            DolbyVision, Hdr10Plus, Hdr10, Hlg -> QualityBadgeGroup.DynamicRange
            DolbyAtmos, DtsX, TrueHd, DtsHd -> QualityBadgeGroup.Sound
            Surround71, Surround61, Surround51 -> QualityBadgeGroup.Channels
            is FrameRate -> QualityBadgeGroup.FrameRate
        }

    val isUltraHd: Boolean
        get() = this == Uhd8k || this == Uhd4k

    /** Full label split into primary name and optional smaller/lighter detail suffix. */
    val parts: Pair<String, String?>
        get() = when (this) {
            Uhd8k -> "8K" to "UHD"
            Uhd4k -> "4K" to "UHD"
            Qhd1440 -> "2K" to "1440p"
            Hd1080 -> "HD" to "1080p"
            Hd720 -> "HD" to "720p"
            Sd -> "SD" to null
            DolbyVision -> "Dolby Vision" to null
            Hdr10Plus -> "HDR10+" to null
            Hdr10 -> "HDR10" to null
            Hlg -> "HLG" to null
            DolbyAtmos -> "Dolby Atmos" to null
            DtsX -> "DTS:X" to null
            TrueHd -> "TrueHD" to null
            DtsHd -> "DTS-HD" to null
            Surround71 -> "7.1" to null
            Surround61 -> "6.1" to null
            Surround51 -> "5.1" to null
            is FrameRate -> fps.toString() to "FPS"
        }

    /** Compact text for small folder rows and poster corner chips; null hides the badge at small size. */
    val shortText: String?
        get() = when (this) {
            Uhd8k -> "8K"
            Uhd4k -> "4K"
            Qhd1440 -> "2K"
            Hd1080, Hd720 -> "HD"
            Sd -> "SD"
            DolbyVision -> "DV"
            Hdr10Plus -> "HDR10+"
            Hdr10 -> "HDR"
            Hlg -> "HLG"
            DolbyAtmos -> "Atmos"
            DtsX -> "DTS:X"
            TrueHd, DtsHd, Surround71, Surround61, Surround51, is FrameRate -> null
        }
}

object QualityBadgeRules {
    /**
     * Filters badges for display. When [output] is non-null (in the player), only the
     * primary dynamic-range badge is kept so HDR/SDR status applies to a single badge.
     */
    fun shown(badges: List<QualityBadge>, output: QualityOutput? = null): List<QualityBadge> {
        if (output == null) return badges
        var seenRange = false
        return badges.filter { badge ->
            if (badge.group == QualityBadgeGroup.DynamicRange) {
                if (seenRange) return@filter false
                seenRange = true
            }
            true
        }
    }

    /** At most two badges for compact rows: first resolution + first dynamic range. */
    fun compact(badges: List<QualityBadge>): List<QualityBadge> {
        val result = ArrayList<QualityBadge>(2)
        badges.firstOrNull { it.group == QualityBadgeGroup.Resolution }?.let(result::add)
        badges.firstOrNull { it.group == QualityBadgeGroup.DynamicRange }?.let(result::add)
        return result
    }

    /** Poster corner badges: only 4K/8K and HDR/DV dynamic range. */
    fun poster(badges: List<QualityBadge>): List<QualityBadge> =
        compact(badges).filter { it.isUltraHd || it.group == QualityBadgeGroup.DynamicRange }

    /** Fallback title for version rows when no quality badges are available. */
    fun plainTitle(badges: List<QualityBadge>, fileName: String): String? =
        if (badges.isEmpty()) fileName.ifBlank { "—" } else null

    /** Derives fallback badges from FileMetadata when explicit core badges are absent (e.g. sample fixtures). */
    fun fromMetadata(metadata: FileMetadata): List<QualityBadge> = buildList {
        val w = metadata.width ?: 0
        val h = metadata.height ?: 0
        when {
            w >= 7000 || h >= 4000 -> add(QualityBadge.Uhd8k)
            w >= 3200 || h >= 1800 -> add(QualityBadge.Uhd4k)
            w >= 2400 || h >= 1350 -> add(QualityBadge.Qhd1440)
            w >= 1700 || h >= 900 -> add(QualityBadge.Hd1080)
            w >= 1100 || h >= 600 -> add(QualityBadge.Hd720)
            w > 0 || h > 0 -> add(QualityBadge.Sd)
        }
        when (metadata.hdrFormat) {
            HdrFormat.DolbyVision -> add(QualityBadge.DolbyVision)
            HdrFormat.Hdr10Plus -> add(QualityBadge.Hdr10Plus)
            HdrFormat.Hdr10 -> add(QualityBadge.Hdr10)
            HdrFormat.Hlg -> add(QualityBadge.Hlg)
            HdrFormat.Sdr, null -> Unit
        }
        val codec = metadata.audioCodec?.lowercase().orEmpty()
        when {
            "atmos" in codec -> add(QualityBadge.DolbyAtmos)
            "dts:x" in codec || "dtsx" in codec -> add(QualityBadge.DtsX)
            "truehd" in codec -> add(QualityBadge.TrueHd)
            "dts-hd" in codec || "dtshd" in codec || "dts_hd" in codec -> add(QualityBadge.DtsHd)
        }
        val ch = metadata.audioChannels ?: 0
        when {
            ch >= 8 -> add(QualityBadge.Surround71)
            ch == 7 -> add(QualityBadge.Surround61)
            ch == 6 -> add(QualityBadge.Surround51)
        }
    }
}
