package io.github.veloxmediastudio.velox.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.QualityOutput
import io.github.veloxmediastudio.velox.player.PlayerDetailsSnapshot
import io.github.veloxmediastudio.velox.ui.format.channelLabel
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxShapes
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import java.util.Locale

/**
 * Glass File Information card anchored under the player title matching iOS `PlayerInfoCard`.
 */
@Composable
fun PlayerInfoCard(
    details: PlayerDetailsSnapshot,
    bitrateHistory: List<Long>,
    screenShowsHdr: Boolean,
    hdrPassthrough: Boolean,
    hasAtmos: Boolean,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()

    val videoSummary = buildList {
        details.videoCodec?.takeIf { it.isNotBlank() }?.let { codec ->
            val profile = details.videoProfile?.takeIf { it.isNotBlank() }
            add(if (profile != null) "${codec.uppercase(Locale.ROOT)} $profile" else codec.uppercase(Locale.ROOT))
        }
        details.videoBitDepth?.takeIf { it > 0 }?.let { add(stringResource(R.string.player_info_bit_depth, it)) }
    }.joinToString(", ")

    val sizeSummary = if (details.videoWidth != null && details.videoHeight != null && details.videoWidth > 0 && details.videoHeight > 0) {
        "${details.videoWidth} × ${details.videoHeight}"
    } else ""

    val fpsSummary = details.videoFps?.takeIf { it > 0.0 }?.let {
        stringResource(R.string.player_info_fps_value, PlayerDetailsSnapshot.formatFps(it))
    }.orEmpty()

    val bitrateSummary = details.videoBitrateBps?.takeIf { it > 0L }?.let {
        PlayerDetailsSnapshot.formatBitrate(it)
    }.orEmpty()

    val rangeSummary = buildRangeSummary(details, screenShowsHdr, hdrPassthrough)

    val audioSummary = buildList {
        details.audioCodec?.takeIf { it.isNotBlank() }?.let { codec ->
            add(if (hasAtmos) "${codec.uppercase(Locale.ROOT)} · Dolby Atmos" else codec.uppercase(Locale.ROOT))
        }
        channelLabel(details.audioChannels, fmt)?.let(::add)
        if (details.isPlayedAsStereo) add(stringResource(R.string.player_info_stereo))
    }.joinToString(", ")

    val decoderSummary = when {
        details.hardwareDecoding == true -> {
            val hw = details.hardwareDecoder?.takeIf { it.isNotBlank() }
            if (hw != null) "${stringResource(R.string.player_info_hardware)}, $hw"
            else stringResource(R.string.player_info_hardware)
        }
        details.hardwareDecoding == false -> stringResource(R.string.player_info_software)
        else -> ""
    }

    val droppedSummary = details.droppedFrames?.takeIf { it >= 0L }?.toString().orEmpty()

    val fileSummary = buildList {
        details.container?.takeIf { it.isNotBlank() }?.let { add(it.uppercase(Locale.ROOT)) }
        details.fileSizeBytes?.takeIf { it > 0L }?.let { add(formatFileSize(it, fmt)) }
    }.joinToString(", ")

    GlassCard(
        strong = true,
        shape = VeloxShapes.panel,
        modifier = modifier.widthIn(min = 280.dp, max = 390.dp),
    ) {
        Column(
            modifier = Modifier
                .padding(16.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(R.string.player_info_title),
                    color = colors.tx,
                    style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold),
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = Icons.Default.Close,
                    contentDescription = stringResource(R.string.player_tag_close),
                    tint = colors.t2,
                    modifier = Modifier.size(20.dp).clickable(onClick = onDismiss),
                )
            }

            if (videoSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_video), videoSummary)
            if (sizeSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_resolution), sizeSummary)
            if (fpsSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_fps), fpsSummary)
            if (bitrateSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_bitrate), bitrateSummary)
            if (rangeSummary.isNotEmpty()) {
                val labelRes = if (details.isVideoHdr) R.string.player_info_hdr else R.string.player_info_range
                InfoPairRow(stringResource(labelRes), rangeSummary)
            }
            if (audioSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_audio), audioSummary)
            if (decoderSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_decoder), decoderSummary)
            if (droppedSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_dropped), droppedSummary)
            if (fileSummary.isNotEmpty()) InfoPairRow(stringResource(R.string.player_info_file), fileSummary)

            if (bitrateHistory.size >= 2) {
                BitrateSparkline(
                    samples = bitrateHistory,
                    lineColor = colors.lp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(34.dp)
                        .padding(top = 4.dp),
                )
            }
        }
    }
}

@Composable
private fun buildRangeSummary(
    details: PlayerDetailsSnapshot,
    screenShowsHdr: Boolean,
    hdrPassthrough: Boolean,
): String {
    val hdr = details.videoHdr ?: return ""
    if (hdr == HdrFormat.Sdr) return "SDR"
    val formatName = when (hdr) {
        HdrFormat.DolbyVision -> details.dolbyVisionProfile?.let { "Dolby Vision P$it" } ?: "Dolby Vision"
        HdrFormat.Hdr10Plus -> "HDR10+"
        HdrFormat.Hdr10 -> "HDR10"
        HdrFormat.Hlg -> "HLG"
        HdrFormat.Sdr -> "SDR"
    }
    val output = details.effectiveQualityOutput(screenShowsHdr, hdrPassthrough)
    val status = when (output) {
        QualityOutput.Hdr -> stringResource(R.string.player_info_direct)
        QualityOutput.Sdr -> {
            val base = stringResource(R.string.player_info_to_sdr)
            when {
                !screenShowsHdr -> stringResource(R.string.player_info_why, base, stringResource(R.string.player_info_no_screen))
                !hdrPassthrough -> stringResource(R.string.player_info_why, base, stringResource(R.string.player_info_turned_off))
                else -> base
            }
        }
        null -> null
    }
    return if (status != null) "$formatName · $status" else formatName
}

@Composable
private fun InfoPairRow(label: String, value: String) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Text(
            text = label,
            color = colors.t2,
            style = VeloxType.micro,
            modifier = Modifier.widthIn(min = 78.dp),
        )
        Text(
            text = value,
            color = colors.tx,
            style = VeloxType.micro.copy(fontWeight = FontWeight.Medium),
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun BitrateSparkline(
    samples: List<Long>,
    lineColor: Color,
    modifier: Modifier = Modifier,
) {
    Canvas(modifier = modifier) {
        if (samples.size < 2) return@Canvas
        val maxVal = samples.max().coerceAtLeast(1L).toFloat()
        val minVal = samples.min().coerceAtMost(samples.max()).toFloat()
        val span = (maxVal - minVal).coerceAtLeast(maxVal * 0.25f).coerceAtLeast(1f)
        val stepX = size.width / (samples.size - 1).coerceAtLeast(1).toFloat()
        val path = Path()
        samples.forEachIndexed { i, v ->
            val x = i * stepX
            val norm = ((v.toFloat() - minVal) / span).coerceIn(0f, 1f)
            val y = size.height - norm * (size.height - 4.dp.toPx()) - 2.dp.toPx()
            if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
        }
        drawPath(
            path = path,
            color = lineColor,
            style = Stroke(width = 1.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
        )
    }
}
