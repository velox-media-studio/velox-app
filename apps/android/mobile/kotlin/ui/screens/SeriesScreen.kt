package io.github.veloxmediastudio.velox.ui.screens

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContentScope
import androidx.compose.animation.SharedTransitionScope
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import io.github.veloxmediastudio.velox.ui.components.Cloud
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import kotlinx.coroutines.delay
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.LoadUiState
import io.github.veloxmediastudio.velox.data.castPeople
import io.github.veloxmediastudio.velox.data.flatEpisodes
import io.github.veloxmediastudio.velox.data.isInProgress
import io.github.veloxmediastudio.velox.data.seriesPresentation
import io.github.veloxmediastudio.velox.data.model.EpisodeWithProgress
import io.github.veloxmediastudio.velox.data.model.NextUp
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.ui.components.ActionButtons
import io.github.veloxmediastudio.velox.ui.components.ArtImage
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.ErrorState
import io.github.veloxmediastudio.velox.ui.components.FileInfoOverlay
import io.github.veloxmediastudio.velox.ui.components.HeroTitle
import io.github.veloxmediastudio.velox.ui.components.LoadingState
import io.github.veloxmediastudio.velox.ui.components.MoreMenuOverlay
import io.github.veloxmediastudio.velox.ui.components.PhoneAmbientBackground
import io.github.veloxmediastudio.velox.ui.components.PhoneHeroImage
import io.github.veloxmediastudio.velox.ui.components.PhonePosterBackdrop
import io.github.veloxmediastudio.velox.ui.components.PhoneStatusScrim
import io.github.veloxmediastudio.velox.ui.components.rememberSampleGrid
import io.github.veloxmediastudio.velox.ui.components.PlayButton
import io.github.veloxmediastudio.velox.ui.components.SynopsisText
import io.github.veloxmediastudio.velox.ui.components.buildFileInfo
import io.github.veloxmediastudio.velox.ui.format.formatDuration
import io.github.veloxmediastudio.velox.ui.format.formatRemaining
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.phoneStatusWhiteIcons
import io.github.veloxmediastudio.velox.ui.theme.VeloxDarkColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxSpace
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

typealias ShowDetailState = LoadUiState<ShowDetail>

@Composable
fun SeriesScreen(
    state: ShowDetailState,
    onBack: () -> Unit,
    onRetry: () -> Unit,
    onPlay: (title: String, fileId: Long?, startMs: Long, qualityId: String?) -> Unit,
    onSetWatched: (watched: Boolean, onError: () -> Unit) -> Unit = { _, _ -> },
    saving: Boolean = false,
    initialOpen: String? = null,
    sharedTransitionScope: SharedTransitionScope? = null,
    animatedContentScope: AnimatedContentScope? = null,
) {
    when (state) {
        is LoadUiState.Loading -> {
            SystemBarAppearance(darkBackground = LocalVeloxColors.current.isDark)
            LoadingState(onBack = onBack)
        }
        is LoadUiState.Error -> {
            SystemBarAppearance(darkBackground = LocalVeloxColors.current.isDark)
            ErrorState(onBack = onBack, onRetry = onRetry)
        }
        is LoadUiState.Success -> SeriesContent(
            rawDetail = state.detail,
            onBack = onBack,
            onPlay = onPlay,
            onSetWatched = onSetWatched,
            saving = saving,
            initialMoreOpen = initialOpen == "more",
            initialInfoOpen = initialOpen == "info",
            onReconnect = onRetry,
        )
    }
}

private fun seriesEpisodes(detail: ShowDetail): List<Pair<SeasonDetail, EpisodeWithProgress>> =
    flatEpisodes(detail).map { (season, episode) ->
        val seasonDetail = detail.seasons.firstOrNull { it.season.id == season.id }
            ?: SeasonDetail(season, emptyList())
        seasonDetail to episode
    }

