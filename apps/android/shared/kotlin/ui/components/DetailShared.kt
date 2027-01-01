package io.github.veloxmediastudio.velox.ui.components

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.KeyboardArrowDown
import io.github.veloxmediastudio.velox.ui.components.MoreHoriz
import androidx.compose.material.icons.filled.PlayArrow
import io.github.veloxmediastudio.velox.ui.components.Replay
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.BlurredEdgeTreatment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.painter.BitmapPainter
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.PlatformTextStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.libraryFileName
import io.github.veloxmediastudio.velox.data.libraryParentPath
import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.LibraryFile
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import io.github.veloxmediastudio.velox.ui.format.audioCodecLabel
import io.github.veloxmediastudio.velox.ui.format.channelLabel
import io.github.veloxmediastudio.velox.ui.format.formatDuration
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.hdrLabel
import io.github.veloxmediastudio.velox.ui.format.resolutionLabel
import io.github.veloxmediastudio.velox.ui.format.titleFontSize
import io.github.veloxmediastudio.velox.ui.format.videoCodecLabel
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxSpace
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import io.github.veloxmediastudio.velox.ui.theme.glass
import io.github.veloxmediastudio.velox.ui.theme.SampleGrid
import io.github.veloxmediastudio.velox.ui.theme.VeloxColors
import io.github.veloxmediastudio.velox.ui.theme.adjustedAmbientAlpha
import io.github.veloxmediastudio.velox.ui.theme.adjustedAmbientAlphaForViewport
import io.github.veloxmediastudio.velox.ui.theme.argbToRgb
import io.github.veloxmediastudio.velox.ui.theme.blendSrgb
import io.github.veloxmediastudio.velox.ui.theme.preferDarkStatusIcons
import io.github.veloxmediastudio.velox.ui.theme.relativeLuminance
import io.github.veloxmediastudio.velox.ui.theme.sampleGridAverageBand
import io.github.veloxmediastudio.velox.ui.theme.saturateArgb
import kotlin.math.roundToInt

private data class LogoDecision(val useLogo: Boolean, val image: ImageBitmap?, val tint: Color?)

@Composable
private fun analyzeLogo(logoKey: String?, background: Color, tint: Color): LogoDecision {
    val context = LocalContext.current
    val key = logoKey
    if (key.isNullOrBlank()) return LogoDecision(false, null, null)
    val id = remember(key) { context.resources.getIdentifier(key, "drawable", context.packageName) }
    if (id == 0) return LogoDecision(false, null, null)
    return remember(id, background, tint) {
        val bitmap = runCatching { BitmapFactory.decodeResource(context.resources, id) }.getOrNull()
            ?: return@remember LogoDecision(false, null, null)
        val w = bitmap.width
        val h = bitmap.height
        if (w <= 0 || h <= 0) return@remember LogoDecision(false, null, null)
        val pixels = IntArray(w * h)
        bitmap.getPixels(pixels, 0, w, 0, 0, w, h)
        var minX = w; var minY = h; var maxX = -1; var maxY = -1
        for (y in 0 until h) {
            val row = y * w
            for (x in 0 until w) {
                val pixel = pixels[row + x]
                if (((pixel ushr 24) and 0xFF) > 32) {
                    if (x < minX) minX = x
                    if (x > maxX) maxX = x
                    if (y < minY) minY = y
                    if (y > maxY) maxY = y
                }
            }
        }
        if (maxX < minX || maxY < minY) return@remember LogoDecision(false, null, null)
        val cropW = maxX - minX + 1
        val cropH = maxY - minY + 1
        var opaque = 0
        var sumR = 0L; var sumG = 0L; var sumB = 0L
        var minLum = 2.0; var maxLum = -1.0
        val stepX = maxOf(1, cropW / 48)
        val stepY = maxOf(1, cropH / 48)
        var y = minY
        while (y <= maxY) {
            var x = minX
            while (x <= maxX) {
                val pixel = pixels[y * w + x]
                if (((pixel ushr 24) and 0xFF) > 32) {
                    val r = (pixel shr 16) and 0xFF
                    val g = (pixel shr 8) and 0xFF
                    val b = pixel and 0xFF
                    sumR += r; sumG += g; sumB += b
                    opaque++
                    val lum = 0.2126 * r + 0.7152 * g + 0.0722 * b
                    if (lum < minLum) minLum = lum
                    if (lum > maxLum) maxLum = lum
                }
                x += stepX
            }
            y += stepY
        }
        if (opaque == 0) return@remember LogoDecision(false, null, null)
        val avg = Color((sumR / opaque).toInt(), (sumG / opaque).toInt(), (sumB / opaque).toInt())
        val lumBg1 = io.github.veloxmediastudio.velox.ui.theme.relativeLuminance(
            (background.red * 255).roundToInt(), (background.green * 255).roundToInt(), (background.blue * 255).roundToInt()
        )
        val lumFg = io.github.veloxmediastudio.velox.ui.theme.relativeLuminance(
            (avg.red * 255).roundToInt(), (avg.green * 255).roundToInt(), (avg.blue * 255).roundToInt()
        )
        val contrast = ((maxOf(lumBg1, lumFg) + 0.05) / (minOf(lumBg1, lumFg) + 0.05)).toFloat()
        val monochrome = (maxLum - minLum) < 18.0
        val useLogo = contrast >= 3f || monochrome
        if (!useLogo) return@remember LogoDecision(false, null, null)
        val cropped = Bitmap.createBitmap(bitmap, minX, minY, cropW, cropH)
        LogoDecision(true, cropped.asImageBitmap(), if (contrast >= 3f) null else tint)
    }
}

