package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.animation.AnimatedContentScope
import androidx.compose.animation.SharedTransitionScope
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.itemsIndexed
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import io.github.veloxmediastudio.velox.ui.components.Sort
import io.github.veloxmediastudio.velox.ui.components.ArrowDownward
import io.github.veloxmediastudio.velox.ui.components.ArrowUpward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Settings
import io.github.veloxmediastudio.velox.ui.components.CloudOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.LibraryBrowseUiState
import io.github.veloxmediastudio.velox.data.model.ContinueItem
import io.github.veloxmediastudio.velox.data.model.ImageRef
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.OfflineSource
import io.github.veloxmediastudio.velox.data.model.ScanProgress
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.StoppedWhen
import io.github.veloxmediastudio.velox.data.model.WallCategory
import io.github.veloxmediastudio.velox.data.model.WallDevice
import io.github.veloxmediastudio.velox.data.model.WallItem
import io.github.veloxmediastudio.velox.data.model.WallLayout
import io.github.veloxmediastudio.velox.data.model.WallSort
import io.github.veloxmediastudio.velox.ui.components.ArtImage
import io.github.veloxmediastudio.velox.ui.components.CircleIconButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.components.TitleLockup
import io.github.veloxmediastudio.velox.ui.format.formatRemaining
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxShapes
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import java.text.DateFormatSymbols
import java.util.Locale
import kotlinx.coroutines.flow.distinctUntilChanged

private val HeroScrimBrush = Brush.verticalGradient(
    0f to Color.Black.copy(alpha = 0.15f),
    0.5f to Color.Black.copy(alpha = 0.35f),
    1f to Color.Black.copy(alpha = 0.85f),
)

private val LibraryCategories = listOf(
    WallCategory.All to R.string.lib_cat_all,
    WallCategory.Movie to R.string.lib_cat_movies,
    WallCategory.Show to R.string.lib_cat_shows,
    WallCategory.Animation to R.string.lib_cat_animation,
)

private val LibrarySortOptions = listOf(
    WallSort.AddedAt to R.string.lib_sort_added,
    WallSort.Title to R.string.lib_sort_title,
    WallSort.Year to R.string.lib_sort_year,
    WallSort.Rating to R.string.lib_sort_rating,
)

