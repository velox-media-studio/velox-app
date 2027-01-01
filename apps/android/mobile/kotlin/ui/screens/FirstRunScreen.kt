package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import io.github.veloxmediastudio.velox.ui.components.ChevronRight
import io.github.veloxmediastudio.velox.ui.components.Dns
import io.github.veloxmediastudio.velox.ui.components.Folder
import androidx.compose.material.icons.filled.Settings
import io.github.veloxmediastudio.velox.ui.components.VideoFile
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.ui.components.CircleIconButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.VeloxDarkColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

/** Always-dark projector-booth first-run screen mirroring iOS FirstRunView. */
@Composable
fun FirstRunScreen(
    onPickLocalFolder: () -> Unit,
    onAddNetworkShare: () -> Unit,
    onOpenSingleFile: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    CompositionLocalProvider(LocalVeloxColors provides VeloxDarkColors) {
        SystemBarAppearance(darkBackground = true)
        val colors = LocalVeloxColors.current
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(
                    Brush.radialGradient(
                        colors = listOf(Color(0xFF281F15), Color(0xFF0A0A0C)),
                        radius = 1200f,
                    ),
                )
                .statusBarsPadding()
                .navigationBarsPadding(),
        ) {
            CircleIconButton(
                icon = Icons.Default.Settings,
                contentDescription = stringResource(R.string.nav_settings),
                onClick = onOpenSettings,
                modifier = Modifier.align(Alignment.TopEnd).padding(16.dp),
            )

            Column(
                modifier = Modifier
                    .align(Alignment.Center)
                    .widthIn(max = 460.dp)
                    .fillMaxWidth()
                    .padding(horizontal = 24.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                Text(
                    text = stringResource(R.string.app_name),
                    color = colors.lp,
                    style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                )
                Text(
                    text = stringResource(R.string.first_run_headline),
                    color = colors.tx,
                    style = VeloxType.heroTitlePad,
                )
                Text(
                    text = stringResource(R.string.first_run_subtitle),
                    color = colors.t2,
                    style = VeloxType.body,
                )
                Spacer(Modifier.height(8.dp))

                FirstRunActionCard(
                    icon = Icons.Default.Folder,
                    title = stringResource(R.string.first_run_local_folder),
                    subtitle = stringResource(R.string.first_run_local_folder_desc),
                    onClick = onPickLocalFolder,
                )
                FirstRunActionCard(
                    icon = Icons.Default.Dns,
                    title = stringResource(R.string.first_run_network_share),
                    subtitle = stringResource(R.string.first_run_network_share_desc),
                    onClick = onAddNetworkShare,
                )

                Row(
                    modifier = Modifier
                        .align(Alignment.CenterHorizontally)
                        .clickable(role = Role.Button, onClick = onOpenSingleFile)
                        .padding(vertical = 10.dp, horizontal = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(Icons.Default.VideoFile, null, tint = colors.t2, modifier = Modifier.size(18.dp))
                    Text(stringResource(R.string.first_run_open_file), color = colors.t2, style = VeloxType.small)
                }
            }
        }
    }
}

@Composable
private fun FirstRunActionCard(
    icon: ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    GlassCard(
        strong = true,
        modifier = Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(18.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Icon(icon, null, tint = colors.lp, modifier = Modifier.size(26.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, color = colors.tx, style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold))
                Text(subtitle, color = colors.t2, style = VeloxType.small)
            }
            Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(20.dp))
        }
    }
}