@Composable
fun HeroTitle(
    title: String,
    logoKey: String?,
    textColor: Color,
    compact: Boolean,
    backgroundForContrast: Color,
    modifier: Modifier = Modifier,
    maxLogoHeight: Dp? = null,
) {
    val decision = analyzeLogo(logoKey, backgroundForContrast, textColor)
    val density = LocalDensity.current
    val cappedScale = minOf(density.fontScale, 1.2f)
    val sizeDp = titleFontSize(title, compact) * cappedScale
    val lineHeightSp = (titleFontSize(title, compact) * cappedScale / density.fontScale * 1.16f).sp
    val lineHeightDp = (sizeDp * 1.16f).dp
    val glyphShift = (sizeDp * 0.1406f).dp
    if (decision.useLogo && decision.image != null) {
        val image = decision.image
        val aspect = image.width.toFloat() / image.height.toFloat().coerceAtLeast(1f)
        BoxWithConstraints(modifier.fillMaxWidth().height(lineHeightDp)) {
            val maxH = minOf((maxLogoHeight ?: if (compact) 88.dp else 100.dp) * cappedScale, lineHeightDp)
            val maxW = maxWidth * 0.8f
            val height = minOf(maxH, maxW / aspect)
            val width = minOf(maxW, height * aspect)
            Image(
                bitmap = image,
                contentDescription = stringResource(R.string.title_image_label, title),
                modifier = Modifier.size(width, height).align(Alignment.TopStart),
                contentScale = ContentScale.Fit,
                colorFilter = decision.tint?.let { ColorFilter.tint(it) },
            )
        }
    } else {
        val spValue = sizeDp / density.fontScale
        var lineCount by remember(title, compact, density.fontScale) { mutableIntStateOf(1) }
        Box(
            modifier = modifier
                .fillMaxWidth()
                .height(lineHeightDp * lineCount)
                .semantics { contentDescription = title },
        ) {
            Text(
                text = title,
                color = textColor,
                style = TextStyle(
                    fontWeight = FontWeight.Bold,
                    fontSize = spValue.sp,
                    lineHeight = lineHeightSp,
                    letterSpacing = (spValue * 0.02f).sp,
                    lineBreak = LineBreak.Heading,
                    lineHeightStyle = LineHeightStyle(
                        alignment = LineHeightStyle.Alignment.Center,
                        trim = LineHeightStyle.Trim.Both,
                    ),
                    platformStyle = PlatformTextStyle(includeFontPadding = false),
                ),
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
                onTextLayout = { result ->
                    if (result.lineCount != lineCount) lineCount = result.lineCount
                },
                modifier = Modifier
                    .wrapContentHeight(Alignment.Top, unbounded = true)
                    .drawWithContent {
                        translate(top = -glyphShift.toPx()) {
                            this@drawWithContent.drawContent()
                        }
                    }
                    .clearAndSetSemantics { },
            )
        }
    }
}