@Composable
private fun SeriesContent(
    rawDetail: ShowDetail,
    onBack: () -> Unit,
    onPlay: (String, Long?, Long, String?) -> Unit,
    onSetWatched: (Boolean, () -> Unit) -> Unit,
    onReconnect: () -> Unit,
    saving: Boolean,
    initialMoreOpen: Boolean,
    initialInfoOpen: Boolean,
) {
    val detail = rawDetail
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val context = LocalContext.current
    var hint by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(hint) {
        if (hint != null) {
            delay(8000)
            hint = null
        }
    }
    val presentation = remember(detail, fmt) { seriesPresentation(detail, fmt) }
    val allOffline = presentation.allOffline
    val isReconnect = allOffline
    val offlineNotice = presentation.offlineNotice
    val nextUp = detail.nextUp
    val allEpisodes = remember(detail) { seriesEpisodes(detail) }
    val initialSeasonId = remember(detail) {
        nextUp?.seasonId ?: detail.seasons.firstOrNull { it.season.seasonNumber != 0 }?.season?.id
            ?: detail.seasons.firstOrNull()?.season?.id ?: 0L
    }
    var selectedSeasonId by rememberSaveable(detail.show.id) { mutableLongStateOf(initialSeasonId) }
    val selectedSeason = detail.seasons.firstOrNull { it.season.id == selectedSeasonId }
        ?: detail.seasons.firstOrNull { it.season.id == initialSeasonId }
        ?: detail.seasons.firstOrNull()
    var moreOpen by rememberSaveable(detail.show.id) { mutableStateOf(initialMoreOpen) }
    var infoOpen by rememberSaveable(detail.show.id) { mutableStateOf(initialInfoOpen) }
    val phoneListState = rememberLazyListState()
    val padListState = rememberLazyListState()
    val padPortraitListState = rememberLazyListState()
    val phoneScroll = rememberScrollState()
    val leftScroll = rememberScrollState()

    val firstEpisode = allEpisodes.firstOrNull()?.second
    val nextUpEpisode = nextUp?.let { nu -> allEpisodes.firstOrNull { it.second.episode.id == nu.episodeId }?.second } ?: firstEpisode
    val allWatched = allEpisodes.isNotEmpty() && allEpisodes.all { it.second.progress?.effectivelyWatched == true }
    val watched = allWatched
    val onToggleWatched: () -> Unit = {
        if (!saving) {
            onSetWatched(!watched) {
                hint = context.getString(R.string.toast_save_failed)
            }
        }
    }
    val playTarget: EpisodeWithProgress? = if (nextUp != null) nextUpEpisode else firstEpisode
    val playStartMs = if (nextUp != null) nextUp.startMs else 0L
    val playFileId = if (nextUp != null) (nextUp.fileId ?: playTarget?.fileId ?: playTarget?.file?.id)
    else (firstEpisode?.fileId ?: firstEpisode?.file?.id)
    val playDisabled = if (nextUp != null) !nextUp.available else playTarget == null
    val playLabel = @Composable {
        when {
            allOffline -> presentation.buttonLabel
            nextUp != null && !nextUp.available -> stringResource(R.string.offline_cannot_play)
            nextUp == null && firstEpisode != null -> stringResource(R.string.replay_episode, firstEpisode.episode.episodeNumber)
            nextUp != null && nextUp.inProgress -> {
                if (selectedSeason?.season?.id != nextUp.seasonId && detail.seasons.size > 1) {
                    stringResource(R.string.resume_episode_season, nextUp.seasonNumber, nextUp.episodeNumber)
                } else {
                    stringResource(R.string.resume_episode, nextUp.episodeNumber)
                }
            }
            nextUp != null -> {
                if (selectedSeason?.season?.id != nextUp.seasonId && detail.seasons.size > 1) {
                    stringResource(R.string.play_episode_season, nextUp.seasonNumber, nextUp.episodeNumber)
                } else {
                    stringResource(R.string.play_episode_start, nextUp.episodeNumber)
                }
            }
            else -> stringResource(R.string.play)
        }
    }
    val onPlayMain: () -> Unit = {
        if (allOffline) {
            onReconnect()
        } else if (!playDisabled && playTarget != null) {
            val ep = playTarget.episode
            val title = "${detail.show.title} · ${ep.episodeNumber}. ${ep.title}"
            onPlay(title, playFileId, if (nextUp != null) nextUp.startMs else 0L, null)
        }
    }
    val fileInfo = buildFileInfo(playTarget?.file, playTarget?.sourceName, fmt)
    val actors = remember(detail.people) { castPeople(detail.people) }
    val onPlayEpisode: (EpisodeWithProgress, Long) -> Unit = { item, start ->
        val ep = item.episode
        val title = "${detail.show.title} · ${ep.episodeNumber}. ${ep.title}"
        val fileId = item.fileId ?: item.file?.id ?: item.progress?.fileId
        onPlay(title, fileId, start, null)
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val isPhone = maxWidth < 600.dp
        val isLandscape = maxWidth > maxHeight
        val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
        val darkTabletBackdrop = !isPhone && hasBackdrop
        val renderContent: @Composable () -> Unit = {
            if (isPhone) {
                SeriesPhone(
                    detail = detail,
                    selectedSeason = selectedSeason,
                    allEpisodes = allEpisodes,
                    nextUp = nextUp,
                    listState = phoneListState,
                    scroll = phoneScroll,
                    actorsCount = actors.size,
                    playLabel = playLabel(),
                    playEnabled = if (allOffline) true else (!playDisabled && playTarget != null),
                    isReconnect = isReconnect,
                    offlineNotice = offlineNotice,
                    onPlay = onPlayMain,
                    watched = watched,
                    saving = saving,
                    onToggleWatched = onToggleWatched,
                    onMore = { moreOpen = true },
                    onSeasonSelect = { selectedSeasonId = it.season.id },
                    onPlayEpisode = onPlayEpisode,
                    onOfflineEpisode = { hint = fmt.offlineCannotPlay },
                    onBack = onBack,
                )
            } else if (isLandscape) {
                SeriesPadLandscape(
                    detail = detail,
                    selectedSeason = selectedSeason,
                    allEpisodes = allEpisodes,
                    nextUp = nextUp,
                    listState = padListState,
                    leftScroll = leftScroll,
                    playLabel = playLabel(),
                    playEnabled = if (allOffline) true else (!playDisabled && playTarget != null),
                    isReconnect = isReconnect,
                    offlineNotice = offlineNotice,
                    onPlay = onPlayMain,
                    watched = watched,
                    saving = saving,
                    onToggleWatched = onToggleWatched,
                    onMore = { moreOpen = true },
                    onSeasonSelect = { selectedSeasonId = it.season.id },
                    onPlayEpisode = onPlayEpisode,
                    onOfflineEpisode = { hint = fmt.offlineCannotPlay },
                    onBack = onBack,
                )
            } else {
                SeriesPadPortrait(
                    detail = detail,
                    selectedSeason = selectedSeason,
                    allEpisodes = allEpisodes,
                    nextUp = nextUp,
                    listState = padPortraitListState,
                    leftScroll = leftScroll,
                    playLabel = playLabel(),
                    playEnabled = if (allOffline) true else (!playDisabled && playTarget != null),
                    isReconnect = isReconnect,
                    offlineNotice = offlineNotice,
                    onPlay = onPlayMain,
                    watched = watched,
                    saving = saving,
                    onToggleWatched = onToggleWatched,
                    onMore = { moreOpen = true },
                    onSeasonSelect = { selectedSeasonId = it.season.id },
                    onPlayEpisode = onPlayEpisode,
                    onOfflineEpisode = { hint = fmt.offlineCannotPlay },
                    onBack = onBack,
                )
            }
            if (moreOpen) {
                MoreMenuOverlay(
                    title = detail.show.title,
                    isTablet = !isPhone,
                    onDismiss = { moreOpen = false },
                    onFileInfo = {
                        moreOpen = false
                        infoOpen = true
                    },
                )
            }
            if (infoOpen) {
                FileInfoOverlay(data = fileInfo, isTablet = !isPhone, onDismiss = { infoOpen = false })
            }
            if (hint != null) {
                Box(
                    Modifier
                        .align(Alignment.BottomCenter)
                        .navigationBarsPadding()
                        .padding(bottom = 36.dp)
                        .clip(RoundedCornerShape(22.dp))
                        .background(colors.sh)
                        .padding(horizontal = 18.dp, vertical = 10.dp),
                ) {
                    Text(text = hint ?: "", color = colors.tx, style = VeloxType.small)
                }
            }
        }
        if (darkTabletBackdrop) {
            CompositionLocalProvider(LocalVeloxColors provides VeloxDarkColors) {
                SystemBarAppearance(darkBackground = true)
                Box(Modifier.fillMaxSize()) { renderContent() }
            }
        } else {
            if (!isPhone) SystemBarAppearance(darkBackground = colors.isDark)
            renderContent()
        }
    }
}