@Composable
fun LibraryScreen(
    state: LibraryBrowseUiState,
    missingMetadataKey: Boolean,
    showSettingsButton: Boolean,
    onOpenSettings: () -> Unit,
    onOpenSources: () -> Unit,
    onOpenMovie: (Long) -> Unit,
    onOpenShow: (Long) -> Unit,
    onPlayContinue: (ContinueItem) -> Unit,
    onSelectCategory: (WallCategory) -> Unit,
    onToggleUnwatched: () -> Unit,
    onToggleLongUnwatched: () -> Unit,
    onToggle4K: () -> Unit,
    onToggleHdr: () -> Unit,
    onSelectYear: (Int?) -> Unit,
    onSelectGenre: (String?) -> Unit,
    onSelectSort: (WallSort) -> Unit,
    onClearFilters: () -> Unit,
    onRetry: () -> Unit,
    onRetryOffline: () -> Unit,
    onDismissStillOffline: () -> Unit,
    onLoadMore: (Int) -> Unit,
    onPastHeroChanged: (Boolean) -> Unit,
    sharedTransitionScope: SharedTransitionScope,
    animatedContentScope: AnimatedContentScope,
) {
    val colors = LocalVeloxColors.current
    val gridState = rememberLazyGridState()
    val split = remember(state.continueWatching, state.query.isFiltered, state.overview.scan) {
        state.continueSplit
    }
    val hasHero = split.hero != null
    val currentOnPastHeroChanged by rememberUpdatedState(onPastHeroChanged)
    val currentOnLoadMore by rememberUpdatedState(onLoadMore)

    // Track scroll thresholds via snapshotFlow so scrolling never recomposes LibraryScreen.
    LaunchedEffect(gridState, hasHero) {
        if (!hasHero) {
            currentOnPastHeroChanged(false)
            return@LaunchedEffect
        }
        snapshotFlow {
            gridState.firstVisibleItemIndex > 1 || gridState.firstVisibleItemScrollOffset > 520
        }
            .distinctUntilChanged()
            .collect { currentOnPastHeroChanged(it) }
    }

    LaunchedEffect(gridState, state.items.size) {
        if (state.items.isEmpty()) return@LaunchedEffect
        snapshotFlow {
            gridState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
        }
            .distinctUntilChanged()
            .collect { currentOnLoadMore(it) }
    }

    BoxWithConstraints(Modifier.fillMaxSize().background(colors.g)) {
        val isTablet = maxWidth >= 600.dp
        val isLandscape = maxWidth > maxHeight
        val device = if (isTablet) WallDevice.Tablet else WallDevice.Phone
        val horizontalPad = if (isTablet) 24.dp else 16.dp
        val contentWidthDp = (maxWidth - horizontalPad * 2).value
        val columns = WallLayout.columns(device, contentWidthDp, isLandscape)
        val spacing = if (isTablet) 14.dp else 10.dp

        when {
            state.loading && state.items.isEmpty() -> {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(color = colors.lp, trackColor = colors.on)
                }
            }
            state.error != null && state.items.isEmpty() -> {
                LibraryEmptyBlock(
                    title = stringResource(R.string.load_error),
                    body = state.error,
                    actionLabel = stringResource(R.string.retry),
                    onAction = onRetry,
                    showSettingsButton = showSettingsButton,
                    onOpenSettings = onOpenSettings,
                )
            }
            !state.overview.hasSources && state.items.isEmpty() -> {
                LibraryEmptyBlock(
                    title = stringResource(R.string.lib_empty_nosource_title),
                    body = stringResource(R.string.lib_empty_nosource_body),
                    actionLabel = stringResource(R.string.lib_empty_go_sources),
                    onAction = onOpenSources,
                    showSettingsButton = showSettingsButton,
                    onOpenSettings = onOpenSettings,
                )
            }
            else -> {
                LazyVerticalGrid(
                    columns = GridCells.Fixed(columns),
                    state = gridState,
                    contentPadding = PaddingValues(
                        start = horizontalPad,
                        end = horizontalPad,
                        bottom = 110.dp,
                    ),
                    horizontalArrangement = Arrangement.spacedBy(spacing),
                    verticalArrangement = Arrangement.spacedBy(spacing),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    // Header row
                    item(span = { GridItemSpan(maxLineSpan) }, key = "header", contentType = "header") {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .statusBarsPadding()
                                .padding(top = 14.dp, bottom = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                text = stringResource(R.string.library_title),
                                color = colors.tx,
                                style = VeloxType.pageTitle,
                                modifier = Modifier.weight(1f),
                            )
                            if (showSettingsButton) {
                                CircleIconButton(
                                    icon = Icons.Default.Settings,
                                    contentDescription = stringResource(R.string.nav_settings),
                                    onClick = onOpenSettings,
                                )
                            }
                        }
                    }

                    // First-scan progress banner
                    state.overview.scan?.let { scan ->
                        item(span = { GridItemSpan(maxLineSpan) }, key = "scan-banner", contentType = "scan-banner") {
                            ScanProgressBanner(scan)
                        }
                    }

                    // Offline sources banner
                    if (state.overview.offlineSources.isNotEmpty()) {
                        item(span = { GridItemSpan(maxLineSpan) }, key = "offline-banner", contentType = "offline-banner") {
                            OfflineSourcesBanner(
                                sources = state.overview.offlineSources,
                                retrying = state.retryingOffline,
                                stillOffline = state.stillOfflineNotice,
                                onRetry = onRetryOffline,
                                onDismissNotice = onDismissStillOffline,
                            )
                        }
                    }

                    // Continue Watching Hero
                    split.hero?.let { hero ->
                        item(span = { GridItemSpan(maxLineSpan) }, key = "hero", contentType = "hero") {
                            LibraryHeroCard(
                                item = hero,
                                image = split.heroImage,
                                onPlay = { onPlayContinue(hero) },
                                onDetails = {
                                    if (hero.movie != null) onOpenMovie(hero.movie.id)
                                    else onOpenShow(hero.show?.id ?: hero.episode?.showId ?: 0L)
                                },
                            )
                        }
                    }

                    // Continue Watching Row ("Also")
                    if (split.others.isNotEmpty()) {
                        item(span = { GridItemSpan(maxLineSpan) }, key = "continue-row", contentType = "continue-row") {
                            ContinueWatchingRow(
                                items = split.others,
                                onPlay = onPlayContinue,
                                onOpenMovie = onOpenMovie,
                                onOpenShow = onOpenShow,
                            )
                        }
                    }

                    // Filter & Sort bar
                    if (state.overview.allCount > 0 || state.query.isFiltered) {
                        item(span = { GridItemSpan(maxLineSpan) }, key = "filter-bar", contentType = "filter-bar") {
                            LibraryFilterBar(
                                state = state,
                                onSelectCategory = onSelectCategory,
                                onToggleUnwatched = onToggleUnwatched,
                                onToggleLongUnwatched = onToggleLongUnwatched,
                                onToggle4K = onToggle4K,
                                onToggleHdr = onToggleHdr,
                                onSelectYear = onSelectYear,
                                onSelectGenre = onSelectGenre,
                                onSelectSort = onSelectSort,
                                onClearFilters = onClearFilters,
                            )
                        }
                    }

                    // Empty content states inside library
                    if (state.items.isEmpty()) {
                        item(span = { GridItemSpan(maxLineSpan) }, key = "empty-wall", contentType = "empty-wall") {
                            when {
                                state.query.isFiltered -> {
                                    InlineEmptyCard(
                                        title = stringResource(R.string.lib_empty_filtered_title),
                                        body = stringResource(R.string.lib_empty_filtered_body),
                                        actionLabel = stringResource(R.string.lib_filter_clear),
                                        onAction = onClearFilters,
                                    )
                                }
                                state.overview.unrecognized != null -> {
                                    val unrec = state.overview.unrecognized
                                    InlineEmptyCard(
                                        title = stringResource(R.string.lib_empty_unrecognized_title, unrec.videoCount),
                                        body = buildString {
                                            append(stringResource(R.string.lib_empty_unrecognized_body))
                                            if (missingMetadataKey) {
                                                append("\n")
                                                append(stringResource(R.string.lib_empty_unrecognized_nokey))
                                            }
                                        },
                                        actionLabel = stringResource(R.string.lib_empty_go_sources),
                                        onAction = onOpenSources,
                                    )
                                }
                                state.overview.isBare -> {
                                    InlineEmptyCard(
                                        title = stringResource(R.string.lib_empty_bare_title),
                                        body = stringResource(R.string.lib_empty_bare_body),
                                        actionLabel = stringResource(R.string.lib_empty_go_sources),
                                        onAction = onOpenSources,
                                    )
                                }
                            }
                        }
                    } else {
                        itemsIndexed(
                            items = state.items,
                            key = { _, item -> "${item.mediaType.name}-${item.id}" },
                            contentType = { _, _ -> "poster" },
                        ) { _, item ->
                            WallPosterCard(
                                item = item,
                                showCaption = isTablet,
                                sort = state.query.sort,
                                sharedTransitionScope = sharedTransitionScope,
                                animatedContentScope = animatedContentScope,
                                onClick = {
                                    if (item.mediaType == MediaType.Movie) onOpenMovie(item.id)
                                    else onOpenShow(item.id)
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LibraryHeroCard(
    item: ContinueItem,
    image: ImageRef?,
    onPlay: () -> Unit,
    onDetails: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val stoppedText = formatStoppedWhen(item.lastActivityAtEpochSec)

    Box(
        modifier = Modifier
            .fillMaxWidth()
            .height(224.dp)
            .clip(VeloxShapes.card)
            .clickable(role = Role.Button, onClick = onPlay),
    ) {
        ArtImage(
            imageRef = image,
            modifier = Modifier.fillMaxSize(),
            contentScale = ContentScale.Crop,
            minWidthPx = 1280,
        )
        Box(
            modifier = Modifier
                .fillMaxSize()
                .background(HeroScrimBrush),
        )
        Column(
            modifier = Modifier
                .align(Alignment.BottomStart)
                .fillMaxWidth()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = stoppedText.uppercase(Locale.getDefault()),
                color = colors.lp,
                style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold, letterSpacing = 0.8.sp),
            )
            TitleLockup(
                title = item.title,
                logoKey = item.logo?.toKey(),
                textColor = Color(0xFFF6F2E8),
                textStyle = VeloxType.sectionTitle.copy(fontSize = 22.sp, fontWeight = FontWeight.Bold),
                logoHeight = 36.dp,
                maxLines = 2,
            )
            val subtitle = buildString {
                item.episode?.let { ep ->
                    append("S${ep.seasonNumber}E${ep.episodeNumber} · ${ep.title}")
                }
                if (item.remainingMs > 0L) {
                    if (isNotEmpty()) append(" · ")
                    append(formatRemaining(item.remainingMs, fmt))
                }
            }
            if (subtitle.isNotEmpty()) {
                Text(
                    text = subtitle,
                    color = Color.White.copy(alpha = 0.82f),
                    style = VeloxType.small,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            // Progress beam
            if (item.durationMs > 0L && item.positionMs > 0L) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(3.dp)
                        .clip(VeloxShapes.bar)
                        .background(Color.White.copy(alpha = 0.25f)),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxHeight()
                            .fillMaxWidth(item.progressRatio)
                            .background(colors.lp),
                    )
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    modifier = Modifier
                        .clip(VeloxShapes.pill)
                        .background(Color.White)
                        .clickable(role = Role.Button, onClick = onPlay)
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(Icons.Default.PlayArrow, contentDescription = null, tint = PlayInk, modifier = Modifier.size(18.dp))
                    Text(
                        text = stringResource(R.string.play),
                        color = PlayInk,
                        style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                    )
                }
                Box(
                    modifier = Modifier
                        .clip(VeloxShapes.pill)
                        .background(Color.White.copy(alpha = 0.16f))
                        .clickable(role = Role.Button, onClick = onDetails)
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                ) {
                    Text(
                        text = stringResource(R.string.lib_details),
                        color = Color.White,
                        style = VeloxType.small.copy(fontWeight = FontWeight.Medium),
                    )
                }
            }
        }
    }
}

@Composable
private fun ContinueWatchingRow(
    items: List<ContinueItem>,
    onPlay: (ContinueItem) -> Unit,
    onOpenMovie: (Long) -> Unit,
    onOpenShow: (Long) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = stringResource(R.string.lib_continue_watching),
            color = colors.tx,
            style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold),
        )
        LazyRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            items(
                items = items,
                key = { "${it.key.mediaType}-${it.key.id}-${it.fileId}" },
                contentType = { "continue" },
            ) { item ->
                Column(
                    modifier = Modifier
                        .width(196.dp)
                        .clickable(role = Role.Button, onClick = { onPlay(item) }),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .aspectRatio(16f / 9f)
                            .clip(VeloxShapes.thumb),
                    ) {
                        ArtImage(
                            imageRef = item.pauseFrame ?: item.still ?: item.backdrop ?: item.poster,
                            modifier = Modifier.fillMaxSize(),
                            minWidthPx = 480,
                        )
                        if (item.durationMs > 0L && item.positionMs > 0L) {
                            Box(
                                modifier = Modifier
                                    .align(Alignment.BottomStart)
                                    .fillMaxWidth()
                                    .height(3.dp)
                                    .background(Color.Black.copy(alpha = 0.45f)),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .fillMaxHeight()
                                        .fillMaxWidth(item.progressRatio)
                                        .background(colors.lp),
                                )
                            }
                        }
                    }
                    Text(
                        text = item.title,
                        color = colors.tx,
                        style = VeloxType.small.copy(fontWeight = FontWeight.Medium),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.clickable {
                            if (item.movie != null) onOpenMovie(item.movie.id)
                            else onOpenShow(item.show?.id ?: item.episode?.showId ?: 0L)
                        },
                    )
                    val meta = buildString {
                        item.episode?.let { append("S${it.seasonNumber}E${it.episodeNumber}") }
                        if (item.remainingMs > 0L) {
                            if (isNotEmpty()) append(" · ")
                            append(formatRemaining(item.remainingMs, fmt))
                        }
                    }
                    if (meta.isNotEmpty()) {
                        Text(meta, color = colors.t2, style = VeloxType.micro, maxLines = 1)
                    }
                }
            }
        }
    }
}