@Composable
private fun loadResourceBitmap(key: String?): Bitmap? {
    val context = LocalContext.current
    if (key.isNullOrBlank()) return null
    val id = remember(key) { context.resources.getIdentifier(key, "drawable", context.packageName) }
    if (id == 0) return null
    return remember(id) { runCatching { BitmapFactory.decodeResource(context.resources, id) }.getOrNull() }
}

private fun samplePixels(bitmap: Bitmap, width: Int = 32): List<Int> {
    if (bitmap.width <= 0 || bitmap.height <= 0) return emptyList()
    val targetW = minOf(width, bitmap.width).coerceAtLeast(1)
    val targetH = maxOf(1, (bitmap.height * targetW / bitmap.width.toFloat()).roundToInt())
    val scaled = if (bitmap.width == targetW && bitmap.height == targetH) bitmap
        else Bitmap.createScaledBitmap(bitmap, targetW, targetH, true)
    val pixels = IntArray(scaled.width * scaled.height)
    scaled.getPixels(pixels, 0, scaled.width, 0, 0, scaled.width, scaled.height)
    return pixels.toList()
}

@Composable
fun rememberSampleGrid(artKey: String?): SampleGrid? {
    val bitmap = loadResourceBitmap(artKey) ?: return null
    return remember(bitmap) {
        val w = 16
        val h = maxOf(1, bitmap.height * w / maxOf(1, bitmap.width))
        val scaled = Bitmap.createScaledBitmap(bitmap, w, h, true)
        val pixels = IntArray(w * h)
        scaled.getPixels(pixels, 0, w, 0, 0, w, h)
        SampleGrid(w, h, pixels.map { p ->
            io.github.veloxmediastudio.velox.ui.theme.RgbColor((p shr 16) and 0xFF, (p shr 8) and 0xFF, p and 0xFF)
        })
    }
}

private fun interpolateStops(f: Float, vararg stops: Pair<Float, Float>): Float {
    val x = f.coerceIn(0f, 1f)
    if (x <= stops.first().first) return stops.first().second
    for (i in 0 until stops.size - 1) {
        val (x0, y0) = stops[i]
        val (x1, y1) = stops[i + 1]
        if (x <= x1) {
            val t = if (x1 == x0) 0f else (x - x0) / (x1 - x0)
            return y0 + (y1 - y0) * t
        }
    }
    return stops.last().second
}

private fun composeColorToRgb(color: Color): io.github.veloxmediastudio.velox.ui.theme.RgbColor =
    io.github.veloxmediastudio.velox.ui.theme.RgbColor(
        (color.red * 255f).roundToInt().coerceIn(0, 255),
        (color.green * 255f).roundToInt().coerceIn(0, 255),
        (color.blue * 255f).roundToInt().coerceIn(0, 255),
    )

private data class SampledBitmap(val width: Int, val height: Int, val pixels: List<Int>)

/** Blurred poster backdrop behind a phone page that only has a poster. */
@Composable
fun PhonePosterBackdrop(
    artKey: String?,
    modifier: Modifier = Modifier,
) {
    val bitmap = loadResourceBitmap(artKey) ?: return
    val saturation = remember { ColorMatrix().apply { setToSaturation(1.4f) } }
    Box(
        modifier
            .fillMaxWidth()
            .height(480.dp)
            .offset(y = (-60).dp)
            .clipToBounds(),
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Image(
                painter = BitmapPainter(bitmap.asImageBitmap()),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                colorFilter = ColorFilter.colorMatrix(saturation),
                modifier = Modifier
                    .fillMaxSize()
                    .graphicsLayer { alpha = 0.55f }
                    .blur(46.dp, BlurredEdgeTreatment.Unbounded)
                    .drawWithContent {
                        drawContent()
                        drawRect(
                            brush = Brush.verticalGradient(
                                0f to Color.Black,
                                0.45f to Color.Black,
                                0.88f to Color.Transparent,
                            ),
                            blendMode = BlendMode.DstIn,
                        )
                    },
            )
        } else {
            val small = remember(bitmap) {
                val w = 32
                val h = maxOf(1, bitmap.height * w / maxOf(1, bitmap.width))
                Bitmap.createScaledBitmap(bitmap, w, h, true)
            }
            Image(
                bitmap = small.asImageBitmap(),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                colorFilter = ColorFilter.colorMatrix(saturation),
                modifier = Modifier.fillMaxSize().graphicsLayer { alpha = 0.55f },
            )
        }
    }
}

