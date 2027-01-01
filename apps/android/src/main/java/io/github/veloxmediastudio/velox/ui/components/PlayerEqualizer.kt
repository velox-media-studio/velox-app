package io.github.veloxmediastudio.velox.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.player.SoundRules
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors

/**
 * Interactive 10-band equalizer curve matching iOS `PlayerEqualizer`:
 * - Touching anywhere on the curve captures the drag immediately (does not scroll the parent panel).
 * - Fast horizontal sweeps linearly interpolate skipped bands to 0.5 dB steps.
 * - Snapping to 0 dB emits subtle haptic feedback.
 */
@Composable
fun PlayerEqualizer(
    gains: List<Double>,
    onChange: (List<Double>) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    val haptic = LocalHapticFeedback.current
    val latestGains by rememberUpdatedState(gains)
    val latestOnChange by rememberUpdatedState(onChange)
    var canvasSize by remember { mutableStateOf(IntSize.Zero) }

    Column(modifier = modifier.fillMaxWidth()) {
        Canvas(
            modifier = Modifier
                .fillMaxWidth()
                .height(128.dp)
                .padding(horizontal = 8.dp, vertical = 2.dp)
                .onSizeChanged { canvasSize = it }
                .pointerInput(Unit) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        down.consume()
                        var lastBand: Int? = null

                        fun applyPoint(pos: Offset) {
                            val w = canvasSize.width.toFloat()
                            val h = canvasSize.height.toFloat()
                            if (w <= 0f || h <= 0f) return
                            val band = SoundRules.bandAtShare(pos.x / w)
                            val gain = SoundRules.gainAtShare(pos.y / h)
                            val cur = latestGains
                            val wanted = SoundRules.dragged(cur, from = lastBand, toBand = band, gain = gain)
                            lastBand = band
                            if (gain == 0.0 && band in cur.indices && cur[band] != 0.0) {
                                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                            }
                            if (wanted != cur) {
                                latestOnChange(wanted)
                            }
                        }

                        applyPoint(down.position)
                        while (true) {
                            val event = awaitPointerEvent()
                            val change = event.changes.firstOrNull { it.id == down.id }
                            if (change == null || !change.pressed) {
                                change?.consume()
                                break
                            }
                            applyPoint(change.position)
                            change.consume()
                        }
                    }
                },
        ) {
            val w = size.width
            val h = size.height
            if (w <= 0f || h <= 0f || gains.isEmpty()) return@Canvas

            val points = gains.indices.map { i ->
                Offset(
                    x = SoundRules.shareOfBand(i) * w,
                    y = SoundRules.shareOfGain(gains[i]) * h,
                )
            }
            val first = points.first()
            val end = points.last()

            // 0 dB center line
            drawLine(
                color = Color.White.copy(alpha = 0.14f),
                start = Offset(0f, h / 2f),
                end = Offset(w, h / 2f),
                strokeWidth = 1.dp.toPx(),
            )

            // Smooth cubic curve across all 10 bands
            val line = Path().apply {
                moveTo(0f, first.y)
                lineTo(first.x, first.y)
                val reach = w * 14f / 320f
                for (i in 0 until points.lastIndex) {
                    val from = points[i]
                    val to = points[i + 1]
                    cubicTo(
                        from.x + reach, from.y,
                        to.x - reach, to.y,
                        to.x, to.y,
                    )
                }
                lineTo(w, end.y)
            }

            // Warm area fill beneath curve
            val area = Path().apply {
                addPath(line)
                lineTo(w, h)
                lineTo(0f, h)
                close()
            }
            drawPath(path = area, color = Color(0xFFFFD9A0).copy(alpha = 0.13f))
            drawPath(
                path = line,
                color = colors.lp,
                style = Stroke(width = 2.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
            )

            // Soft glow + cream handles at each band point
            val glowRadius = 8.dp.toPx()
            val dotRadius = 5.dp.toPx()
            for (pt in points) {
                drawCircle(color = Color(0xFFFFD9A0).copy(alpha = 0.25f), radius = glowRadius, center = pt)
                drawCircle(color = Color(0xFFFFF4DF), radius = dotRadius, center = pt)
            }
        }

        // Frequency axis labels ("31" .. "16k")
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 4.dp),
        ) {
            for (hz in SoundRules.BANDS) {
                Text(
                    text = SoundRules.shortName(hz),
                    color = colors.t3,
                    fontSize = 10.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}