@Composable
private fun LibraryFilterBar(
    state: LibraryBrowseUiState,
    onSelectCategory: (WallCategory) -> Unit,
    onToggleUnwatched: () -> Unit,
    onToggleLongUnwatched: () -> Unit,
    onToggle4K: () -> Unit,
    onToggleHdr: () -> Unit,
    onSelectYear: (Int?) -> Unit,
    onSelectGenre: (String?) -> Unit,
    onSelectSort: (WallSort) -> Unit,
    onClearFilters: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val q = state.query
    var sortMenuOpen by remember { mutableStateOf(false) }
    var yearMenuOpen by remember { mutableStateOf(false) }
    var genreMenuOpen by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // Category chips + Sort button
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                for ((cat, labelRes) in LibraryCategories) {
                    val count = state.overview.count(cat)
                    if (cat == WallCategory.All || count > 0 || q.category == cat) {
                        val label = stringResource(labelRes)
                        FilterPill(
                            text = if (count > 0) "$label · $count" else label,
                            selected = q.category == cat,
                            onClick = { onSelectCategory(cat) },
                        )
                    }
                }
            }
            Box {
                Row(
                    modifier = Modifier
                        .clip(VeloxShapes.pill)
                        .background(colors.sf)
                        .border(0.5.dp, colors.hl, VeloxShapes.pill)
                        .clickable { sortMenuOpen = true }
                        .padding(horizontal = 12.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Icon(Icons.AutoMirrored.Filled.Sort, contentDescription = null, tint = colors.tx, modifier = Modifier.size(16.dp))
                    Icon(
                        imageVector = if (q.direction == SortDirection.Ascending) Icons.Default.ArrowUpward else Icons.Default.ArrowDownward,
                        contentDescription = null,
                        tint = colors.t2,
                        modifier = Modifier.size(14.dp),
                    )
                }
                DropdownMenu(expanded = sortMenuOpen, onDismissRequest = { sortMenuOpen = false }) {
                    for ((sortOpt, labelRes) in LibrarySortOptions) {
                        DropdownMenuItem(
                            text = {
                                Text(
                                    text = stringResource(labelRes),
                                    fontWeight = if (q.sort == sortOpt) FontWeight.Bold else FontWeight.Normal,
                                )
                            },
                            onClick = {
                                sortMenuOpen = false
                                onSelectSort(sortOpt)
                            },
                        )
                    }
                }
            }
        }

        // Secondary filter chips
        Row(
            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            FilterPill(stringResource(R.string.lib_filter_unwatched), q.unwatched, onToggleUnwatched)
            FilterPill(stringResource(R.string.lib_filter_long_unwatched), q.longUnwatched, onToggleLongUnwatched)
            FilterPill(stringResource(R.string.lib_filter_4k), q.uhd4K, onToggle4K)
            FilterPill(stringResource(R.string.lib_filter_hdr), q.hdr, onToggleHdr)

            if (state.overview.years.isNotEmpty()) {
                Box {
                    FilterPill(
                        text = q.year?.toString() ?: stringResource(R.string.lib_filter_year),
                        selected = q.year != null,
                        onClick = { yearMenuOpen = true },
                    )
                    DropdownMenu(expanded = yearMenuOpen, onDismissRequest = { yearMenuOpen = false }) {
                        if (q.year != null) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.lib_cat_all)) },
                                onClick = { yearMenuOpen = false; onSelectYear(null) },
                            )
                        }
                        for (yc in state.overview.years.take(25)) {
                            DropdownMenuItem(
                                text = { Text("${yc.year} (${yc.count})") },
                                onClick = { yearMenuOpen = false; onSelectYear(yc.year) },
                            )
                        }
                    }
                }
            }
            if (state.overview.genres.isNotEmpty()) {
                Box {
                    FilterPill(
                        text = q.genre ?: stringResource(R.string.lib_filter_genre),
                        selected = q.genre != null,
                        onClick = { genreMenuOpen = true },
                    )
                    DropdownMenu(expanded = genreMenuOpen, onDismissRequest = { genreMenuOpen = false }) {
                        if (q.genre != null) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.lib_cat_all)) },
                                onClick = { genreMenuOpen = false; onSelectGenre(null) },
                            )
                        }
                        for (gc in state.overview.genres.take(25)) {
                            DropdownMenuItem(
                                text = { Text("${gc.genre} (${gc.count})") },
                                onClick = { genreMenuOpen = false; onSelectGenre(gc.genre) },
                            )
                        }
                    }
                }
            }
            if (q.isFiltered) {
                FilterPill(
                    text = stringResource(R.string.lib_filter_clear),
                    selected = false,
                    onClick = onClearFilters,
                )
            }
        }
    }
}