@Composable
fun PhoneAmbientBackground(
    artKey: String?,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    val baseRgb = argbToRgb(
        android.graphics.Color.argb(
            255,
            (colors.g.red * 255).roundToInt(),
            (colors.g.green * 255).roundToInt(),
            (colors.g.blue * 255).roundToInt(),
        ),
    )
    val bitmap = loadResourceBitmap(artKey)
    if (bitmap == null) {
        Box(modifier.fillMaxSize().background(colors.g))
        return
    }
    val sampled = remember(bitmap) {
        val w = 32
        val h = maxOf(1, bitmap.height * w / maxOf(1, bitmap.width))
        val scaled = Bitmap.createScaledBitmap(bitmap, w, h, true)
        val pixels = IntArray(w * h)
        scaled.getPixels(pixels, 0, w, 0, 0, w, h)
        SampledBitmap(w, h, pixels.toList())
    }
    val maxAlpha = if (colors.isDark) 0.5f else 0.3f
    val saturation = remember {
        ColorMatrix().apply { setToSaturation(1.7f) }
    }
    BoxWithConstraints(modifier.fillMaxSize().clipToBounds()) {
        val bigW = maxWidth + 180.dp
        val bigH = maxHeight + 180.dp
        val alpha = remember(sampled, colors.g, colors.isDark, bigW, bigH) {
            val saturated = sampled.pixels.map { saturateArgb(it, 1.7f) }
            adjustedAmbientAlphaForViewport(
                saturated, sampled.width, sampled.height,
                bigW.value, bigH.value, baseRgb, colors.isDark, maxAlpha,
            )
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            Image(
                painter = BitmapPainter(bitmap.asImageBitmap()),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                colorFilter = ColorFilter.colorMatrix(saturation),
                alpha = alpha,
                modifier = Modifier
                    .align(Alignment.Center)
                    .requiredSize(bigW, bigH)
                    .blur(64.dp, BlurredEdgeTreatment.Unbounded),
            )
        } else {
            val small = remember(bitmap) {
                val w = 32
                val h = maxOf(1, bitmap.height * w / maxOf(1, bitmap.width))
                Bitmap.createScaledBitmap(bitmap, w, h, true)
            }
            Image(
                bitmap = small.asImageBitmap(),
                contentDescription = null,
                contentScale = ContentScale.Crop,
                colorFilter = ColorFilter.colorMatrix(saturation),
                alpha = alpha,
                filterQuality = FilterQuality.Low,
                modifier = Modifier.align(Alignment.Center).requiredSize(bigW, bigH),
            )
        }
    }
}

