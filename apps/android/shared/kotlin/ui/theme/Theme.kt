package io.github.veloxmediastudio.velox.ui.theme

import android.app.Activity
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat

@Immutable
data class VeloxColors(
    val g: Color,
    val gr: Color,
    val sf: Color,
    val rs: Color,
    val hl: Color,
    val tx: Color,
    val t2: Color,
    val dm: Color,
    val ft: Color,
    val lp: Color,
    val lpt: Color,
    val lpf: Color,
    val knob: Color,
    val ok: Color,
    val gl: Color,
    val gl2: Color,
    val gh: Color,
    val on: Color,
    val sgb: Color,
    val sgo: Color,
    val sh: Color,
    val sh2: Color,
    val hv: Color,
    val isDark: Boolean,
) {
    val t3: Color get() = ft
}

val LocalVeloxColors = staticCompositionLocalOf { VeloxDarkColors }

/** Shared immutable shapes to avoid per-item RoundedCornerShape allocations in lazy lists. */
object VeloxShapes {
    val poster: Shape = RoundedCornerShape(VeloxRadii.poster)
    val thumb: Shape = RoundedCornerShape(VeloxRadii.thumb)
    val card: Shape = RoundedCornerShape(VeloxRadii.card)
    val panel: Shape = RoundedCornerShape(VeloxRadii.panel)
    val menu: Shape = RoundedCornerShape(VeloxRadii.menu)
    val pill: Shape = RoundedCornerShape(VeloxRadii.pill)
    val segment: Shape = RoundedCornerShape(VeloxRadii.segment)
    val small: Shape = RoundedCornerShape(VeloxRadii.small)
    val bar: Shape = RoundedCornerShape(VeloxRadii.bar)
}

val VeloxTypography = Typography(
    titleLarge = VeloxType.sectionTitle,
    bodyMedium = VeloxType.body,
    labelMedium = VeloxType.small,
)

private val VeloxDarkScheme = darkColorScheme(
    primary = VeloxDarkColors.lp,
    onPrimary = PlayInk,
    primaryContainer = VeloxDarkColors.rs,
    onPrimaryContainer = VeloxDarkColors.tx,
    secondary = VeloxDarkColors.lpf,
    onSecondary = PlayInk,
    secondaryContainer = VeloxDarkSecondaryContainer,
    onSecondaryContainer = VeloxDarkColors.lp,
    background = VeloxDarkColors.g,
    onBackground = VeloxDarkColors.tx,
    surface = VeloxDarkColors.sf,
    onSurface = VeloxDarkColors.tx,
    surfaceVariant = VeloxDarkColors.rs,
    onSurfaceVariant = VeloxDarkColors.t2,
    surfaceContainer = VeloxDarkColors.sf,
    surfaceContainerLow = VeloxDarkColors.g,
    surfaceContainerHigh = VeloxDarkColors.rs,
    outline = VeloxDarkColors.ft,
    error = VeloxDarkError,
)

private val VeloxLightScheme = lightColorScheme(
    primary = VeloxLightColors.lpf,
    onPrimary = PlayInk,
    primaryContainer = VeloxLightColors.rs,
    onPrimaryContainer = VeloxLightColors.tx,
    secondary = VeloxLightColors.lpf,
    onSecondary = PlayInk,
    secondaryContainer = VeloxLightSecondaryContainer,
    onSecondaryContainer = VeloxLightColors.lpt,
    background = VeloxLightColors.g,
    onBackground = VeloxLightColors.tx,
    surface = VeloxLightColors.sf,
    onSurface = VeloxLightColors.tx,
    surfaceVariant = VeloxLightColors.rs,
    onSurfaceVariant = VeloxLightColors.t2,
    surfaceContainer = VeloxLightColors.sf,
    surfaceContainerLow = VeloxLightColors.g,
    surfaceContainerHigh = VeloxLightColors.rs,
    outline = VeloxLightColors.ft,
    error = VeloxLightError,
)

@Composable
fun VeloxTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val colors = if (darkTheme) VeloxDarkColors else VeloxLightColors
    val scheme = if (darkTheme) VeloxDarkScheme else VeloxLightScheme
    CompositionLocalProvider(LocalVeloxColors provides colors) {
        MaterialTheme(colorScheme = scheme, typography = VeloxTypography, content = content)
    }
}

@Composable
fun VeloxThemeColors(): VeloxColors = LocalVeloxColors.current

@Composable
fun Modifier.glass(
    shape: Shape = VeloxShapes.panel,
    strong: Boolean = false,
): Modifier {
    val c = LocalVeloxColors.current
    return this
        .clip(shape)
        .background(if (strong) c.gl2 else c.gl)
        .border(0.5.dp, c.gh, shape)
}

@Composable
fun SystemBarAppearance(darkBackground: Boolean) {
    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            WindowCompat.getInsetsController(window, view).apply {
                isAppearanceLightStatusBars = !darkBackground
                isAppearanceLightNavigationBars = !darkBackground
            }
        }
    }
}