@Composable
private fun SeriesInfoBlock(
    detail: ShowDetail,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    onPlay: () -> Unit,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onMore: () -> Unit,
    isTablet: Boolean,
    darkOverlay: Boolean,
) {
    val colors = LocalVeloxColors.current
    val show = detail.show
    val titleColor = if (darkOverlay) Color(0xFFF3F1EC) else colors.tx
    val bodyColor = if (darkOverlay) Color(0xFFD8D5CE) else colors.t2
    HeroTitle(
        title = show.title,
        logoKey = detail.artwork?.logoKey,
        textColor = titleColor,
        compact = !isTablet,
        backgroundForContrast = if (darkOverlay) Color(0xFF0A0A0C) else colors.g,
    )
    val seasonCount = detail.seasons.size
    val seasonText = if (seasonCount == 1) stringResource(R.string.season_count_one)
    else stringResource(R.string.season_count, seasonCount)
    val metaParts = buildList {
        show.year?.let { add(it.toString()) }
        show.genres.firstOrNull()?.let { add(it) }
        add(seasonText)
    }
    Text(
        text = metaParts.joinToString(" · "),
        color = bodyColor,
        style = VeloxType.meta,
        modifier = Modifier.padding(top = 6.dp),
    )
    if (detail.badges.isNotEmpty()) {
        io.github.veloxmediastudio.velox.ui.components.QualityBadges(
            badges = detail.badges,
            size = io.github.veloxmediastudio.velox.ui.components.QualityBadgeSize.Large,
            surface = if (darkOverlay) {
                io.github.veloxmediastudio.velox.ui.components.QualityBadgeSurface.Artwork
            } else {
                io.github.veloxmediastudio.velox.ui.components.QualityBadgeSurface.Page
            },
            modifier = Modifier.padding(top = 8.dp),
        )
    }
    Box(Modifier.padding(top = 18.dp)) {
        PlayButton(
            label = playLabel,
            enabled = playEnabled,
            isTablet = isTablet,
            onClick = onPlay,
            icon = if (isReconnect) Icons.Default.Refresh else Icons.Default.PlayArrow,
            modifier = if (isTablet) Modifier.widthIn(min = 240.dp) else Modifier.fillMaxWidth(),
            fillWidth = !isTablet,
        )
    }
    if (offlineNotice != null) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(top = 14.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Icon(
                imageVector = Icons.Outlined.Cloud,
                contentDescription = null,
                tint = bodyColor,
                modifier = Modifier.padding(top = 1.dp).size(19.dp),
            )
            Spacer(Modifier.width(9.dp))
            Text(
                text = offlineNotice,
                color = bodyColor,
                style = VeloxType.spec,
                modifier = Modifier.weight(1f),
            )
        }
    }
    ActionButtons(
        isTablet = isTablet,
        showFromBeginning = false,
        watched = watched,
        saving = saving,
        onToggleWatched = onToggleWatched,
        onMore = onMore,
    )
}