@Composable
private fun FilterPill(
    text: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Box(
        modifier = Modifier
            .clip(VeloxShapes.pill)
            .background(if (selected) colors.lp else colors.sf)
            .border(0.5.dp, if (selected) colors.lp else colors.hl, VeloxShapes.pill)
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        Text(
            text = text,
            color = if (selected) colors.knob else colors.tx,
            style = VeloxType.small.copy(fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal),
            maxLines = 1,
        )
    }
}

@Composable
private fun WallPosterCard(
    item: WallItem,
    showCaption: Boolean,
    sort: WallSort,
    sharedTransitionScope: SharedTransitionScope,
    animatedContentScope: AnimatedContentScope,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val desc = stringResource(R.string.cd_poster, item.title)
    val sharedModifier = with(sharedTransitionScope) {
        Modifier.sharedBounds(
            sharedContentState = rememberSharedContentState("poster-${item.mediaType.name}-${item.id}"),
            animatedVisibilityScope = animatedContentScope,
        )
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (item.available) Modifier else Modifier.alpha(0.34f))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics {
                contentDescription = desc
                role = Role.Button
            },
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(2f / 3f)
                .clip(VeloxShapes.poster)
                .then(sharedModifier),
        ) {
                val posterBadges = remember(item.badges) {
                    io.github.veloxmediastudio.velox.data.model.QualityBadgeRules.poster(item.badges)
                }
                if (item.poster != null) {
                    ArtImage(imageRef = item.poster, modifier = Modifier.fillMaxSize(), minWidthPx = 360)
                } else {
                    // TextPoster fallback when no poster artwork is available
                    val fallbackBrush = remember(colors.rs, colors.sf) { Brush.linearGradient(listOf(colors.rs, colors.sf)) }
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .background(fallbackBrush)
                            .padding(
                                start = 10.dp,
                                end = 10.dp,
                                bottom = 10.dp,
                                top = if (posterBadges.isNotEmpty()) 28.dp else 10.dp,
                            ),
                        contentAlignment = Alignment.BottomStart,
                    ) {
                        Text(
                            text = item.title,
                            color = colors.tx,
                            style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                            maxLines = 3,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                // 4K / HDR corner badge when enabled in Settings
                if (posterBadges.isNotEmpty()) {
                    io.github.veloxmediastudio.velox.ui.components.PosterBadge(
                        badges = posterBadges,
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .padding(5.dp),
                    )
                }
                // Unwatched episode count badge for shows
                val unwatched = item.unwatchedEpisodes
                if (item.mediaType == MediaType.Show && unwatched != null && unwatched > 0) {
                    Box(
                        modifier = Modifier
                            .align(Alignment.TopEnd)
                            .padding(6.dp)
                            .clip(VeloxShapes.pill)
                            .background(Color.Black.copy(alpha = 0.72f))
                            .padding(horizontal = 7.dp, vertical = 2.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.lib_unwatched_badge, unwatched),
                            color = Color.White,
                            style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                        )
                    }
                }
                // Offline badge
                if (!item.available) {
                    Icon(
                        imageVector = Icons.Outlined.CloudOff,
                        contentDescription = stringResource(R.string.status_offline),
                        tint = Color.White,
                        modifier = Modifier
                            .align(Alignment.TopStart)
                            .padding(
                                start = 6.dp,
                                top = if (posterBadges.isNotEmpty()) 24.dp else 6.dp,
                            )
                            .size(16.dp),
                    )
                }
            // Progress bar
            val pct = item.progressPercent
            if (pct != null && pct in 1..99) {
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomStart)
                        .fillMaxWidth()
                        .height(3.dp)
                        .background(Color.Black.copy(alpha = 0.45f)),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxHeight()
                            .fillMaxWidth(pct / 100f)
                            .background(colors.lp),
                    )
                }
            }
        }
        if (showCaption) {
            Text(
                text = item.title,
                color = colors.tx,
                style = VeloxType.small.copy(fontWeight = FontWeight.Medium),
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val sub = when (sort) {
                WallSort.Rating -> item.rating?.let { String.format(Locale.US, "%.1f", it) } ?: item.year?.toString().orEmpty()
                else -> item.year?.toString().orEmpty()
            }
            if (sub.isNotEmpty()) {
                Text(text = sub, color = colors.t2, style = VeloxType.micro, maxLines = 1)
            }
        }
    }
}

