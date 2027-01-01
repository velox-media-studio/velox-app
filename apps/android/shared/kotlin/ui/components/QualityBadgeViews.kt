package io.github.veloxmediastudio.velox.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.model.QualityBadge
import io.github.veloxmediastudio.velox.data.model.QualityBadgeGroup
import io.github.veloxmediastudio.velox.data.model.QualityBadgeRules
import io.github.veloxmediastudio.velox.data.model.QualityOutput
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk

enum class QualityBadgeSize(
    val height: Dp,
    val radius: Dp,
    val horizontalPad: Dp,
    val fontSize: TextUnit,
    val spacing: Dp,
    val compactText: Boolean,
) {
    Large(height = 22.dp, radius = 5.dp, horizontalPad = 7.dp, fontSize = 12.sp, spacing = 6.dp, compactText = false),
    Medium(height = 18.dp, radius = 4.dp, horizontalPad = 6.dp, fontSize = 11.sp, spacing = 5.dp, compactText = false),
    Small(height = 15.dp, radius = 3.5.dp, horizontalPad = 5.dp, fontSize = 9.5.sp, spacing = 4.dp, compactText = true),
}

enum class QualityBadgeSurface {
    Page,
    Artwork,
    LightSelection,
}

private val LargeShape = RoundedCornerShape(5.dp)
private val MediumShape = RoundedCornerShape(4.dp)
private val SmallShape = RoundedCornerShape(3.5.dp)
private val PosterBadgeShape = RoundedCornerShape(3.5.dp)
private val PosterChipShape = RoundedCornerShape(2.5.dp)