@Composable
private fun SeriesPhone(
    detail: ShowDetail,
    selectedSeason: SeasonDetail?,
    allEpisodes: List<Pair<SeasonDetail, EpisodeWithProgress>>,
    nextUp: NextUp?,
    listState: LazyListState,
    scroll: androidx.compose.foundation.ScrollState,
    actorsCount: Int,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    onPlay: () -> Unit,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onMore: () -> Unit,
    onSeasonSelect: (SeasonDetail) -> Unit,
    onPlayEpisode: (EpisodeWithProgress, Long) -> Unit,
    onOfflineEpisode: () -> Unit,
    onBack: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val density = LocalDensity.current
    val dark = colors.isDark
    val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
    val hasPoster = !detail.artwork?.posterKey.isNullOrBlank()
    val posterOnly = !hasBackdrop && hasPoster
    val ambientKey = detail.artwork?.backdropKey?.takeIf { it.isNotBlank() }
        ?: detail.artwork?.posterKey?.takeIf { it.isNotBlank() }
    val heroHeight = if (dark) VeloxSpace.heroPhoneDark else VeloxSpace.heroPhoneLight
    val contentTop = if (dark) heroHeight - VeloxSpace.heroOverlap else heroHeight + 20.dp
    val thresholdPx = remember(density) { with(density) { 200.dp.roundToPx() } }
    val titleThresholdPx = remember(density, contentTop) { with(density) { (contentTop + 106.dp).toPx() } }
    val rawScrollState = remember(listState) {
        derivedStateOf {
            if (listState.firstVisibleItemIndex == 0) listState.firstVisibleItemScrollOffset
            else 100_000 + listState.firstVisibleItemScrollOffset
        }
    }
    val scrolledAny by remember(listState) {
        derivedStateOf { listState.firstVisibleItemIndex > 0 || listState.firstVisibleItemScrollOffset > 0 }
    }
    val scrolledPast200 by remember(listState, thresholdPx) {
        derivedStateOf { rawScrollState.value > thresholdPx }
    }
    val scrolledPastTitle by remember(listState, titleThresholdPx) {
        derivedStateOf { rawScrollState.value > titleThresholdPx }
    }
    val scrimVisible = scrolledAny && (dark || scrolledPast200 || !hasBackdrop)
    val statusGrid = rememberSampleGrid(detail.artwork?.backdropKey)
    val stripPx = with(density) { 54.dp.toPx() }
    val heroPx = with(density) { heroHeight.toPx() }
    val statusBackgroundDark by remember(statusGrid, colors, hasBackdrop, scrimVisible, scrolledPastTitle, heroPx, stripPx) {
        derivedStateOf {
            phoneStatusWhiteIcons(
                grid = statusGrid,
                colors = colors,
                hasBackdrop = hasBackdrop,
                scrollPx = rawScrollState.value.toFloat(),
                heroHeightPx = heroPx,
                stripHeightPx = stripPx,
                scrimVisible = scrimVisible || scrolledPastTitle,
            )
        }
    }
    SystemBarAppearance(darkBackground = statusBackgroundDark)
    val episodes = selectedSeason?.episodes.orEmpty()
    val hasSelector = detail.seasons.size > 1
    val actors = remember(detail.people) { castPeople(detail.people) }
    val selected = remember(selectedSeason, detail) { selectedSeason }
    val posterDesc = stringResource(R.string.cd_poster_art)
    val headerBody: @Composable () -> Unit = {
        SeriesInfoBlock(
            detail = detail,
            playLabel = playLabel,
            playEnabled = playEnabled,
            isReconnect = isReconnect,
            offlineNotice = offlineNotice,
            onPlay = onPlay,
            watched = watched,
            saving = saving,
            onToggleWatched = onToggleWatched,
            onMore = onMore,
            isTablet = false,
            darkOverlay = hasBackdrop && dark,
        )
        if (!detail.show.overview.isNullOrBlank()) {
            Spacer(Modifier.height(16.dp))
            SynopsisText(
                text = detail.show.overview,
                color = if (hasBackdrop && dark) Color(0xFFD8D5CE) else colors.t2,
            )
        }
        if (hasSelector) {
            Spacer(Modifier.height(18.dp))
            SeasonSelector(
                seasons = detail.seasons,
                selectedId = selected?.season?.id,
                onSelect = onSeasonSelect,
            )
        }
        if (actors.isNotEmpty()) {
            Spacer(Modifier.height(12.dp))
        }
        Spacer(Modifier.height(10.dp))
    }

    Box(Modifier.fillMaxSize().background(colors.g)) {
        PhoneAmbientBackground(ambientKey)
        if (posterOnly) {
            PhonePosterBackdrop(detail.artwork?.posterKey, Modifier.align(Alignment.TopCenter))
        }
        Box(Modifier.fillMaxSize().clipToBounds()) {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize(),
            ) {
                item(key = "header") {
                    if (hasBackdrop) {
                        Box(Modifier.fillMaxWidth()) {
                            PhoneHeroImage(
                                artKey = detail.artwork?.backdropKey,
                                height = heroHeight,
                                scrollProvider = { if (listState.firstVisibleItemIndex == 0) listState.firstVisibleItemScrollOffset else 0 },
                            )
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(top = contentTop, start = VeloxSpace.edge, end = VeloxSpace.edge),
                            ) {
                                headerBody()
                            }
                        }
                    } else {
                        Column(Modifier.fillMaxWidth()) {
                            if (posterOnly) {
                                Box(
                                    Modifier.fillMaxWidth().padding(top = 66.dp),
                                    contentAlignment = Alignment.TopCenter,
                                ) {
                                    ArtImage(
                                        artKey = detail.artwork?.posterKey,
                                        modifier = Modifier
                                            .width(176.dp)
                                            .height(264.dp)
                                            .clip(RoundedCornerShape(14.dp))
                                            .semantics { contentDescription = posterDesc },
                                    )
                                }
                            }
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(
                                        top = if (posterOnly) 22.dp else 118.dp,
                                        start = VeloxSpace.edge,
                                        end = VeloxSpace.edge,
                                    ),
                            ) {
                                headerBody()
                            }
                        }
                    }
                }
                itemsIndexedEpisodes(episodes) { item ->
                    EpisodeRow(
                        item = item,
                        fmt = fmt,
                        isPhone = true,
                        nextUp = nextUp,
                        backdropKey = detail.artwork?.backdropKey,
                        posterKey = detail.artwork?.posterKey,
                        modifier = Modifier.padding(horizontal = VeloxSpace.edge),
                        onPlay = onPlayEpisode,
                        onUnavailable = onOfflineEpisode,
                    )
                }
                item(key = "footer") {
                    Spacer(Modifier.height(48.dp).navigationBarsPadding())
                }
            }
        }
        if (scrimVisible) {
            PhoneStatusScrim(scrollPx = 1, modifier = Modifier.align(Alignment.TopCenter))
        }
        if (scrolledPastTitle) {
            SeriesPhoneTopBar(
                title = detail.show.title,
                seasons = detail.seasons,
                selectedId = selected?.season?.id,
                onSelect = onSeasonSelect,
                modifier = Modifier.align(Alignment.TopCenter),
            )
        }
        BackButton(
            onClick = onBack,
            modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(start = 16.dp, top = 10.dp),
        )
    }
}