@Composable
fun PhoneHeroImage(
    artKey: String?,
    height: Dp,
    scrollPx: Int = 0,
    modifier: Modifier = Modifier,
    fallbackArtKey: String? = null,
    scrollProvider: (() -> Int)? = null,
) {
    val colors = LocalVeloxColors.current
    val key = artKey ?: fallbackArtKey
    if (key == null) {
        Box(modifier.fillMaxWidth().height(height).background(
            Brush.verticalGradient(listOf(colors.rs.copy(alpha = 0.75f), colors.g.copy(alpha = 0f)))
        ))
        return
    }
    Box(
        modifier
            .fillMaxWidth()
            .height(height)
            .clipToBounds(),
    ) {
        Box(
            Modifier
                .fillMaxSize()
                .graphicsLayer {
                    val current = scrollProvider?.invoke() ?: scrollPx
                    translationY = current * 0.28f
                }
                .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)
                .drawWithContent {
                    drawContent()
                    drawRect(
                        brush = Brush.verticalGradient(
                            0f to Color.Black,
                            0.62f to Color.Black,
                            1f to Color.Transparent,
                        ),
                        blendMode = BlendMode.DstIn,
                    )
                },
        ) {
            ArtImage(key, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        }
        if (colors.isDark) {
            Box(
                Modifier.fillMaxSize().background(
                    Brush.verticalGradient(
                        0f to colors.g.copy(alpha = 0.42f),
                        0.22f to colors.g.copy(alpha = 0f),
                        0.46f to colors.g.copy(alpha = 0f),
                        0.78f to colors.g.copy(alpha = 0.5f),
                        1f to colors.g.copy(alpha = 0f),
                    ),
                ),
            )
        } else {
            Box(
                Modifier.fillMaxSize().background(
                    Brush.verticalGradient(
                        0f to Color(0xFF0A0A0C).copy(alpha = 0.5f),
                        0.34f to Color(0xFF0A0A0C).copy(alpha = 0f),
                    ),
                ),
            )
            Box(
                Modifier.fillMaxSize().background(
                    Brush.verticalGradient(
                        0f to colors.g.copy(alpha = 0f),
                        0.46f to colors.g.copy(alpha = 0f),
                        0.78f to colors.g.copy(alpha = 0.5f),
                        1f to colors.g.copy(alpha = 0f),
                    ),
                ),
            )
        }
    }
}

@Composable
fun PhoneStatusScrim(scrollPx: Int, modifier: Modifier = Modifier) {
    val colors = LocalVeloxColors.current
    val statusTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val show = scrollPx > 0
    if (!show) return
    val total = statusTop + 68.dp
    val fadeStart = if (total > 0.dp) ((total - 24.dp) / total).coerceIn(0f, 1f) else 0f
    Box(
        modifier
            .fillMaxWidth()
            .height(total)
            .background(
                Brush.verticalGradient(
                    0f to colors.g,
                    fadeStart to colors.g,
                    1f to colors.g.copy(alpha = 0f),
                ),
            ),
    )
}

@Composable
fun PhoneScrollStatus(
    scrolled: Boolean,
    hasImageBehind: Boolean,
) {
    val colors = LocalVeloxColors.current
    val statusDark = when {
        colors.isDark -> true
        hasImageBehind && !scrolled -> true
        else -> false
    }
    io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance(darkBackground = statusDark)
}

@Composable
fun PlayButton(
    label: String,
    enabled: Boolean,
    isTablet: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    onLongClick: (() -> Unit)? = null,
    onLongClickLabel: String? = null,
    fillWidth: Boolean = true,
    icon: ImageVector = Icons.Default.PlayArrow,
) {
    val colors = LocalVeloxColors.current
    val shape = RoundedCornerShape(VeloxRadii.pill)
    val brush = if (isTablet) {
        androidx.compose.ui.graphics.SolidColor(if (enabled) colors.lp else colors.rs)
    } else {
        Brush.verticalGradient(
            listOf(
                if (enabled) Color(0xFFFFE6BF) else colors.rs,
                if (enabled) Color(0xFFFFCB80) else colors.rs,
            ),
        )
    }
    val contentColor = if (enabled) PlayInk else colors.dm
    Box(modifier) {
        if (enabled && !isTablet) {
            Box(
                Modifier
                    .matchParentSize()
                    .offset(y = 10.dp)
                    .blur(34.dp, BlurredEdgeTreatment.Unbounded)
                    .background(Color(0x4DFFC46E), shape),
            )
        }
        val clickModifier = if (enabled) {
            if (onLongClick != null) {
                Modifier.combinedClickable(
                    role = Role.Button,
                    onClick = onClick,
                    onLongClick = onLongClick,
                    onLongClickLabel = onLongClickLabel,
                )
            } else {
                Modifier.clickable(role = Role.Button, onClick = onClick)
            }
        } else {
            Modifier.semantics {
                role = Role.Button
                contentDescription = label
            }
        }
        Row(
            modifier = (if (fillWidth) Modifier.fillMaxWidth() else Modifier.widthIn(min = 240.dp))
                .heightIn(min = VeloxSpace.playHeight)
                .clip(shape)
                .background(brush)
                .then(clickModifier)
                .padding(horizontal = 22.dp, vertical = 13.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = contentColor,
                modifier = Modifier.size(22.dp),
            )
            Spacer(Modifier.width(8.dp))
            Text(
                text = label,
                color = contentColor,
                style = VeloxType.button,
                textAlign = TextAlign.Center,
                maxLines = 3,
                modifier = Modifier.weight(1f, fill = false),
            )
        }
    }
}

