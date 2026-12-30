package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.format.formatClock
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.VeloxDarkColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

@Composable
fun PlayerPlaceholderScreen(
    title: String,
    startMs: Long,
    fileId: Long? = null,
    qualityId: String? = null,
    onBack: () -> Unit,
) {
    CompositionLocalProvider(LocalVeloxColors provides VeloxDarkColors) {
        SystemBarAppearance(darkBackground = true)
        val colors = LocalVeloxColors.current
        Box(Modifier.fillMaxSize().background(colors.g)) {
            Column(
                modifier = Modifier.align(Alignment.CenterStart).padding(horizontal = 32.dp),
            ) {
                Text(
                    text = title,
                    color = colors.tx,
                    style = VeloxType.heroTitlePad,
                )
                Text(
                    text = stringResource(R.string.player_starts_at, formatClock(startMs / 1000)),
                    color = colors.t2,
                    style = VeloxType.body,
                    modifier = Modifier.padding(top = 12.dp),
                )
            }
            BackButton(
                onClick = onBack,
                modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(start = 16.dp, top = 10.dp),
            )
        }
    }
}