private fun androidx.compose.foundation.lazy.LazyListScope.itemsIndexedEpisodes(
    episodes: List<EpisodeWithProgress>,
    itemContent: @Composable (EpisodeWithProgress) -> Unit,
) {
    items(episodes, key = { it.episode.id }) { item -> itemContent(item) }
}

@Composable
private fun SeriesPhoneTopBar(
    title: String,
    seasons: List<SeasonDetail>,
    selectedId: Long?,
    onSelect: (SeasonDetail) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    Column(modifier.fillMaxWidth()) {
        Box(
            Modifier
                .fillMaxWidth()
                .background(colors.g)
                .statusBarsPadding()
                .padding(start = 72.dp, end = 16.dp, top = 4.dp, bottom = 8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = title,
                    color = colors.tx,
                    style = VeloxType.sectionTitle,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                SeasonDropdownButton(
                    seasons = seasons,
                    selectedId = selectedId,
                    onSelect = onSelect,
                )
            }
        }
    }
}

@Composable
private fun SeriesPadLandscape(
    detail: ShowDetail,
    selectedSeason: SeasonDetail?,
    allEpisodes: List<Pair<SeasonDetail, EpisodeWithProgress>>,
    nextUp: NextUp?,
    listState: LazyListState,
    leftScroll: androidx.compose.foundation.ScrollState,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    onPlay: () -> Unit,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onMore: () -> Unit,
    onSeasonSelect: (SeasonDetail) -> Unit,
    onPlayEpisode: (EpisodeWithProgress, Long) -> Unit,
    onOfflineEpisode: () -> Unit,
    onBack: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
    val hasPoster = !detail.artwork?.posterKey.isNullOrBlank()
    val artKey = detail.artwork?.backdropKey ?: detail.artwork?.posterKey
    val episodes = selectedSeason?.episodes.orEmpty()
    val targetIndex = nextUp?.let { nu ->
        if (selectedSeason?.season?.id == nu.seasonId) episodes.indexOfFirst { it.episode.id == nu.episodeId } else -1
    } ?: -1
    LaunchedEffect(selectedSeason?.season?.id, nextUp?.episodeId, episodes.size) {
        revealTargetIfNeeded(listState, targetIndex)
    }
    Box(Modifier.fillMaxSize().background(colors.g)) {
        if (!hasBackdrop && hasPoster) {
            PhoneAmbientBackground(detail.artwork?.posterKey, Modifier.fillMaxSize())
        }
        Row(Modifier.fillMaxSize()) {
            if (hasBackdrop) {
                Box(Modifier.width(520.dp).fillMaxHeight().background(Color(0xFF0A0A0C))) {
                    ArtImage(artKey, Modifier.fillMaxSize())
                    Box(
                        Modifier.fillMaxSize().background(
                            Brush.horizontalGradient(
                                0f to Color.Transparent,
                                0.60f to Color.Transparent,
                                0.98f to Color(0xFF0A0A0C),
                            ),
                        ),
                    )
                    Box(
                        Modifier.fillMaxSize().background(
                            Brush.verticalGradient(
                                0f to Color(0xFF0A0A0C).copy(alpha = 0.3f),
                                0.26f to Color(0xFF0A0A0C).copy(alpha = 0f),
                                0.40f to Color(0xFF0A0A0C).copy(alpha = 0.1f),
                                0.86f to Color(0xFF0A0A0C),
                                1f to Color(0xFF0A0A0C),
                            ),
                        ),
                    )
                    Column(
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .fillMaxWidth()
                            .heightIn(max = 720.dp)
                            .verticalScroll(leftScroll)
                            .navigationBarsPadding()
                            .padding(start = 48.dp, end = 40.dp, bottom = 44.dp),
                    ) {
                        SeriesInfoBlock(
                            detail = detail,
                            playLabel = playLabel,
                            playEnabled = playEnabled,
                            isReconnect = isReconnect,
                            offlineNotice = offlineNotice,
                            onPlay = onPlay,
                            watched = watched,
                            saving = saving,
                            onToggleWatched = onToggleWatched,
                            onMore = onMore,
                            isTablet = true,
                            darkOverlay = true,
                        )
                        if (!detail.show.overview.isNullOrBlank()) {
                            Spacer(Modifier.height(16.dp))
                            SynopsisText(text = detail.show.overview, color = Color(0xFFD8D5CE))
                        }
                    }
                }
            } else {
                Box(Modifier.width(520.dp).fillMaxHeight()) {
                    Column(
                        modifier = Modifier
                            .align(Alignment.BottomStart)
                            .fillMaxWidth()
                            .heightIn(max = 720.dp)
                            .verticalScroll(leftScroll)
                            .navigationBarsPadding()
                            .padding(start = 48.dp, end = 40.dp, bottom = 44.dp),
                    ) {
                        if (hasPoster) {
                            val posterDesc = stringResource(R.string.cd_poster_art)
                            ArtImage(
                                artKey = detail.artwork?.posterKey,
                                modifier = Modifier
                                    .width(200.dp)
                                    .height(300.dp)
                                    .clip(RoundedCornerShape(14.dp))
                                    .semantics { contentDescription = posterDesc },
                            )
                            Spacer(Modifier.height(22.dp))
                        }
                        SeriesInfoBlock(
                            detail = detail,
                            playLabel = playLabel,
                            playEnabled = playEnabled,
                            isReconnect = isReconnect,
                            offlineNotice = offlineNotice,
                            onPlay = onPlay,
                            watched = watched,
                            saving = saving,
                            onToggleWatched = onToggleWatched,
                            onMore = onMore,
                            isTablet = true,
                            darkOverlay = false,
                        )
                        if (!detail.show.overview.isNullOrBlank()) {
                            Spacer(Modifier.height(16.dp))
                            SynopsisText(text = detail.show.overview, color = colors.t2)
                        }
                    }
                }
            }
            Column(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .then(if (hasBackdrop) Modifier.background(colors.g) else Modifier)
                    .statusBarsPadding()
                    .navigationBarsPadding(),
            ) {
                if (detail.seasons.size > 1) {
                    Box(Modifier.padding(start = 28.dp, end = 40.dp, top = 24.dp, bottom = 12.dp)) {
                        SeasonSelector(
                            seasons = detail.seasons,
                            selectedId = selectedSeason?.season?.id,
                            onSelect = onSeasonSelect,
                        )
                    }
                }
                LazyColumn(
                    state = listState,
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(start = 28.dp, end = 40.dp, top = 8.dp, bottom = 40.dp),
                ) {
                    items(episodes, key = { it.episode.id }) { item ->
                        EpisodeRow(
                            item = item,
                            fmt = fmt,
                            isPhone = false,
                            nextUp = nextUp,
                            backdropKey = detail.artwork?.backdropKey,
                            posterKey = detail.artwork?.posterKey,
                            modifier = Modifier.fillMaxWidth(),
                            onPlay = onPlayEpisode,
                            onUnavailable = onOfflineEpisode,
                        )
                    }
                }
            }
        }
        BackButton(
            onClick = onBack,
            modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(start = 28.dp, top = 12.dp),
        )
    }
}