private data class ActionSpec(
    val icon: ImageVector,
    val label: String,
    val onClick: () -> Unit,
    val enabled: Boolean = true,
    val show: Boolean = true,
)

@Composable
fun ActionButtons(
    isTablet: Boolean,
    modifier: Modifier = Modifier,
    showFromBeginning: Boolean = false,
    onFromBeginning: (() -> Unit)? = null,
    watched: Boolean = false,
    saving: Boolean = false,
    onToggleWatched: () -> Unit = {},
    onMore: () -> Unit = {},
) {
    val colors = LocalVeloxColors.current
    val actions = buildList {
        if (showFromBeginning && onFromBeginning != null) {
            add(ActionSpec(Icons.Default.Replay, stringResource(R.string.play_from_beginning), onFromBeginning))
        }
        add(ActionSpec(
            Icons.Default.Check,
            stringResource(if (watched) R.string.mark_unwatched else R.string.mark_watched),
            onToggleWatched,
            enabled = !saving,
        ))
        add(ActionSpec(Icons.Default.MoreHoriz, stringResource(R.string.more), onMore))
    }
    Row(
        modifier = if (isTablet) {
            modifier.padding(top = 14.dp)
        } else {
            modifier.fillMaxWidth().padding(top = 14.dp)
        },
        horizontalArrangement = if (isTablet) Arrangement.spacedBy(16.dp) else Arrangement.SpaceEvenly,
    ) {
        actions.forEach { action ->
            if (!action.show) return@forEach
            val itemModifier = if (isTablet) Modifier.widthIn(min = 52.dp) else Modifier.weight(1f)
            Column(
                modifier = itemModifier
                    .clip(RoundedCornerShape(12.dp))
                    .clickable(
                        enabled = action.enabled,
                        role = Role.Button,
                        onClick = action.onClick,
                    )
                    .semantics {
                        contentDescription = action.label
                        role = Role.Button
                    }
                    .padding(vertical = 6.dp, horizontal = if (isTablet) 0.dp else 4.dp),
                horizontalAlignment = if (isTablet) Alignment.Start else Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(
                    imageVector = action.icon,
                    contentDescription = null,
                    tint = if (action.enabled) colors.t2 else colors.dm.copy(alpha = 0.6f),
                    modifier = Modifier.size(22.dp),
                )
                Text(
                    text = action.label,
                    color = if (action.enabled) colors.t2 else colors.dm.copy(alpha = 0.6f),
                    style = VeloxType.tiny,
                    textAlign = if (isTablet) TextAlign.Start else TextAlign.Center,
                    maxLines = 3,
                )
            }
        }
    }
}

@Composable
fun SynopsisText(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    var expanded by remember(text) { mutableStateOf(false) }
    var canExpand by remember(text) { mutableStateOf(false) }
    Box(modifier.fillMaxWidth()) {
        Text(
            text = text,
            color = color,
            style = VeloxType.body,
            maxLines = if (expanded) Int.MAX_VALUE else 5,
            overflow = TextOverflow.Ellipsis,
            onTextLayout = { result ->
                if (!expanded) canExpand = result.hasVisualOverflow
            },
            modifier = Modifier.fillMaxWidth(),
        )
        if (canExpand && !expanded) {
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .background(colors.g.copy(alpha = 0.86f), RoundedCornerShape(6.dp))
                    .clickable(role = Role.Button) { expanded = true }
                    .padding(horizontal = 6.dp, vertical = 4.dp),
            ) {
                Text(
                    text = stringResource(R.string.synopsis_more),
                    color = colors.lpt,
                    style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                )
            }
        }
    }
}