@Composable
private fun ScanProgressBanner(scan: ScanProgress) {
    val colors = LocalVeloxColors.current
    GlassCard(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = stringResource(R.string.lib_scan_banner_title, scan.sourceName),
                color = colors.tx,
                style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
            )
            val detail = if (scan.totalFiles != null && scan.totalFiles > 0) {
                stringResource(R.string.lib_scan_banner_counts, scan.recognized, scan.scannedFiles, scan.totalFiles)
            } else {
                stringResource(R.string.lib_scan_banner_walking, scan.recognized, scan.scannedFiles)
            }
            Text(text = detail, color = colors.t2, style = VeloxType.micro)
            if (scan.totalFiles != null && scan.totalFiles > 0) {
                LinearProgressIndicator(
                    progress = { (scan.scannedFiles.toFloat() / scan.totalFiles.toFloat()).coerceIn(0f, 1f) },
                    modifier = Modifier.fillMaxWidth(),
                    color = colors.lp,
                    trackColor = colors.on,
                )
            } else {
                LinearProgressIndicator(
                    modifier = Modifier.fillMaxWidth(),
                    color = colors.lp,
                    trackColor = colors.on,
                )
            }
        }
    }
}

@Composable
private fun OfflineSourcesBanner(
    sources: List<OfflineSource>,
    retrying: Boolean,
    stillOffline: Boolean,
    onRetry: () -> Unit,
    onDismissNotice: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val names = sources.joinToString(", ") { it.name }
    val affected = sources.sumOf { it.affectedCount }
    GlassCard(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(Icons.Outlined.CloudOff, contentDescription = null, tint = colors.t2, modifier = Modifier.size(18.dp))
                Text(
                    text = stringResource(R.string.lib_offline_banner, names, affected),
                    color = colors.tx,
                    style = VeloxType.small,
                    modifier = Modifier.weight(1f),
                )
                Box(
                    modifier = Modifier
                        .clip(VeloxShapes.pill)
                        .background(colors.lp)
                        .clickable(enabled = !retrying, onClick = onRetry)
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                ) {
                    Text(
                        text = if (retrying) stringResource(R.string.src_state_connecting) else stringResource(R.string.retry),
                        color = colors.knob,
                        style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                    )
                }
            }
            if (stillOffline) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = stringResource(R.string.lib_still_offline),
                        color = colors.t2,
                        style = VeloxType.micro,
                        modifier = Modifier.weight(1f),
                    )
                    Icon(
                        Icons.Default.Close,
                        contentDescription = stringResource(R.string.cd_close),
                        tint = colors.t2,
                        modifier = Modifier.size(16.dp).clickable(onClick = onDismissNotice),
                    )
                }
            }
        }
    }
}