private fun QualityBadgeSize.shape() = when (this) {
    QualityBadgeSize.Large -> LargeShape
    QualityBadgeSize.Medium -> MediumShape
    QualityBadgeSize.Small -> SmallShape
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun QualityBadges(
    badges: List<QualityBadge>,
    modifier: Modifier = Modifier,
    size: QualityBadgeSize = QualityBadgeSize.Large,
    surface: QualityBadgeSurface = QualityBadgeSurface.Page,
    output: QualityOutput? = null,
    maxCount: Int? = null,
) {
    val visible = remember(badges, output, size, maxCount) {
        val base = QualityBadgeRules.shown(badges, output).let { list ->
            if (size.compactText) list.filter { it.shortText != null } else list
        }
        if (maxCount != null && maxCount > 0) base.take(maxCount) else base
    }
    if (visible.isEmpty()) return

    val separator = stringResource(R.string.quality_separator)
    val descriptions = visible.map { badgeAccessibilityLabel(it, output) }
    val summaryDesc = descriptions.joinToString(separator)

    FlowRow(
        modifier = modifier.semantics(mergeDescendants = true) {
            contentDescription = summaryDesc
        },
        horizontalArrangement = Arrangement.spacedBy(size.spacing),
        verticalArrangement = Arrangement.spacedBy(size.spacing),
    ) {
        for (badge in visible) {
            QualityBadgePill(
                badge = badge,
                size = size,
                surface = surface,
                output = output,
            )
        }
    }
}

@Composable
private fun QualityBadgePill(
    badge: QualityBadge,
    size: QualityBadgeSize,
    surface: QualityBadgeSurface,
    output: QualityOutput?,
) {
    val colors = LocalVeloxColors.current
    val onArtwork = surface == QualityBadgeSurface.Artwork
    val isDarkStyle = onArtwork || colors.isDark
    val isHdrBadge = badge.group == QualityBadgeGroup.DynamicRange
    val isLitHdr = isHdrBadge && output == QualityOutput.Hdr
    val isConvertedSdr = isHdrBadge && output == QualityOutput.Sdr

    val shape = size.shape()
    val containerColor: Color
    val borderColor: Color?
    val inkColor: Color
    val detailInkColor: Color

    when {
        badge.isUltraHd -> {
            containerColor = if (isDarkStyle) Color(0xFFF3F1EC) else Color(0xFF1A191C)
            borderColor = null
            inkColor = if (isDarkStyle) Color(0xFF0A0A0C) else Color(0xFFF5F3EF)
            detailInkColor = inkColor.copy(alpha = 0.78f)
        }
        isLitHdr -> {
            containerColor = Color(0xFFFFD9A0)
            borderColor = null
            inkColor = PlayInk
            detailInkColor = PlayInk.copy(alpha = 0.8f)
        }
        else -> {
            containerColor = when {
                onArtwork -> Color(0x730A0A0C)
                surface == QualityBadgeSurface.LightSelection -> Color.Transparent
                colors.isDark -> Color(0x14FFFFFF)
                else -> Color(0x0D14120E)
            }
            borderColor = when {
                onArtwork -> Color(0x4DFFFFFF)
                colors.isDark -> Color(0x38FFFFFF)
                else -> Color(0x3314120E)
            }
            inkColor = when {
                isConvertedSdr -> if (isDarkStyle) Color(0xFFB0ACA4) else Color(0xFF6F6B64)
                onArtwork -> Color(0xFFF3F1EC)
                else -> colors.tx
            }
            detailInkColor = inkColor.copy(alpha = 0.72f)
        }
    }

    Row(
        modifier = Modifier
            .height(size.height)
            .clip(shape)
            .background(containerColor)
            .then(if (borderColor != null) Modifier.border(0.75.dp, borderColor, shape) else Modifier)
            .padding(horizontal = size.horizontalPad),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        if (size.compactText) {
            val short = badge.shortText ?: return@Row
            Text(
                text = short,
                color = inkColor,
                fontSize = size.fontSize,
                lineHeight = size.fontSize,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
            )
        } else {
            val (name, detail) = badge.parts
            Text(
                text = name,
                color = inkColor,
                fontSize = size.fontSize,
                lineHeight = size.fontSize,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
            )
            if (detail != null) {
                Text(
                    text = detail,
                    color = detailInkColor,
                    fontSize = (size.fontSize.value * 0.91f).sp,
                    lineHeight = size.fontSize,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                )
            }
            if (isConvertedSdr) {
                Text(
                    text = "→ SDR",
                    color = detailInkColor,
                    fontSize = (size.fontSize.value * 0.91f).sp,
                    lineHeight = size.fontSize,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                )
            }
        }
    }
}

/** Joined corner pill for Library wall posters showing 4K/8K and/or HDR marks. */
@Composable
fun PosterBadge(
    badges: List<QualityBadge>,
    modifier: Modifier = Modifier,
) {
    val shown = remember(badges) { QualityBadgeRules.poster(badges) }
    if (shown.isEmpty()) return

    val uhd = shown.firstOrNull { it.isUltraHd }
    val hdr = shown.firstOrNull { it.group == QualityBadgeGroup.DynamicRange }
    val separator = stringResource(R.string.quality_separator)
    val summaryDesc = shown.map { badgeAccessibilityLabel(it, output = null) }.joinToString(separator)

    Row(
        modifier = modifier
            .height(16.dp)
            .clip(PosterBadgeShape)
            .background(Color(0xCC0A0A0C))
            .padding(horizontal = 2.dp, vertical = 1.5.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = summaryDesc
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (uhd != null) {
            val label = uhd.shortText ?: uhd.parts.first
            Box(
                modifier = Modifier
                    .clip(PosterChipShape)
                    .background(Color(0xFFF3F1EC))
                    .padding(horizontal = 3.5.dp, vertical = 0.5.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    color = Color(0xFF0A0A0C),
                    fontSize = 9.sp,
                    lineHeight = 10.sp,
                    fontWeight = FontWeight.ExtraBold,
                    maxLines = 1,
                )
            }
        }
        if (hdr != null) {
            val label = hdr.shortText ?: hdr.parts.first
            Text(
                text = label,
                color = Color(0xFFFFD9A0),
                fontSize = 9.sp,
                lineHeight = 10.sp,
                fontWeight = FontWeight.Bold,
                maxLines = 1,
                modifier = Modifier.padding(end = 3.dp, start = if (uhd == null) 3.dp else 0.dp),
            )
        }
    }
}

@Composable
private fun badgeAccessibilityLabel(badge: QualityBadge, output: QualityOutput?): String {
    val base = when (badge) {
        QualityBadge.Uhd8k -> stringResource(R.string.quality_uhd8k)
        QualityBadge.Uhd4k -> stringResource(R.string.quality_uhd4k)
        QualityBadge.Qhd1440 -> stringResource(R.string.quality_qhd1440)
        QualityBadge.Hd1080 -> stringResource(R.string.quality_hd1080)
        QualityBadge.Hd720 -> stringResource(R.string.quality_hd720)
        QualityBadge.Sd -> stringResource(R.string.quality_sd)
        QualityBadge.DolbyVision -> stringResource(R.string.quality_dolby_vision)
        QualityBadge.Hdr10Plus -> "HDR10+"
        QualityBadge.Hdr10 -> "HDR10"
        QualityBadge.Hlg -> "HLG"
        QualityBadge.DolbyAtmos -> stringResource(R.string.quality_dolby_atmos)
        QualityBadge.DtsX -> "DTS:X"
        QualityBadge.TrueHd -> stringResource(R.string.quality_truehd)
        QualityBadge.DtsHd -> stringResource(R.string.quality_dtshd)
        QualityBadge.Surround71 -> stringResource(R.string.quality_channels, "7.1")
        QualityBadge.Surround61 -> stringResource(R.string.quality_channels, "6.1")
        QualityBadge.Surround51 -> stringResource(R.string.quality_channels, "5.1")
        is QualityBadge.FrameRate -> stringResource(R.string.quality_frame_rate, badge.fps)
    }
    if (badge.group == QualityBadgeGroup.DynamicRange && output != null) {
        return when (output) {
            QualityOutput.Hdr -> stringResource(R.string.quality_output_hdr, base)
            QualityOutput.Sdr -> stringResource(R.string.quality_output_sdr, base)
        }
    }
    return base
}