@Composable
private fun SeriesPadPortrait(
    detail: ShowDetail,
    selectedSeason: SeasonDetail?,
    allEpisodes: List<Pair<SeasonDetail, EpisodeWithProgress>>,
    nextUp: NextUp?,
    listState: LazyListState,
    leftScroll: androidx.compose.foundation.ScrollState,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    onPlay: () -> Unit,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onMore: () -> Unit,
    onSeasonSelect: (SeasonDetail) -> Unit,
    onPlayEpisode: (EpisodeWithProgress, Long) -> Unit,
    onOfflineEpisode: () -> Unit,
    onBack: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
    val hasPoster = !detail.artwork?.posterKey.isNullOrBlank()
    val artKey = detail.artwork?.backdropKey ?: detail.artwork?.posterKey
    val episodes = selectedSeason?.episodes.orEmpty()
    val targetIndex = nextUp?.let { nu ->
        if (selectedSeason?.season?.id == nu.seasonId) episodes.indexOfFirst { it.episode.id == nu.episodeId } else -1
    } ?: -1
    LaunchedEffect(selectedSeason?.season?.id, nextUp?.episodeId, episodes.size) {
        revealTargetIfNeeded(listState, targetIndex)
    }
    Box(Modifier.fillMaxSize().background(colors.g)) {
        if (!hasBackdrop && hasPoster) {
            PhoneAmbientBackground(detail.artwork?.posterKey, Modifier.fillMaxSize())
        }
        Column(Modifier.fillMaxSize()) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .height(if (!hasBackdrop && hasPoster) 520.dp else 560.dp)
                    .then(if (hasBackdrop) Modifier.background(Color(0xFF0A0A0C)) else Modifier),
            ) {
                if (hasBackdrop) {
                    ArtImage(artKey, Modifier.fillMaxSize())
                    Box(
                        Modifier.fillMaxSize().background(
                            Brush.verticalGradient(
                                0f to Color(0xFF0A0A0C).copy(alpha = 0.3f),
                                0.26f to Color(0xFF0A0A0C).copy(alpha = 0f),
                                0.40f to Color(0xFF0A0A0C).copy(alpha = 0.1f),
                                0.86f to Color(0xFF0A0A0C),
                                1f to Color(0xFF0A0A0C),
                            ),
                        ),
                    )
                }
                Column(
                    modifier = Modifier
                        .align(Alignment.BottomStart)
                        .fillMaxWidth()
                        .heightIn(max = 560.dp)
                        .verticalScroll(leftScroll)
                        .padding(start = 40.dp, end = 40.dp, bottom = 40.dp),
                ) {
                    if (!hasBackdrop && hasPoster) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.Bottom,
                        ) {
                            val posterDesc = stringResource(R.string.cd_poster_art)
                            ArtImage(
                                artKey = detail.artwork?.posterKey,
                                modifier = Modifier
                                    .width(176.dp)
                                    .height(264.dp)
                                    .clip(RoundedCornerShape(14.dp))
                                    .semantics { contentDescription = posterDesc },
                            )
                            Spacer(Modifier.width(32.dp))
                            Column(Modifier.weight(1f)) {
                                SeriesInfoBlock(
                                    detail = detail,
                                    playLabel = playLabel,
                                    playEnabled = playEnabled,
                                    isReconnect = isReconnect,
                                    offlineNotice = offlineNotice,
                                    onPlay = onPlay,
                                    watched = watched,
                                    saving = saving,
                                    onToggleWatched = onToggleWatched,
                                    onMore = onMore,
                                    isTablet = true,
                                    darkOverlay = false,
                                )
                                if (!detail.show.overview.isNullOrBlank()) {
                                    Spacer(Modifier.height(12.dp))
                                    SynopsisText(text = detail.show.overview, color = colors.t2)
                                }
                            }
                        }
                    } else {
                        SeriesInfoBlock(
                            detail = detail,
                            playLabel = playLabel,
                            playEnabled = playEnabled,
                            isReconnect = isReconnect,
                            offlineNotice = offlineNotice,
                            onPlay = onPlay,
                            watched = watched,
                            saving = saving,
                            onToggleWatched = onToggleWatched,
                            onMore = onMore,
                            isTablet = true,
                            darkOverlay = hasBackdrop,
                        )
                        if (!detail.show.overview.isNullOrBlank()) {
                            Spacer(Modifier.height(16.dp))
                            SynopsisText(
                                text = detail.show.overview,
                                color = if (hasBackdrop) Color(0xFFD8D5CE) else colors.t2,
                            )
                        }
                    }
                }
            }
            if (detail.seasons.size > 1) {
                Box(Modifier.padding(start = 40.dp, end = 40.dp, top = 20.dp, bottom = 12.dp)) {
                    SeasonSelector(
                        seasons = detail.seasons,
                        selectedId = selectedSeason?.season?.id,
                        onSelect = onSeasonSelect,
                    )
                }
            }
            LazyColumn(
                state = listState,
                modifier = Modifier.weight(1f).fillMaxWidth(),
                contentPadding = PaddingValues(start = 40.dp, end = 40.dp, top = 8.dp, bottom = 40.dp),
            ) {
                items(episodes, key = { it.episode.id }) { item ->
                    EpisodeRow(
                        item = item,
                        fmt = fmt,
                        isPhone = false,
                        nextUp = nextUp,
                        backdropKey = detail.artwork?.backdropKey,
                        posterKey = detail.artwork?.posterKey,
                        modifier = Modifier.fillMaxWidth(),
                        onPlay = onPlayEpisode,
                        onUnavailable = onOfflineEpisode,
                    )
                }
            }
        }
        BackButton(
            onClick = onBack,
            modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(start = 28.dp, top = 12.dp),
        )
    }
}