@Composable
fun GlassInfoCard(
    modifier: Modifier = Modifier,
    backdropKey: String? = null,
    blurBackdrop: Boolean = false,
    darkPanel: Boolean = false,
    solid: Boolean = false,
    shape: Shape = RoundedCornerShape(VeloxRadii.panel),
    content: @Composable () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val api31 = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
    val density = LocalDensity.current
    val configuration = LocalConfiguration.current
    var rootPos by remember { mutableStateOf(Offset.Zero) }
    val panelColor = when {
        solid -> colors.sf
        darkPanel -> Color(0xFF1C1C21).copy(alpha = if (api31) 0.7f else 0.94f)
        api31 -> colors.gl
        else -> colors.gl.copy(alpha = 0.94f)
    }
    Box(
        modifier = modifier
            .clip(shape)
            .onGloballyPositioned { rootPos = it.positionInRoot() },
    ) {
        if (blurBackdrop && api31 && backdropKey != null) {
            val wPx = with(density) { configuration.screenWidthDp.dp.toPx() }
            val hPx = with(density) { configuration.screenHeightDp.dp.toPx() }
            Box(Modifier.matchParentSize()) {
                Box(
                    Modifier
                        .requiredSize(with(density) { wPx.toDp() }, with(density) { hPx.toDp() })
                        .offset { IntOffset(-rootPos.x.roundToInt(), -rootPos.y.roundToInt()) }
                        .blur(28.dp, BlurredEdgeTreatment.Unbounded),
                ) {
                    ArtImage(backdropKey, Modifier.fillMaxSize())
                }
            }
        }
        Box(Modifier.matchParentSize().background(panelColor))
        if (!blurBackdrop && !solid) {
            Box(Modifier.matchParentSize().border(0.5.dp, colors.gh, shape))
        }
        content()
    }
}

@Composable
fun MoreMenuOverlay(
    title: String,
    isTablet: Boolean,
    onDismiss: () -> Unit,
    onFileInfo: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    BackHandler(onBack = onDismiss)
    Box(Modifier.fillMaxSize().clickable(
        interactionSource = null,
        indication = null,
        onClick = onDismiss,
    )) {
        Box(
            Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.42f)),
        )
        val panelModifier = if (isTablet) {
            Modifier
                .align(Alignment.Center)
                .widthIn(max = 360.dp)
                .fillMaxWidth(0.4f)
                .clip(RoundedCornerShape(VeloxRadii.menu))
                .background(colors.sh)
                .border(0.5.dp, colors.gh, RoundedCornerShape(VeloxRadii.menu))
                .clickable(interactionSource = null, indication = null) {}
        } else {
            Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .padding(top = 64.dp)
                .clip(RoundedCornerShape(topStart = 32.dp, topEnd = 32.dp))
                .background(colors.sh)
                .border(0.5.dp, colors.gh, RoundedCornerShape(topStart = 32.dp, topEnd = 32.dp))
                .clickable(interactionSource = null, indication = null) {}
        }
        Column(
            modifier = panelModifier.navigationBarsPadding().padding(horizontal = 20.dp, vertical = 20.dp),
        ) {
            Text(text = title, color = colors.tx, style = VeloxType.sectionTitle)
            Spacer(Modifier.height(10.dp))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 52.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .clickable(role = Role.Button, onClick = onFileInfo)
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = stringResource(R.string.more_file_info),
                    color = colors.tx,
                    style = VeloxType.rowTitle,
                )
            }
        }
    }
}

data class FileInfoRow(val label: String, val value: String)

data class FileInfoData(
    val fileName: String,
    val rows: List<FileInfoRow>,
)

