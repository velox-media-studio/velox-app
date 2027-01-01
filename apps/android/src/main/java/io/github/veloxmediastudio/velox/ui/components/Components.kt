package io.github.veloxmediastudio.velox.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxShapes
import io.github.veloxmediastudio.velox.ui.theme.VeloxSpace
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import io.github.veloxmediastudio.velox.ui.theme.glass

import android.graphics.Bitmap
import androidx.compose.foundation.Image
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.asImageBitmap
import io.github.veloxmediastudio.velox.core.ArtworkPipeline
import io.github.veloxmediastudio.velox.data.model.ImageRef

val LocalArtworkPipeline = staticCompositionLocalOf<ArtworkPipeline?> { null }

@Composable
fun rememberArtId(key: String?): Int {
    val context = LocalContext.current
    return remember(key) {
        if (key.isNullOrBlank() || key.startsWith("core:") || key.startsWith("file:")) 0
        else context.resources.getIdentifier(key, "drawable", context.packageName)
    }
}

@Composable
fun ArtImage(
    imageRef: ImageRef?,
    modifier: Modifier = Modifier,
    contentScale: ContentScale = ContentScale.Crop,
    alpha: Float = 1f,
    minWidthPx: Int = 360,
) {
    ArtImage(
        artKey = imageRef?.toKey(),
        modifier = modifier,
        contentScale = contentScale,
        alpha = alpha,
        minWidthPx = minWidthPx,
    )
}

@Composable
fun ArtImage(
    artKey: String?,
    modifier: Modifier = Modifier,
    contentScale: ContentScale = ContentScale.Crop,
    alpha: Float = 1f,
    minWidthPx: Int = 360,
) {
    val ref = remember(artKey) { ImageRef.fromKey(artKey) }
    val colors = LocalVeloxColors.current
    val placeholderBrush = remember(colors.rs, colors.g) { Brush.linearGradient(listOf(colors.rs, colors.g)) }
    when (ref) {
        is ImageRef.Asset -> {
            val id = rememberArtId(ref.name)
            if (id != 0) {
                Image(
                    painter = painterResource(id),
                    contentDescription = null,
                    modifier = modifier,
                    contentScale = contentScale,
                    alpha = alpha,
                )
            } else {
                Box(modifier = modifier.background(placeholderBrush))
            }
        }
        is ImageRef.Core, is ImageRef.LocalFile -> {
            val pipeline = LocalArtworkPipeline.current
            var bitmap by remember(ref, minWidthPx) { mutableStateOf<Bitmap?>(pipeline?.cached(ref, minWidthPx)) }
            LaunchedEffect(ref, minWidthPx, pipeline) {
                if (pipeline == null || bitmap != null) return@LaunchedEffect
                bitmap = pipeline.load(ref, minWidthPx)
                if (bitmap != null) return@LaunchedEffect
                pipeline.retrySignal.collect {
                    val loaded = pipeline.load(ref, minWidthPx)
                    if (loaded != null) {
                        bitmap = loaded
                        throw kotlinx.coroutines.CancellationException("artwork loaded")
                    }
                }
            }
            val bmp = bitmap
            if (bmp != null) {
                val imageBitmap = remember(bmp) { bmp.asImageBitmap() }
                Image(
                    bitmap = imageBitmap,
                    contentDescription = null,
                    modifier = modifier,
                    contentScale = contentScale,
                    alpha = alpha,
                )
            } else {
                Box(modifier = modifier.background(placeholderBrush))
            }
        }
        null -> {
            Box(modifier = modifier.background(placeholderBrush))
        }
    }
}

@Composable
fun TitleLockup(
    title: String,
    logoKey: String?,
    textColor: Color,
    textStyle: TextStyle,
    modifier: Modifier = Modifier,
    logoHeight: Dp = 64.dp,
    maxLines: Int = 3,
) {
    val logoId = rememberArtId(logoKey)
    if (logoId != 0) {
        Image(
            painter = painterResource(logoId),
            contentDescription = stringResource(R.string.title_image_label, title),
            modifier = modifier.height(logoHeight),
            alignment = Alignment.CenterStart,
            contentScale = ContentScale.Fit,
        )
    } else {
        Text(
            text = title,
            color = textColor,
            style = textStyle,
            maxLines = maxLines,
            overflow = TextOverflow.Ellipsis,
            modifier = modifier,
        )
    }
}

@Composable
fun CircleIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    size: Dp = VeloxSpace.touch,
    container: Shape = CircleShape,
    iconTint: Color? = null,
) {
    val colors = LocalVeloxColors.current
    Box(
        modifier = modifier
            .size(size)
            .glass(container)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics {
                this.contentDescription = contentDescription
                role = Role.Button
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = iconTint ?: colors.tx,
            modifier = Modifier.size(22.dp),
        )
    }
}

@Composable
fun BackButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    CircleIconButton(
        icon = Icons.AutoMirrored.Filled.ArrowBack,
        contentDescription = stringResource(R.string.cd_back),
        onClick = onClick,
        modifier = modifier,
    )
}

@Composable
fun GlassCard(
    modifier: Modifier = Modifier,
    shape: Shape = VeloxShapes.card,
    strong: Boolean = false,
    content: @Composable () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Box(
        modifier = modifier
            .clip(shape)
            .background(if (strong) colors.gl2 else colors.sf)
            .border(0.5.dp, colors.hl, shape),
    ) {
        content()
    }
}

@Composable
fun LoadingState(
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    Box(modifier.fillMaxSize().background(colors.g)) {
        Column(
            modifier = Modifier.align(Alignment.Center),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            CircularProgressIndicator(
                color = colors.lp,
                trackColor = colors.on,
                strokeWidth = 3.dp,
                modifier = Modifier.size(34.dp),
            )
            Text(
                text = stringResource(R.string.loading),
                color = colors.t2,
                style = VeloxType.body,
                textAlign = TextAlign.Center,
                modifier = Modifier.widthIn(max = 320.dp).padding(horizontal = 24.dp),
            )
        }
        BackButton(onClick = onBack, modifier = Modifier.align(Alignment.TopStart).padding(16.dp))
    }
}

@Composable
fun ErrorState(
    onBack: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    Box(modifier.fillMaxSize().background(colors.g)) {
        Column(
            modifier = Modifier.align(Alignment.Center).padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            Text(
                text = stringResource(R.string.load_error),
                color = colors.tx,
                style = VeloxType.sectionTitle,
                textAlign = TextAlign.Center,
            )
            Box(
                modifier = Modifier
                    .clip(VeloxShapes.pill)
                    .background(colors.lp)
                    .clickable(role = Role.Button, onClick = onRetry)
                    .padding(horizontal = 26.dp, vertical = 13.dp),
            ) {
                Text(
                    text = stringResource(R.string.retry),
                    color = PlayInk,
                    style = VeloxType.button,
                )
            }
        }
        BackButton(onClick = onBack, modifier = Modifier.align(Alignment.TopStart).padding(16.dp))
    }
}

@Composable
fun SectionTitle(text: String, modifier: Modifier = Modifier) {
    val colors = LocalVeloxColors.current
    Text(
        text = text,
        color = colors.tx,
        style = VeloxType.sectionTitle,
        modifier = modifier,
    )
}

@Composable
fun PillActionLabel(
    text: String,
    color: Color,
    modifier: Modifier = Modifier,
) {
    Text(text = text, color = color, style = VeloxType.small.copy(fontWeight = FontWeight.Medium), modifier = modifier)
}