private suspend fun revealTargetIfNeeded(listState: LazyListState, targetIndex: Int) {
    if (targetIndex < 0) return
    withFrameNanos { }
    withFrameNanos { }
    val info = listState.layoutInfo.visibleItemsInfo.find { it.index == targetIndex }
    val start = listState.layoutInfo.viewportStartOffset
    val end = listState.layoutInfo.viewportEndOffset
    val fullyVisible = info != null && info.offset >= start && info.offset + info.size <= end
    if (!fullyVisible) {
        listState.scrollToItem(targetIndex)
        withFrameNanos { }
    }
}

@Composable
private fun seasonName(season: SeasonDetail): String {
    val number = season.season.seasonNumber
    val title = season.season.title?.takeIf { it.isNotBlank() }
    return when {
        number == 0 -> stringResource(R.string.season_special)
        title != null -> title
        else -> stringResource(R.string.season_label, number)
    }
}

@Composable
private fun SeasonSelector(
    seasons: List<SeasonDetail>,
    selectedId: Long?,
    onSelect: (SeasonDetail) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val segmentsDesc = stringResource(R.string.cd_season_segments)
    if (seasons.isEmpty()) return
    if (seasons.size <= 4) {
        Row(
            modifier = Modifier
                .width(300.dp)
                .height(44.dp)
                .clip(RoundedCornerShape(VeloxRadii.segment))
                .background(colors.sgb)
                .semantics { contentDescription = segmentsDesc },
        ) {
            seasons.forEach { season ->
                val selected = season.season.id == selectedId
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .height(44.dp)
                        .clip(RoundedCornerShape(11.dp))
                        .background(if (selected) colors.sgo else Color.Transparent)
                        .selectable(selected = selected, role = Role.Tab) { onSelect(season) }
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = seasonName(season),
                        color = if (selected) colors.tx else colors.t2,
                        style = VeloxType.spec.copy(fontWeight = FontWeight.Medium),
                        textAlign = TextAlign.Center,
                        maxLines = 2,
                    )
                }
            }
        }
    } else {
        val current = seasons.firstOrNull { it.season.id == selectedId } ?: seasons.first()
        SeasonDropdownButton(seasons = seasons, selectedId = current.season.id, onSelect = onSelect)
    }
}