@Composable
private fun stringRes(kind: String): String = when (kind) {
    "location" -> stringResource(R.string.file_info_location)
    "size" -> stringResource(R.string.file_info_size)
    "duration" -> stringResource(R.string.file_info_duration)
    "video" -> stringResource(R.string.file_info_video)
    "audio" -> stringResource(R.string.file_info_audio)
    else -> ""
}

@Composable
fun buildFileInfo(file: LibraryFile?, sourceName: String?, strings: FormatStrings): FileInfoData? {
    if (file == null) return null
    val meta = file.metadata
    val rows = mutableListOf<FileInfoRow>()
    val parent = libraryParentPath(file.locator)
    val location = listOfNotNull(
        sourceName?.takeIf { it.isNotBlank() },
        parent.takeIf { it.isNotBlank() },
    ).joinToString(" / ")
    if (location.isNotBlank()) rows += FileInfoRow(stringRes("location"), location)
    val size = if (meta.sizeBytes > 0) formatFileSize(meta.sizeBytes, strings) else ""
    if (size.isNotBlank()) rows += FileInfoRow(stringRes("size"), size)
    val duration = formatDuration(meta.durationMs, strings)
    if (duration.isNotBlank()) rows += FileInfoRow(stringRes("duration"), duration)
    val videoParts = listOfNotNull(
        resolutionLabel(meta.width, meta.height),
        videoCodecLabel(meta.videoCodec),
        hdrLabel(meta.hdrFormat, strings),
    )
    if (videoParts.isNotEmpty()) rows += FileInfoRow(stringRes("video"), videoParts.joinToString(" · "))
    val audioParts = buildList {
        audioCodecLabel(meta.audioCodec)?.let(::add)
        if (meta.audioCodec?.lowercase() == "atmos") add(strings.specAtmos)
        else channelLabel(meta.audioChannels, strings)?.let(::add)
    }
    if (audioParts.isNotEmpty()) rows += FileInfoRow(stringRes("audio"), audioParts.joinToString(" · "))
    return FileInfoData(libraryFileName(file.locator), rows)
}

@Composable
fun FileInfoOverlay(
    data: FileInfoData?,
    isTablet: Boolean,
    onDismiss: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    BackHandler(onBack = onDismiss)
    Box(Modifier.fillMaxSize()) {
        Box(
            Modifier
                .fillMaxSize()
                .background(Color.Black.copy(alpha = 0.42f))
                .clickable(interactionSource = null, indication = null, onClick = onDismiss),
        )
        val shape = if (isTablet) RoundedCornerShape(30.dp)
        else RoundedCornerShape(topStart = 32.dp, topEnd = 32.dp)
        val panelModifier = if (isTablet) {
            Modifier
                .align(Alignment.Center)
                .widthIn(max = 560.dp)
                .fillMaxWidth(0.62f)
                .clip(shape)
                .background(colors.sh)
                .border(0.5.dp, colors.gh, shape)
        } else {
            Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .padding(top = 64.dp)
                .clip(shape)
                .background(colors.sh)
                .border(0.5.dp, colors.gh, shape)
        }
        Column(
            modifier = panelModifier
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .clickable(interactionSource = null, indication = null) {}
                .padding(horizontal = 22.dp, vertical = 20.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = stringResource(R.string.more_file_info),
                    color = colors.tx,
                    style = VeloxType.sectionTitle,
                    modifier = Modifier.weight(1f),
                )
                CircleIconButton(
                    icon = Icons.Default.Close,
                    contentDescription = stringResource(R.string.cd_close),
                    onClick = onDismiss,
                )
            }
            if (data == null) return@Column
            Spacer(Modifier.height(8.dp))
            Text(
                text = data.fileName,
                color = colors.tx,
                style = VeloxType.rowTitle,
                modifier = Modifier.fillMaxWidth(),
            )
            Spacer(Modifier.height(14.dp))
            data.rows.forEach { row ->
                Row(
                    modifier = Modifier.fillMaxWidth().padding(vertical = 7.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Text(
                        text = row.label,
                        color = colors.dm,
                        style = VeloxType.small,
                        modifier = Modifier.width(78.dp),
                    )
                    Text(
                        text = row.value,
                        color = colors.tx,
                        style = VeloxType.small,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}