@Composable
private fun LibraryEmptyBlock(
    title: String,
    body: String,
    actionLabel: String,
    onAction: () -> Unit,
    showSettingsButton: Boolean,
    onOpenSettings: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Box(Modifier.fillMaxSize().statusBarsPadding()) {
        if (showSettingsButton) {
            CircleIconButton(
                icon = Icons.Default.Settings,
                contentDescription = stringResource(R.string.nav_settings),
                onClick = onOpenSettings,
                modifier = Modifier.align(Alignment.TopEnd).padding(16.dp),
            )
        }
        Column(
            modifier = Modifier.align(Alignment.Center).padding(horizontal = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(title, color = colors.tx, style = VeloxType.sectionTitle, textAlign = TextAlign.Center)
            Text(body, color = colors.t2, style = VeloxType.body, textAlign = TextAlign.Center)
            Spacer(Modifier.height(4.dp))
            Box(
                modifier = Modifier
                    .clip(VeloxShapes.pill)
                    .background(colors.lp)
                    .clickable(role = Role.Button, onClick = onAction)
                    .padding(horizontal = 24.dp, vertical = 12.dp),
            ) {
                Text(actionLabel, color = colors.knob, style = VeloxType.button)
            }
        }
    }
}

@Composable
private fun InlineEmptyCard(
    title: String,
    body: String,
    actionLabel: String,
    onAction: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    GlassCard(modifier = Modifier.fillMaxWidth().padding(vertical = 24.dp)) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(title, color = colors.tx, style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold), textAlign = TextAlign.Center)
            Text(body, color = colors.t2, style = VeloxType.small, textAlign = TextAlign.Center)
            Box(
                modifier = Modifier
                    .clip(VeloxShapes.pill)
                    .background(colors.lp)
                    .clickable(role = Role.Button, onClick = onAction)
                    .padding(horizontal = 20.dp, vertical = 10.dp),
            ) {
                Text(actionLabel, color = colors.knob, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
            }
        }
    }
}