@Composable
private fun SeasonDropdownButton(
    seasons: List<SeasonDetail>,
    selectedId: Long?,
    onSelect: (SeasonDetail) -> Unit,
) {
    val colors = LocalVeloxColors.current
    var open by remember { mutableStateOf(false) }
    val current = seasons.firstOrNull { it.season.id == selectedId } ?: seasons.firstOrNull()
    BackHandler(enabled = open) { open = false }
    Box {
        Row(
            modifier = Modifier
                .heightIn(min = 48.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(colors.sgb)
                .clickable(role = Role.Button) { open = true },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = current?.let { seasonName(it) } ?: "",
                color = colors.tx,
                style = VeloxType.spec.copy(fontWeight = FontWeight.Medium),
                modifier = Modifier.padding(start = 14.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            )
            Icon(
                imageVector = Icons.Default.KeyboardArrowDown,
                contentDescription = stringResource(R.string.cd_seasons),
                tint = colors.t2,
                modifier = Modifier.padding(end = 10.dp).size(18.dp),
            )
        }
        DropdownMenu(
            expanded = open,
            onDismissRequest = { open = false },
            modifier = Modifier.heightIn(max = 360.dp),
        ) {
            seasons.forEach { season ->
                val selected = season.season.id == current?.season?.id
                DropdownMenuItem(
                    text = {
                        Text(
                            text = seasonName(season),
                            color = if (selected) colors.lpt else colors.tx,
                            style = VeloxType.rowTitle,
                        )
                    },
                    trailingIcon = if (selected) {
                        {
                            Icon(
                                imageVector = Icons.Default.Check,
                                contentDescription = null,
                                tint = colors.lpt,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    } else null,
                    onClick = {
                        open = false
                        onSelect(season)
                    },
                    modifier = Modifier.semantics { this.selected = selected },
                )
            }
        }
    }
}

@Composable
private fun EpisodeRow(
    item: EpisodeWithProgress,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
    isPhone: Boolean,
    nextUp: NextUp?,
    backdropKey: String?,
    posterKey: String?,
    modifier: Modifier = Modifier,
    onPlay: (EpisodeWithProgress, Long) -> Unit,
    onUnavailable: () -> Unit = {},
) {
    val colors = LocalVeloxColors.current
    val ep = item.episode
    val progress = item.progress
    val watched = progress?.effectivelyWatched == true
    val isCurrent = nextUp?.episodeId == ep.id
    val currentInProgress = isCurrent && nextUp?.inProgress == true
    val available = item.available
    val titleColor = when {
        isCurrent -> colors.lpt
        watched -> colors.dm
        else -> colors.tx
    }
    val subColor = colors.dm
    val title = stringResource(R.string.episode_label, ep.episodeNumber, ep.title)
    val epDuration = formatDuration(ep.runtimeMs, fmt)
    val sub = when {
        currentInProgress && progress != null -> formatRemaining(progress, fmt)
        watched -> stringResource(R.string.episode_watched)
        isCurrent && progress != null && isInProgress(progress.positionMs, progress.durationMs) -> formatRemaining(progress, fmt)
        else -> epDuration
    }
    val artKey = item.stillKey?.takeIf { it.isNotBlank() }
        ?: backdropKey?.takeIf { it.isNotBlank() }
    val resumeMs = when {
        isCurrent && nextUp != null && nextUp.inProgress -> nextUp.startMs
        progress != null && isInProgress(progress.positionMs, progress.durationMs) -> progress.positionMs
        else -> 0L
    }
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clickable(role = Role.Button) {
                if (available) onPlay(item, resumeMs) else onUnavailable()
            }
            .padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Box(
            modifier = Modifier
                .width(if (isPhone) 132.dp else 190.dp)
                .aspectRatio(16f / 9f)
                .then(if (available) Modifier else Modifier.alpha(0.4f))
                .clip(RoundedCornerShape(VeloxRadii.thumb)),
        ) {
            if (artKey != null) {
                ArtImage(
                    artKey = artKey,
                    modifier = Modifier.fillMaxSize().background(colors.rs),
                )
            } else {
                Box(
                    Modifier.fillMaxSize().background(
                        if (colors.isDark) colors.rs else Color.Black.copy(alpha = 0.05f)
                    ),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = ep.episodeNumber.toString(),
                        color = colors.dm,
                        style = VeloxType.sectionTitle.copy(fontWeight = FontWeight.SemiBold, fontSize = 20.sp),
                    )
                }
            }
            if (progress != null && !watched && progress.ratio > 0f) {
                Box(
                    Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(3.dp)
                        .background(Color.White.copy(alpha = 0.24f)),
                ) {
                    Box(Modifier.fillMaxWidth(progress.ratio).fillMaxHeight().background(colors.lp))
                }
            }
        }
        Column(Modifier.weight(1f)) {
            Text(
                text = title,
                color = titleColor,
                style = if (isPhone) VeloxType.episodeTitle else VeloxType.episodeTitlePad,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            if (sub.isNotBlank()) {
                Text(
                    text = sub,
                    color = subColor,
                    style = VeloxType.small,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (!isPhone && !ep.overview.isNullOrBlank()) {
                Text(
                    text = ep.overview,
                    color = colors.dm,
                    style = VeloxType.small,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 3.dp),
                )
            }
        }
        if (watched) {
            Icon(
                imageVector = Icons.Default.Check,
                contentDescription = null,
                tint = colors.dm,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}
