package io.github.veloxmediastudio.velox.ui.format

import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import kotlin.math.ceil

fun resolutionLabel(width: Int?, height: Int?): String? {
    if (width == null || height == null || width <= 0 || height <= 0) return null
    return when {
        width >= 3800 || height >= 2100 -> "4K"
        width >= 2500 || height >= 1400 -> "1440p"
        width >= 1900 || height >= 1000 -> "1080p"
        width >= 1200 || height >= 700 -> "720p"
        else -> "SD"
    }
}

fun hdrLabel(hdr: HdrFormat?, strings: FormatStrings): String? = when (hdr) {
    HdrFormat.DolbyVision -> strings.specDolbyVision
    HdrFormat.Hdr10 -> "HDR10"
    HdrFormat.Hdr10Plus -> "HDR10+"
    HdrFormat.Hlg -> "HLG"
    HdrFormat.Sdr, null -> null
}

fun channelLabel(channels: Int?, strings: FormatStrings): String? {
    if (channels == null || channels <= 0) return null
    return when (channels) {
        1 -> strings.channelMono
        2 -> strings.channelStereo
        6 -> "5.1"
        7 -> "6.1"
        8 -> "7.1"
        else -> strings.channelCount.argsStandalone(channels)
    }
}

private fun String.argsStandalone(vararg args: Any): String = String.format(java.util.Locale.ROOT, this, *args)

fun specLabels(metadata: FileMetadata, strings: FormatStrings): List<String> {
    val labels = mutableListOf<String>()
    resolutionLabel(metadata.width, metadata.height)?.let(labels::add)
    hdrLabel(metadata.hdrFormat, strings)?.let(labels::add)
    if (metadata.audioCodec?.lowercase() == "atmos") {
        labels.add(strings.specAtmos)
    } else {
        channelLabel(metadata.audioChannels, strings)?.let(labels::add)
    }
    return labels
}

/** Resolution plus HDR, or null when resolution is unknown so the file name is shown. */
fun versionTitle(metadata: FileMetadata, strings: FormatStrings): String? {
    val resolution = resolutionLabel(metadata.width, metadata.height) ?: return null
    val hdr = hdrLabel(metadata.hdrFormat, strings)
    return if (hdr == null) resolution else "$resolution $hdr"
}

/** Version title with the file name fallback when resolution and HDR are both unknown. */
fun versionTitle(metadata: FileMetadata, strings: FormatStrings, fileName: String): String =
    versionTitle(metadata, strings) ?: fileName

fun audioCodecLabel(codec: String?): String? {
    if (codec.isNullOrBlank()) return null
    return when (codec.lowercase()) {
        "atmos" -> "Dolby Atmos"
        "ac3" -> "AC-3"
        "eac3" -> "E-AC-3"
        "aac" -> "AAC"
        "dts" -> "DTS"
        "truehd" -> "TrueHD"
        "flac" -> "FLAC"
        else -> codec.uppercase()
    }
}

fun videoCodecLabel(codec: String?): String? {
    if (codec.isNullOrBlank()) return null
    return when (codec.lowercase()) {
        "hevc", "h265" -> "HEVC"
        "h264", "avc" -> "H.264"
        "av1" -> "AV1"
        "vp9" -> "VP9"
        else -> codec.uppercase()
    }
}

private fun isCjk(c: Char): Boolean {
    val code = c.code
    return code in 0x2E80..0x9FFF || code in 0xF900..0xFAFF ||
        code in 0x3040..0x30FF || code in 0xAC00..0xD7AF
}

fun titleUnitCount(text: String): Int {
    var units = 0.0
    for (ch in text) units += if (isCjk(ch)) 1.0 else 0.55
    return ceil(units).toInt()
}

fun titleFontSize(text: String, compact: Boolean): Int {
    val count = titleUnitCount(text)
    return when {
        count <= 2 -> if (compact) 85 else 95
        count <= 4 -> if (compact) 64 else 71
        count == 5 -> if (compact) 55 else 62
        count <= 10 -> if (compact) 47 else 53
        else -> if (compact) 36 else 44
    }
}
