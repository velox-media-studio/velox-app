package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.animation.AnimatedContentScope
import androidx.compose.animation.SharedTransitionScope
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.LoadUiState
import io.github.veloxmediastudio.velox.data.model.LibraryEntry
import io.github.veloxmediastudio.velox.ui.components.ArtImage
import io.github.veloxmediastudio.velox.ui.components.TitleLockup
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxSpace
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

@Composable
fun LibraryScreen(
    state: LoadUiState<List<LibraryEntry>>,
    onOpenEntry: (LibraryEntry) -> Unit,
    sharedTransitionScope: SharedTransitionScope,
    animatedContentScope: AnimatedContentScope,
) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.g)
            .statusBarsPadding(),
    ) {
        Text(
            text = stringResource(R.string.library_title),
            color = colors.tx,
            style = VeloxType.pageTitle,
            modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 22.dp, bottom = 18.dp),
        )
        if (state is LoadUiState.Success && state.detail.isNotEmpty()) {
            LazyRow(
                contentPadding = PaddingValues(horizontal = 20.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                items(state.detail, key = { "${it.type}-${it.id}" }) { entry ->
                    PosterEntry(
                        entry = entry,
                        sharedTransitionScope = sharedTransitionScope,
                        animatedContentScope = animatedContentScope,
                        onClick = { onOpenEntry(entry) },
                    )
                }
            }
        }
    }
}

@Composable
private fun PosterEntry(
    entry: LibraryEntry,
    sharedTransitionScope: SharedTransitionScope,
    animatedContentScope: AnimatedContentScope,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val description = stringResource(R.string.cd_poster, entry.title)
    val sharedModifier = with(sharedTransitionScope) {
        Modifier.sharedBounds(
            sharedContentState = rememberSharedContentState("poster-${entry.id}"),
            animatedVisibilityScope = animatedContentScope,
        )
    }
    Box(
        modifier = Modifier
            .width(118.dp)
            .aspectRatio(2f / 3f)
            .clip(RoundedCornerShape(VeloxRadii.poster))
            .then(sharedModifier)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = description
                role = Role.Button
            },
    ) {
        ArtImage(
            artKey = entry.artwork.posterKey,
            modifier = Modifier.fillMaxSize(),
        )
        Box(
            Modifier
                .fillMaxWidth()
                .height(86.dp)
                .align(Alignment.BottomCenter)
                .background(
                    Brush.verticalGradient(
                        0f to Color.Transparent,
                        1f to Color.Black.copy(alpha = 0.72f),
                    ),
                ),
        )
        TitleLockup(
            title = entry.title,
            logoKey = entry.artwork.logoKey,
            textColor = Color(0xFFF6F2E8),
            textStyle = VeloxType.rowTitle.copy(fontSize = 16.sp, fontWeight = FontWeight.Bold),
            modifier = Modifier.align(Alignment.BottomStart).padding(8.dp),
            logoHeight = 28.dp,
            maxLines = 2,
        )
    }
}

@Composable
fun EmptyTopLevelScreen(title: String) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.g)
            .statusBarsPadding(),
    ) {
        Text(
            text = title,
            color = colors.tx,
            style = VeloxType.pageTitle,
            modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 22.dp),
        )
    }
}
