package io.github.veloxmediastudio.velox.ui.theme

import android.app.Activity
import androidx.compose.foundation.border
import androidx.compose.foundation.background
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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.view.WindowCompat
import androidx.compose.animation.core.CubicBezierEasing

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

val VeloxDarkColors = VeloxColors(
    g = Color(0xFF0A0A0C),
    gr = Color(0xFF0A0A0C),
    sf = Color(0xFF161619),
    rs = Color(0xFF232328),
    hl = Color(0x1AFFFFFF),
    tx = Color(0xFFF3F1EC),
    t2 = Color(0xFFD8D5CE),
    dm = Color(0xFFAAA69E),
    ft = Color(0xFF8B8780),
    lp = Color(0xFFFFD9A0),
    lpt = Color(0xFFFFD9A0),
    lpf = Color(0xFFFFD9A0),
    knob = Color(0xFF1E1506),
    ok = Color(0xFF8FD6A5),
    gl = Color(0xB31C1C21),
    gl2 = Color(0xF0222227),
    gh = Color(0x2BFFFFFF),
    on = Color(0x29FFFFFF),
    sgb = Color(0x1AFFFFFF),
    sgo = Color(0x33FFFFFF),
    sh = Color(0xFF1B1B1F),
    sh2 = Color(0xFF28282D),
    hv = Color(0x14FFFFFF),
    isDark = true,
)

val VeloxLightColors = VeloxColors(
    g = Color(0xFFF5F3EF),
    gr = Color(0xFFF5F3EF),
    sf = Color(0xFFFFFFFF),
    rs = Color(0xFFE5E2DC),
    hl = Color(0x2114120E),
    tx = Color(0xFF1A191C),
    t2 = Color(0xFF403E3A),
    dm = Color(0xFF56534D),
    ft = Color(0xFF6F6B64),
    lp = Color(0xFFFFCB80),
    lpt = Color(0xFF8A5200),
    lpf = Color(0xFFDD9226),
    knob = Color(0xFF1E1506),
    ok = Color(0xFF2C9350),
    gl = Color(0xD6FAF8F5),
    gl2 = Color(0xF5FAF8F5),
    gh = Color(0x2414120E),
    on = Color(0x1A14120E),
    sgb = Color(0x1414120E),
    sgo = Color(0xFFFFFFFF),
    sh = Color(0xFFF5F3EF),
    sh2 = Color(0xFFFFFFFF),
    hv = Color(0x0F14120E),
    isDark = false,
)

val LocalVeloxColors = staticCompositionLocalOf { VeloxDarkColors }

/** Text and icon color on the warm play button in both themes. */
val PlayInk = Color(0xFF1E1506)

object VeloxSpace {
    val edge: Dp = 20.dp
    val padEdge: Dp = 40.dp
    val listGap: Dp = 10.dp
    val sectionGap: Dp = 26.dp
    val blockGap: Dp = 18.dp
    val heroPhoneDark: Dp = 440.dp
    val heroPhoneLight: Dp = 336.dp
    val heroOverlap: Dp = 116.dp
    val padHero: Dp = 520.dp
    val portHero: Dp = 560.dp
    val touch: Dp = 48.dp
    val playHeight: Dp = 52.dp
}

object VeloxRadii {
    val poster: Dp = 10.dp
    val thumb: Dp = 10.dp
    val card: Dp = 18.dp
    val panel: Dp = 26.dp
    val menu: Dp = 22.dp
    val pill: Dp = 999.dp
    val segment: Dp = 14.dp
}

/** Shared immutable shapes to avoid per-item RoundedCornerShape allocations in lazy lists. */
object VeloxShapes {
    val poster: Shape = RoundedCornerShape(VeloxRadii.poster)
    val thumb: Shape = RoundedCornerShape(VeloxRadii.thumb)
    val card: Shape = RoundedCornerShape(VeloxRadii.card)
    val panel: Shape = RoundedCornerShape(VeloxRadii.panel)
    val menu: Shape = RoundedCornerShape(VeloxRadii.menu)
    val pill: Shape = RoundedCornerShape(VeloxRadii.pill)
    val segment: Shape = RoundedCornerShape(VeloxRadii.segment)
    val small: Shape = RoundedCornerShape(6.dp)
    val bar: Shape = RoundedCornerShape(2.dp)
}

object VeloxMotion {
    const val fast = 180
    const val normal = 320
    const val slow = 520
    val emphasized = CubicBezierEasing(0.3f, 1.12f, 0.4f, 1f)
    val springy = CubicBezierEasing(0.3f, 1.6f, 0.5f, 1f)
}

object VeloxType {
    val heroTitle = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 30.sp,
        lineHeight = 35.sp,
        fontWeight = FontWeight.Bold,
        letterSpacing = 0.6.sp,
    )
    val heroTitlePad = heroTitle.copy(fontSize = 38.sp, lineHeight = 44.sp)
    val sectionTitle = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 17.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
    )
    val pageTitle = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 32.sp,
        lineHeight = 40.sp,
        fontWeight = FontWeight.Bold,
    )
    val body = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 15.sp,
        lineHeight = 25.sp,
        fontWeight = FontWeight.Normal,
    )
    val meta = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 15.sp,
        lineHeight = 21.75.sp,
        fontWeight = FontWeight.Normal,
    )
    val spec = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 14.sp,
        lineHeight = 20.3.sp,
        fontWeight = FontWeight.Normal,
    )
    val small = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.Normal,
    )
    val tiny = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.Normal,
    )
    val micro: TextStyle = tiny
    val button = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 16.sp,
        lineHeight = 21.sp,
        fontWeight = FontWeight.SemiBold,
    )
    val rowTitle = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 15.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Medium,
    )
    val episodeTitle = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 16.sp,
        lineHeight = 21.sp,
        fontWeight = FontWeight.SemiBold,
    )
    val episodeTitlePad = episodeTitle.copy(fontSize = 17.sp)
    val navLabel = TextStyle(
        fontFamily = FontFamily.Default,
        fontSize = 11.sp,
        lineHeight = 14.sp,
        fontWeight = FontWeight.Medium,
    )
}

val VeloxTypography = Typography(
    titleLarge = VeloxType.sectionTitle,
    bodyMedium = VeloxType.body,
    labelMedium = VeloxType.small,
)

private val VeloxDarkScheme = darkColorScheme(
    primary = VeloxDarkColors.lp,
    onPrimary = VeloxDarkColors.knob,
    primaryContainer = VeloxDarkColors.rs,
    onPrimaryContainer = VeloxDarkColors.tx,
    secondary = VeloxDarkColors.lpf,
    onSecondary = VeloxDarkColors.knob,
    secondaryContainer = Color(0x33FFD9A0),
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
    error = Color(0xFFE57373),
)

private val VeloxLightScheme = lightColorScheme(
    primary = VeloxLightColors.lpf,
    onPrimary = PlayInk,
    primaryContainer = VeloxLightColors.rs,
    onPrimaryContainer = VeloxLightColors.tx,
    secondary = VeloxLightColors.lpf,
    onSecondary = PlayInk,
    secondaryContainer = Color(0x38DD9226),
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
    error = Color(0xFFB3261E),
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