@Composable
private fun formatStoppedWhen(epochSec: Long): String {
    val whenStopped = remember(epochSec) {
        StoppedWhen.of(epochSec, System.currentTimeMillis() / 1000L)
    }
    return when (whenStopped) {
        StoppedWhen.Today -> stringResource(R.string.lib_stopped_today)
        StoppedWhen.LastNight -> stringResource(R.string.lib_stopped_last_night)
        StoppedWhen.Yesterday -> stringResource(R.string.lib_stopped_yesterday)
        is StoppedWhen.Weekday -> {
            val names = remember { DateFormatSymbols.getInstance().weekdays }
            names.getOrNull(whenStopped.dayOfWeek).orEmpty().ifBlank { stringResource(R.string.lib_stopped_yesterday) }
        }
        is StoppedWhen.CalendarDate -> "${whenStopped.month}/${whenStopped.day}"
    }
}

/** Floating Continue Watching mini-bar displayed above bottom nav when scrolled past Hero. */
@Composable
fun ContinueAccessoryBar(
    item: ContinueItem,
    onPlay: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    GlassCard(
        strong = true,
        shape = VeloxShapes.pill,
        modifier = modifier.clickable(role = Role.Button, onClick = onPlay),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier.size(36.dp).clip(CircleShape),
            ) {
                ArtImage(imageRef = item.poster ?: item.backdrop, modifier = Modifier.fillMaxSize(), minWidthPx = 180)
            }
            Column(Modifier.weight(1f)) {
                Text(item.title, color = colors.tx, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
                item.episode?.let { ep ->
                    Text("S${ep.seasonNumber}E${ep.episodeNumber} · ${ep.title}", color = colors.t2, style = VeloxType.micro, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            Box(
                modifier = Modifier
                    .size(34.dp)
                    .clip(CircleShape)
                    .background(colors.lp),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Default.PlayArrow, contentDescription = stringResource(R.string.play), tint = colors.knob, modifier = Modifier.size(20.dp))
            }
        }
    }
}
