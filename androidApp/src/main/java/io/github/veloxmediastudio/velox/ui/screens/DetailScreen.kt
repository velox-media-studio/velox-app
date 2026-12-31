package io.github.veloxmediastudio.velox.ui.screens

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContentScope
import androidx.compose.animation.SharedTransitionScope
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredHeight
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import io.github.veloxmediastudio.velox.ui.components.Cloud
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.FirstBaseline
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.LoadUiState
import io.github.veloxmediastudio.velox.data.MainAction
import io.github.veloxmediastudio.velox.data.audioTracksForVersion
import io.github.veloxmediastudio.velox.data.castPeople
import io.github.veloxmediastudio.velox.data.subtitleTracksForVersion
import io.github.veloxmediastudio.velox.data.isVersionPlayable
import io.github.veloxmediastudio.velox.data.libraryFileName
import io.github.veloxmediastudio.velox.data.moviePresentation
import io.github.veloxmediastudio.velox.data.preferredVersionFileId
import io.github.veloxmediastudio.velox.data.model.MediaQuality
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.MovieVersion
import io.github.veloxmediastudio.velox.data.versionPlayState
import io.github.veloxmediastudio.velox.ui.components.ActionButtons
import io.github.veloxmediastudio.velox.ui.components.ArtImage
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.ErrorState
import io.github.veloxmediastudio.velox.ui.components.FileInfoOverlay
import io.github.veloxmediastudio.velox.ui.components.GlassInfoCard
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
import io.github.veloxmediastudio.velox.ui.format.formatClock
import io.github.veloxmediastudio.velox.ui.format.formatDuration
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.format.specLabels
import io.github.veloxmediastudio.velox.ui.format.versionTitle
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.VeloxDarkColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxSpace
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import io.github.veloxmediastudio.velox.ui.theme.glass
import io.github.veloxmediastudio.velox.ui.theme.phoneStatusWhiteIcons
import io.github.veloxmediastudio.velox.ui.theme.topScrimAlphaForGrid
import kotlinx.coroutines.delay

typealias MovieDetailState = LoadUiState<MovieDetail>

@Composable
fun DetailScreen(
    state: MovieDetailState,
    initialQualityOpen: Boolean,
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
        is LoadUiState.Success -> DetailContent(
            detail = state.detail,
            initialQualityOpen = initialQualityOpen || initialOpen == "quality",
            initialMoreOpen = initialOpen == "more",
            initialInfoOpen = initialOpen == "info",
            onBack = onBack,
            onPlay = onPlay,
            onSetWatched = onSetWatched,
            onReconnect = onRetry,
            saving = saving,
        )
    }
}

@Composable
private fun DetailContent(
    detail: MovieDetail,
    initialQualityOpen: Boolean,
    initialMoreOpen: Boolean,
    initialInfoOpen: Boolean,
    onBack: () -> Unit,
    onPlay: (String, Long?, Long, String?) -> Unit,
    onSetWatched: (Boolean, () -> Unit) -> Unit,
    onReconnect: () -> Unit,
    saving: Boolean,
) {
    val fmt = rememberFormatStrings()
    val context = LocalContext.current
    var hint by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(hint) {
        if (hint != null) {
            delay(8000)
            hint = null
        }
    }
    val versions = detail.versions
    val initialPreferred = remember(detail.movie.id) {
        preferredVersionFileId(versions, detail.progress) ?: 0L
    }
    var preferredFileId by rememberSaveable(detail.movie.id) {
        mutableLongStateOf(initialPreferred)
    }
    val presentation = remember(detail, preferredFileId, fmt) {
        moviePresentation(detail, preferredFileId.takeIf { it != 0L }, fmt)
    }
    val version = presentation.effectiveVersion
    val preferredVersion = presentation.preferredVersion
    val offline = presentation.mainAction == MainAction.Reconnect
    val isReconnect = offline
    var qualityId by rememberSaveable(detail.movie.id) { mutableStateOf("") }
    val quality = version?.qualities?.firstOrNull { it.id == qualityId }
        ?: version?.qualities?.firstOrNull { it.id == "original" }
        ?: version?.qualities?.firstOrNull()
    var qualityOpen by rememberSaveable(detail.movie.id) { mutableStateOf(initialQualityOpen) }
    var moreOpen by rememberSaveable(detail.movie.id) { mutableStateOf(initialMoreOpen) }
    var infoOpen by rememberSaveable(detail.movie.id) { mutableStateOf(initialInfoOpen) }
    val phoneScroll = rememberScrollState()
    val padLeftScroll = rememberScrollState()
    val padCardScroll = rememberScrollState()

    val playState = preferredVersion?.let { versionPlayState(detail, it) }
    val playStartMs = if (presentation.inProgress) playState?.playStartMs ?: 0L else 0L
    val hasMultipleQualities = version?.hasMultipleQualities == true && !isReconnect
    val watched = presentation.watched
    val fileInfo = buildFileInfo(version?.file, version?.sourceName, fmt)
    val backdropGrid = rememberSampleGrid(detail.artwork?.backdropKey)

    val onToggleWatched: () -> Unit = {
        if (!saving) {
            onSetWatched(!watched) {
                hint = context.getString(R.string.toast_save_failed)
            }
        }
    }
    val onChooseVersion: (MovieVersion) -> Unit = { chosen ->
        if (isVersionPlayable(chosen)) {
            preferredFileId = chosen.file.id
            qualityId = chosen.qualities.firstOrNull()?.id ?: ""
            qualityOpen = false
        } else {
            hint = fmt.offlineCannotPlay
        }
    }
    val onPlayCurrent: () -> Unit = {
        if (isReconnect) {
            onReconnect()
        } else if (version != null && isVersionPlayable(version)) {
            onPlay(
                detail.movie.title,
                version.file.id,
                playStartMs,
                quality?.id,
            )
        }
    }
    val onPlayFromStart: () -> Unit = {
        if (version != null && isVersionPlayable(version)) {
            onPlay(detail.movie.title, version.file.id, 0L, quality?.id)
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val isTablet = maxWidth >= 600.dp
        val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
        val topOverlayAlpha = remember(backdropGrid, maxHeight) {
            val grid = backdropGrid
            if (grid == null || maxHeight.value <= 0f) 0f else {
                topScrimAlphaForGrid(grid, (110f / maxHeight.value).coerceIn(0.01f, 1f), maxAlpha = 0.6f)
            }
        }
        if (isTablet) {
            val tabletColors = if (hasBackdrop) VeloxDarkColors else LocalVeloxColors.current
            CompositionLocalProvider(LocalVeloxColors provides tabletColors) {
                SystemBarAppearance(darkBackground = if (hasBackdrop) true else tabletColors.isDark)
                val landscape = maxWidth > maxHeight
                if (landscape) {
                    DetailPadLandscape(
                        detail = detail,
                        version = version,
                        quality = quality,
                        hasMultipleQualities = hasMultipleQualities,
                        qualityOpen = qualityOpen,
                        onQualityOpenChange = { qualityOpen = it },
                        onQualitySelect = { qualityId = it; qualityOpen = false },
                        onChooseVersion = onChooseVersion,
                        playLabel = presentation.buttonLabel,
                        playEnabled = if (isReconnect) true else version != null,
                        isReconnect = isReconnect,
                        offlineNotice = presentation.offlineNotice,
                        showFromBeginning = presentation.showFromBeginning,
                        watched = watched,
                        saving = saving,
                        onToggleWatched = onToggleWatched,
                        onPlay = onPlayCurrent,
                        onPlayFromStart = onPlayFromStart,
                        onMore = { moreOpen = true },
                        leftScroll = padLeftScroll,
                        cardScroll = padCardScroll,
                        topOverlayAlpha = topOverlayAlpha,
                        onBack = onBack,
                    )
                } else {
                    DetailPadPortrait(
                        detail = detail,
                        version = version,
                        quality = quality,
                        hasMultipleQualities = hasMultipleQualities,
                        qualityOpen = qualityOpen,
                        onQualityOpenChange = { qualityOpen = it },
                        onQualitySelect = { qualityId = it; qualityOpen = false },
                        onChooseVersion = onChooseVersion,
                        playLabel = presentation.buttonLabel,
                        playEnabled = if (isReconnect) true else version != null,
                        isReconnect = isReconnect,
                        offlineNotice = presentation.offlineNotice,
                        showFromBeginning = presentation.showFromBeginning,
                        watched = watched,
                        saving = saving,
                        onToggleWatched = onToggleWatched,
                        onPlay = onPlayCurrent,
                        onPlayFromStart = onPlayFromStart,
                        onMore = { moreOpen = true },
                        scroll = padLeftScroll,
                        cardScroll = padCardScroll,
                        topOverlayAlpha = topOverlayAlpha,
                        onBack = onBack,
                    )
                }
            }
        } else {
            DetailPhone(
                detail = detail,
                version = version,
                quality = quality,
                hasMultipleQualities = hasMultipleQualities,
                qualityOpen = qualityOpen,
                onQualityOpenChange = { qualityOpen = it },
                onQualitySelect = { qualityId = it; qualityOpen = false },
                onChooseVersion = onChooseVersion,
                playLabel = presentation.buttonLabel,
                playEnabled = if (isReconnect) true else version != null,
                isReconnect = isReconnect,
                offlineNotice = presentation.offlineNotice,
                showFromBeginning = presentation.showFromBeginning,
                watched = watched,
                saving = saving,
                onToggleWatched = onToggleWatched,
                onPlay = onPlayCurrent,
                onPlayFromStart = onPlayFromStart,
                onMore = { moreOpen = true },
                scroll = phoneScroll,
                onBack = onBack,
            )
        }
        if (moreOpen) {
            MoreMenuOverlay(
                title = detail.movie.title,
                isTablet = isTablet,
                onDismiss = { moreOpen = false },
                onFileInfo = {
                    moreOpen = false
                    infoOpen = true
                },
            )
        }
        if (infoOpen) {
            FileInfoOverlay(
                data = fileInfo,
                isTablet = isTablet,
                onDismiss = { infoOpen = false },
            )
        }
        if (hint != null) {
            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .navigationBarsPadding()
                    .padding(bottom = 36.dp)
                    .clip(RoundedCornerShape(22.dp))
                    .background(LocalVeloxColors.current.sh)
                    .padding(horizontal = 18.dp, vertical = 10.dp),
            ) {
                Text(text = hint ?: "", color = LocalVeloxColors.current.tx, style = VeloxType.small)
            }
        }
    }
}

@Composable
private fun versionSubtitle(
    version: MovieVersion,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
): String {
    val size = formatFileSize(version.file.metadata.sizeBytes, fmt)
    val source = version.sourceName
    return if (isVersionPlayable(version)) {
        stringResource(R.string.version_source_description, size, source)
    } else {
        stringResource(
            R.string.version_source_description_offline,
            size,
            source,
            stringResource(R.string.offline_version_label),
        )
    }
}

@Composable
private fun DetailPhone(
    detail: MovieDetail,
    version: MovieVersion?,
    quality: MediaQuality?,
    hasMultipleQualities: Boolean,
    qualityOpen: Boolean,
    onQualityOpenChange: (Boolean) -> Unit,
    onQualitySelect: (String) -> Unit,
    onChooseVersion: (MovieVersion) -> Unit,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    showFromBeginning: Boolean,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onPlay: () -> Unit,
    onPlayFromStart: () -> Unit,
    onMore: () -> Unit,
    scroll: androidx.compose.foundation.ScrollState,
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
    val thresholdPx = remember(density) { with(density) { 200.dp.roundToPx() } }
    val scrolledPast200 by remember { derivedStateOf { scroll.value > thresholdPx } }
    val scrolledAny by remember { derivedStateOf { scroll.value > 0 } }
    val actors = remember(detail.people) { castPeople(detail.people) }
    val scrimVisible = scrolledAny && (dark || scrolledPast200 || !hasBackdrop)
    val statusGrid = rememberSampleGrid(detail.artwork?.backdropKey)
    val stripPx = with(density) { 54.dp.toPx() }
    val heroPx = with(density) { heroHeight.toPx() }
    val statusBackgroundDark by remember(statusGrid, colors, hasBackdrop, scrimVisible, heroPx, stripPx) {
        derivedStateOf {
            phoneStatusWhiteIcons(
                grid = statusGrid,
                colors = colors,
                hasBackdrop = hasBackdrop,
                scrollPx = scroll.value.toFloat(),
                heroHeightPx = heroPx,
                stripHeightPx = stripPx,
                scrimVisible = scrimVisible,
            )
        }
    }
    SystemBarAppearance(darkBackground = statusBackgroundDark)
    BackHandler(enabled = qualityOpen) { onQualityOpenChange(false) }
    val posterDesc = stringResource(R.string.cd_poster_art)
    Box(Modifier.fillMaxSize().background(colors.g)) {
        PhoneAmbientBackground(ambientKey)
        if (posterOnly) {
            PhonePosterBackdrop(detail.artwork?.posterKey, Modifier.align(Alignment.TopCenter))
        }
        Box(Modifier.fillMaxSize().clipToBounds()) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(scroll),
            ) {
                if (hasBackdrop) {
                    Box(Modifier.fillMaxWidth()) {
                        PhoneHeroImage(
                            artKey = detail.artwork?.backdropKey,
                            height = heroHeight,
                            scrollProvider = { scroll.value },
                        )
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(
                                    top = if (dark) heroHeight - VeloxSpace.heroOverlap else heroHeight + 20.dp,
                                    start = VeloxSpace.edge,
                                    end = VeloxSpace.edge,
                                )
                                .navigationBarsPadding(),
                        ) {
                            MainInfoContent(
                                detail = detail,
                                version = version,
                                quality = quality,
                                hasMultipleQualities = hasMultipleQualities,
                                qualityOpen = qualityOpen,
                                onQualityOpenChange = onQualityOpenChange,
                                onQualitySelect = onQualitySelect,
                                onChooseVersion = onChooseVersion,
                                darkOverlay = dark,
                                titleBackground = if (dark) Color(0xFF0A0A0C) else colors.g,
                                playLabel = playLabel,
                                playEnabled = playEnabled,
                                isReconnect = isReconnect,
                                offlineNotice = offlineNotice,
                                showFromBeginning = showFromBeginning,
                                watched = watched,
                                saving = saving,
                                onToggleWatched = onToggleWatched,
                                onPlay = onPlay,
                                onPlayFromStart = onPlayFromStart,
                                onMore = onMore,
                                titleCompact = true,
                                playTablet = false,
                                isTablet = false,
                                fmt = fmt,
                                actors = actors,
                            )
                        }
                    }
                } else {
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
                            )
                            .navigationBarsPadding(),
                    ) {
                        MainInfoContent(
                            detail = detail,
                            version = version,
                            quality = quality,
                            hasMultipleQualities = hasMultipleQualities,
                            qualityOpen = qualityOpen,
                            onQualityOpenChange = onQualityOpenChange,
                            onQualitySelect = onQualitySelect,
                            onChooseVersion = onChooseVersion,
                            darkOverlay = false,
                            titleBackground = colors.g,
                            playLabel = playLabel,
                            playEnabled = playEnabled,
                            isReconnect = isReconnect,
                            offlineNotice = offlineNotice,
                            showFromBeginning = showFromBeginning,
                            watched = watched,
                            saving = saving,
                            onToggleWatched = onToggleWatched,
                            onPlay = onPlay,
                            onPlayFromStart = onPlayFromStart,
                            onMore = onMore,
                            titleCompact = true,
                            playTablet = false,
                            isTablet = false,
                            fmt = fmt,
                            actors = actors,
                        )
                    }
                }
            }
        }
        if (scrimVisible) {
            PhoneStatusScrim(scrollPx = 1, modifier = Modifier.align(Alignment.TopCenter))
        }
        BackButton(
            onClick = onBack,
            modifier = Modifier.align(Alignment.TopStart).statusBarsPadding().padding(start = 16.dp, top = 10.dp),
        )
    }
}

@Composable
private fun MainInfoContent(
    detail: MovieDetail,
    version: MovieVersion?,
    quality: MediaQuality?,
    hasMultipleQualities: Boolean,
    qualityOpen: Boolean,
    onQualityOpenChange: (Boolean) -> Unit,
    onQualitySelect: (String) -> Unit,
    onChooseVersion: (MovieVersion) -> Unit,
    darkOverlay: Boolean,
    titleBackground: Color,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    showFromBeginning: Boolean,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onPlay: () -> Unit,
    onPlayFromStart: () -> Unit,
    onMore: () -> Unit,
    titleCompact: Boolean,
    playTablet: Boolean,
    isTablet: Boolean,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
    actors: List<io.github.veloxmediastudio.velox.data.model.Person>,
) {
    val colors = LocalVeloxColors.current
    MainInfoColumn(
        detail = detail,
        version = version,
        quality = quality,
        hasMultipleQualities = hasMultipleQualities,
        qualityOpen = qualityOpen,
        onQualityOpenChange = onQualityOpenChange,
        onQualitySelect = onQualitySelect,
        titleCompact = titleCompact,
        darkOverlay = darkOverlay,
        titleBackground = titleBackground,
        playLabel = playLabel,
        playEnabled = playEnabled,
        isReconnect = isReconnect,
        offlineNotice = offlineNotice,
        playTablet = playTablet,
        onPlay = onPlay,
        onPlayLongClick = if (hasMultipleQualities && !isReconnect) ({ onQualityOpenChange(true) }) else null,
        showFromBeginning = showFromBeginning,
        onFromBeginning = onPlayFromStart,
        watched = watched,
        saving = saving,
        onToggleWatched = onToggleWatched,
        onMore = onMore,
        isTablet = isTablet,
    )
    if (!detail.movie.overview.isNullOrBlank()) {
        Spacer(Modifier.height(18.dp))
        SynopsisText(
            text = detail.movie.overview,
            color = if (darkOverlay) Color(0xFFD8D5CE) else colors.t2,
        )
    }
    if (detail.versions.isNotEmpty()) {
        SectionTitleBlock(stringResource(R.string.versions), Modifier.padding(top = 26.dp, bottom = 10.dp))
        GlassInfoCard(Modifier.fillMaxWidth(), darkPanel = false, solid = true, shape = RoundedCornerShape(VeloxRadii.card)) {
            Column {
                detail.versions.forEach { v ->
                    VersionRow(
                        version = v,
                        fmt = fmt,
                        selected = v.file.id == version?.file?.id,
                        compact = false,
                        onClick = { onChooseVersion(v) },
                    )
                }
            }
        }
    }
    val audioTracks = audioTracksForVersion(detail, version)
    val subtitleTracks = subtitleTracksForVersion(detail, version)
    if (audioTracks.isNotEmpty() || subtitleTracks.isNotEmpty()) {
        Spacer(Modifier.height(20.dp))
        GlassInfoCard(Modifier.fillMaxWidth(), darkPanel = false, solid = true, shape = RoundedCornerShape(VeloxRadii.card)) {
            Column {
                audioTracks.joinToString(" / ").takeIf { it.isNotBlank() }?.let {
                    TrackValueRow(stringResource(R.string.audio_track), it)
                }
                subtitleTracks.joinToString(" / ").takeIf { it.isNotBlank() }?.let {
                    TrackValueRow(stringResource(R.string.subtitle_track), it)
                }
            }
        }
    }
    if (actors.isNotEmpty()) {
        SectionTitleBlock(stringResource(R.string.cast), Modifier.padding(top = 26.dp, bottom = 10.dp))
        CastRow(actors)
    }
    Spacer(Modifier.height(48.dp))
}

@Composable
private fun SectionTitleBlock(text: String, modifier: Modifier = Modifier) {
    val colors = LocalVeloxColors.current
    Text(text = text, color = colors.tx, style = VeloxType.sectionTitle, modifier = modifier)
}

@Composable
private fun MainInfoColumn(
    detail: MovieDetail,
    version: MovieVersion?,
    quality: MediaQuality?,
    hasMultipleQualities: Boolean,
    qualityOpen: Boolean,
    onQualityOpenChange: (Boolean) -> Unit,
    onQualitySelect: (String) -> Unit,
    titleCompact: Boolean,
    darkOverlay: Boolean,
    titleBackground: Color,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    playTablet: Boolean,
    onPlay: () -> Unit,
    onPlayLongClick: (() -> Unit)?,
    showFromBeginning: Boolean,
    onFromBeginning: () -> Unit,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onMore: () -> Unit,
    isTablet: Boolean,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val movie = detail.movie
    val titleColor = if (darkOverlay) Color(0xFFF3F1EC) else colors.tx
    val bodyColor = if (darkOverlay) Color(0xFFD8D5CE) else colors.t2
    HeroTitle(
        title = movie.title,
        logoKey = detail.artwork?.logoKey,
        textColor = titleColor,
        compact = titleCompact,
        backgroundForContrast = titleBackground,
    )
    val metaParts = buildList {
        movie.year?.let { add(it.toString()) }
        movie.genres.firstOrNull()?.let { add(it) }
        formatDuration(movie.runtimeMs, fmt).takeIf { it.isNotBlank() }?.let { add(it) }
    }
    if (metaParts.isNotEmpty()) {
        Text(
            text = metaParts.joinToString(" · "),
            color = bodyColor,
            style = VeloxType.meta,
            modifier = Modifier.padding(top = 6.dp),
        )
    }
    if (version != null) {
        SpecRow(
            metadata = version.file.metadata,
            quality = quality,
            hasMultipleQualities = hasMultipleQualities,
            version = version,
            qualityOpen = qualityOpen,
            onQualityOpenChange = onQualityOpenChange,
            onQualitySelect = onQualitySelect,
            bodyColor = bodyColor,
            fmt = fmt,
            anchorTablet = isTablet,
        )
    }
    Box(Modifier.fillMaxWidth().padding(top = 18.dp)) {
        PlayButton(
            label = playLabel,
            enabled = playEnabled,
            isTablet = playTablet,
            onClick = onPlay,
            onLongClick = onPlayLongClick,
            onLongClickLabel = stringResource(R.string.cd_quality),
            icon = if (isReconnect) Icons.Default.Refresh else Icons.Default.PlayArrow,
            modifier = if (playTablet) Modifier.widthIn(min = 240.dp) else Modifier.fillMaxWidth(),
            fillWidth = !playTablet,
        )
        if (qualityOpen && hasMultipleQualities && version != null) {
            QualityMenuPopup(
                anchorIsTablet = isTablet,
                version = version,
                selectedId = quality?.id ?: "original",
                fmt = fmt,
                onSelect = onQualitySelect,
                onDismiss = { onQualityOpenChange(false) },
            )
        }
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
        showFromBeginning = showFromBeginning,
        onFromBeginning = onFromBeginning,
        watched = watched,
        saving = saving,
        onToggleWatched = onToggleWatched,
        onMore = onMore,
    )
}

@Composable
private fun SpecRow(
    metadata: io.github.veloxmediastudio.velox.data.model.FileMetadata,
    quality: MediaQuality?,
    hasMultipleQualities: Boolean,
    version: MovieVersion,
    qualityOpen: Boolean,
    onQualityOpenChange: (Boolean) -> Unit,
    onQualitySelect: (String) -> Unit,
    bodyColor: Color,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
    anchorTablet: Boolean,
) {
    val colors = LocalVeloxColors.current
    val labels = remember(metadata, fmt) { specLabels(metadata, fmt) }
    val density = LocalDensity.current
    val lineHeight = (VeloxType.spec.lineHeight.value * density.fontScale).dp
    val qualityText = qualityLabel(quality?.id ?: "original")
    val qualityCd = qualityText + " " + stringResource(R.string.cd_quality)
    val gap = 14.dp
    Layout(
        modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
        content = {
            labels.forEach { label ->
                Text(text = label, color = bodyColor, style = VeloxType.spec)
            }
            Text(text = qualityText, color = colors.lpt, style = VeloxType.spec)
            if (hasMultipleQualities) {
                Icon(
                    imageVector = Icons.Default.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.lpt,
                    modifier = Modifier.size(16.dp),
                )
                Box(
                    Modifier
                        .clip(RoundedCornerShape(8.dp))
                        .clickable(role = Role.Button) { onQualityOpenChange(!qualityOpen) }
                        .semantics { contentDescription = qualityCd },
                )
            }
        },
    ) { measurables, constraints ->
        val densityScope = this
        val textCount = labels.size + 1
        val gapPx = with(densityScope) { gap.roundToPx() }
        val lineHeightPx = with(densityScope) { lineHeight.roundToPx() }
        val touchSizePx = with(densityScope) { 48.dp.roundToPx() }
        val iconSizePx = with(densityScope) { 16.dp.roundToPx() }
        val padPx = with(densityScope) { 4.dp.roundToPx() }
        val textPlaceables = (0 until textCount).map { i ->
            measurables[i].measure(Constraints())
        }
        val baselines = textPlaceables.map { it[FirstBaseline] }
        val commonBaseline = baselines.filter { it >= 0 }.maxOrNull() ?: 0
        var x = 0
        val xs = IntArray(textCount)
        for (i in 0 until textCount) {
            xs[i] = x
            x += textPlaceables[i].width + gapPx
        }
        var arrowMeasurable = if (hasMultipleQualities) measurables[textCount] else null
        var touchMeasurable = if (hasMultipleQualities) measurables[textCount + 1] else null
        val arrow = arrowMeasurable?.measure(Constraints.fixed(iconSizePx, iconSizePx))
        val qualityIndex = textCount - 1
        val qualityPlaceable = textPlaceables[qualityIndex]
        val visualWidth = qualityPlaceable.width + if (arrow != null) (with(densityScope) { 3.dp.roundToPx() } + iconSizePx) else 0
        val touchWidth = maxOf(touchSizePx, visualWidth + padPx * 2)
        val touch = touchMeasurable?.measure(Constraints.fixed(touchWidth, touchSizePx))
        val topForText = textPlaceables.mapIndexed { i, p ->
            val b = baselines[i].let { if (it >= 0) it else commonBaseline }
            commonBaseline - b
        }
        val maxBottom = textPlaceables.mapIndexed { i, p -> topForText[i] + p.height }.maxOrNull() ?: lineHeightPx
        val rowHeight = maxOf(lineHeightPx, maxBottom)
        layout(constraints.maxWidth, rowHeight) {
            textPlaceables.forEachIndexed { i, p -> p.placeRelative(xs[i], topForText[i]) }
            if (arrow != null) {
                val qx = xs[qualityIndex]
                val qy = topForText[qualityIndex]
                val visualCenterY = qy + qualityPlaceable.height / 2
                arrow.placeRelative(qx + qualityPlaceable.width + with(densityScope) { 3.dp.roundToPx() }, visualCenterY - iconSizePx / 2)
                val touchX = maxOf(0, qx + qualityPlaceable.width / 2 - touchWidth / 2)
                val touchY = visualCenterY - touchSizePx / 2
                touch?.placeRelative(touchX, touchY)
            }
        }
    }
}

@Composable
private fun qualityLabel(id: String): String = when (id) {
    "original" -> stringResource(R.string.quality_original)
    "1080p" -> stringResource(R.string.quality_1080p)
    "720p" -> stringResource(R.string.quality_720p)
    "480p" -> stringResource(R.string.quality_480p)
    else -> id.uppercase()
}

@Composable
private fun QualityMenuPopup(
    anchorIsTablet: Boolean,
    version: MovieVersion,
    selectedId: String,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
    onSelect: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val density = LocalDensity.current
    val colors = LocalVeloxColors.current
    Popup(
        popupPositionProvider = remember(anchorIsTablet, density) {
            object : PopupPositionProvider {
                override fun calculatePosition(
                    anchorBounds: IntRect,
                    windowSize: IntSize,
                    layoutDirection: LayoutDirection,
                    popupContentSize: IntSize,
                ): IntOffset {
                    val gap = with(density) { 10.dp.roundToPx() }
                    val x: Int
                    val y: Int
                    if (anchorIsTablet) {
                        val desiredX = anchorBounds.left + with(density) { 258.dp.roundToPx() }
                        x = desiredX.coerceAtMost((windowSize.width - popupContentSize.width - gap).coerceAtLeast(gap))
                        y = (anchorBounds.bottom - popupContentSize.height).coerceAtLeast(gap)
                    } else {
                        x = anchorBounds.left.coerceIn(gap, (windowSize.width - popupContentSize.width - gap).coerceAtLeast(gap))
                        y = (anchorBounds.top - popupContentSize.height - gap).coerceAtLeast(gap)
                    }
                    return IntOffset(x.coerceAtLeast(0), y.coerceAtLeast(0))
                }
            }
        },
        onDismissRequest = onDismiss,
        properties = PopupProperties(focusable = true),
    ) {
        BackHandler(onBack = onDismiss)
        val shape = RoundedCornerShape(VeloxRadii.menu)
        Column(
            modifier = Modifier
                .widthIn(max = 310.dp)
                .fillMaxWidth(0.82f)
                .glass(shape, strong = true)
                .verticalScroll(rememberScrollState())
                .padding(8.dp),
        ) {
            Text(
                text = stringResource(R.string.quality),
                color = colors.dm,
                style = VeloxType.small,
                modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 8.dp, bottom = 4.dp),
            )
            version.qualities.forEach { q ->
                val selected = q.id == selectedId
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(if (selected) colors.hv else Color.Transparent)
                        .selectable(selected = selected, role = Role.RadioButton) { onSelect(q.id) }
                        .padding(horizontal = 14.dp, vertical = 9.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(text = qualityLabel(q.id), color = colors.tx, style = VeloxType.rowTitle)
                            Text(
                                text = qualityDescription(q, fmt),
                                color = colors.dm,
                                style = VeloxType.small,
                            )
                        }
                        if (selected) {
                            Icon(
                                imageVector = Icons.Default.Check,
                                contentDescription = null,
                                tint = colors.lpt,
                                modifier = Modifier.size(20.dp),
                            )
                        }
                    }
                }
            }
            Text(
                text = stringResource(R.string.quality_note_source, version.sourceName),
                color = colors.dm,
                style = VeloxType.tiny,
                modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 8.dp, bottom = 8.dp),
            )
        }
    }
}

@Composable
private fun qualityDescription(q: MediaQuality, fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings): String {
    val bitrate = if (q.bitrateMbps % 1.0 == 0.0) q.bitrateMbps.toInt().toString()
    else String.format(java.util.Locale.ROOT, "%.1f", q.bitrateMbps).trimEnd('0').trimEnd('.')
    val template = if (q.directPlay) R.string.quality_descriptor_direct else R.string.quality_descriptor_transcode
    return stringResource(template, bitrate)
}

@Composable
private fun DetailPadLandscape(
    detail: MovieDetail,
    version: MovieVersion?,
    quality: MediaQuality?,
    hasMultipleQualities: Boolean,
    qualityOpen: Boolean,
    onQualityOpenChange: (Boolean) -> Unit,
    onQualitySelect: (String) -> Unit,
    onChooseVersion: (MovieVersion) -> Unit,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    showFromBeginning: Boolean,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onPlay: () -> Unit,
    onPlayFromStart: () -> Unit,
    onMore: () -> Unit,
    leftScroll: androidx.compose.foundation.ScrollState,
    cardScroll: androidx.compose.foundation.ScrollState,
    topOverlayAlpha: Float,
    onBack: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val artKey = detail.artwork?.backdropKey ?: detail.artwork?.posterKey
    val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
    val hasPoster = !detail.artwork?.posterKey.isNullOrBlank()
    val posterDesc = stringResource(R.string.cd_poster_art)
    val versionCardDesc = stringResource(R.string.cd_version_card)
    BackHandler(enabled = qualityOpen) { onQualityOpenChange(false) }
    Box(Modifier.fillMaxSize().background(if (hasBackdrop) Color(0xFF0A0A0C) else colors.g)) {
        if (hasBackdrop) {
            Box(Modifier.fillMaxSize()) {
                ArtImage(artKey, Modifier.fillMaxSize())
                Box(
                    Modifier.fillMaxSize().background(
                        Brush.horizontalGradient(
                            0f to Color(0xCC0A0A0C),
                            0.34f to Color(0x6B0A0A0C),
                            0.62f to Color(0x000A0A0C),
                        ),
                    ),
                )
                Box(
                    Modifier.fillMaxSize().background(
                        Brush.verticalGradient(
                            0f to Color(0x000A0A0C),
                            0.44f to Color(0x000A0A0C),
                            1f to Color(0xDB0A0A0C),
                        ),
                    ),
                )
                if (topOverlayAlpha > 0f) {
                    Box(
                        Modifier
                            .fillMaxWidth()
                            .height(110.dp)
                            .background(padScrimBrush(topOverlayAlpha)),
                    )
                }
            }
            Column(
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .widthIn(max = 540.dp)
                    .heightIn(max = 720.dp)
                    .verticalScroll(leftScroll)
                    .navigationBarsPadding()
                    .padding(start = 60.dp, end = 24.dp, bottom = 40.dp),
            ) {
                MainInfoColumn(
                    detail = detail,
                    version = version,
                    quality = quality,
                    hasMultipleQualities = hasMultipleQualities,
                    qualityOpen = qualityOpen,
                    onQualityOpenChange = onQualityOpenChange,
                    onQualitySelect = onQualitySelect,
                    titleCompact = false,
                    darkOverlay = true,
                    titleBackground = Color(0xFF0A0A0C),
                    playLabel = playLabel,
                    playEnabled = playEnabled,
                    isReconnect = isReconnect,
                    offlineNotice = offlineNotice,
                    playTablet = true,
                    onPlay = onPlay,
                    onPlayLongClick = if (hasMultipleQualities && !isReconnect) ({ onQualityOpenChange(true) }) else null,
                    showFromBeginning = showFromBeginning,
                    onFromBeginning = onPlayFromStart,
                    watched = watched,
                    saving = saving,
                    onToggleWatched = onToggleWatched,
                    onMore = onMore,
                    isTablet = true,
                )
                if (!detail.movie.overview.isNullOrBlank()) {
                    Spacer(Modifier.height(16.dp))
                    SynopsisText(text = detail.movie.overview, color = Color(0xFFD8D5CE))
                }
            }
            GlassInfoCard(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .navigationBarsPadding()
                    .padding(end = 32.dp, bottom = 40.dp)
                    .width(392.dp)
                    .heightIn(max = 620.dp)
                    .semantics { contentDescription = versionCardDesc },
                backdropKey = artKey,
                blurBackdrop = true,
                darkPanel = true,
            ) {
                Column(
                    Modifier
                        .verticalScroll(cardScroll)
                        .padding(horizontal = 8.dp, vertical = 8.dp),
                ) {
                    PadCardContent(detail, version, fmt, darkPanel = true, onChooseVersion = onChooseVersion)
                }
            }
        } else if (hasPoster) {
            PhoneAmbientBackground(detail.artwork?.posterKey, Modifier.fillMaxSize())
            Column(
                modifier = Modifier
                    .align(Alignment.BottomStart)
                    .widthIn(max = 540.dp)
                    .heightIn(max = 720.dp)
                    .verticalScroll(leftScroll)
                    .navigationBarsPadding()
                    .padding(start = 60.dp, end = 24.dp, bottom = 40.dp),
            ) {
                ArtImage(
                    artKey = detail.artwork?.posterKey,
                    modifier = Modifier
                        .width(200.dp)
                        .height(300.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .semantics { contentDescription = posterDesc },
                )
                Spacer(Modifier.height(20.dp))
                MainInfoColumn(
                    detail = detail,
                    version = version,
                    quality = quality,
                    hasMultipleQualities = hasMultipleQualities,
                    qualityOpen = qualityOpen,
                    onQualityOpenChange = onQualityOpenChange,
                    onQualitySelect = onQualitySelect,
                    titleCompact = false,
                    darkOverlay = false,
                    titleBackground = colors.g,
                    playLabel = playLabel,
                    playEnabled = playEnabled,
                    isReconnect = isReconnect,
                    offlineNotice = offlineNotice,
                    playTablet = true,
                    onPlay = onPlay,
                    onPlayLongClick = if (hasMultipleQualities && !isReconnect) ({ onQualityOpenChange(true) }) else null,
                    showFromBeginning = showFromBeginning,
                    onFromBeginning = onPlayFromStart,
                    watched = watched,
                    saving = saving,
                    onToggleWatched = onToggleWatched,
                    onMore = onMore,
                    isTablet = true,
                )
                if (!detail.movie.overview.isNullOrBlank()) {
                    Spacer(Modifier.height(16.dp))
                    SynopsisText(text = detail.movie.overview, color = colors.t2)
                }
            }
            GlassInfoCard(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .navigationBarsPadding()
                    .padding(end = 32.dp, bottom = 40.dp)
                    .width(392.dp)
                    .heightIn(max = 620.dp)
                    .semantics { contentDescription = versionCardDesc },
                darkPanel = false,
            ) {
                Column(
                    Modifier
                        .verticalScroll(cardScroll)
                        .padding(horizontal = 8.dp, vertical = 8.dp),
                ) {
                    PadCardContent(detail, version, fmt, darkPanel = false, onChooseVersion = onChooseVersion)
                }
            }
        } else {
            Row(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(start = 60.dp, end = 32.dp, top = 112.dp, bottom = 40.dp),
                horizontalArrangement = Arrangement.spacedBy(70.dp),
            ) {
                Column(
                    modifier = Modifier.weight(1f).verticalScroll(leftScroll),
                ) {
                    MainInfoColumn(
                        detail = detail,
                        version = version,
                        quality = quality,
                        hasMultipleQualities = hasMultipleQualities,
                        qualityOpen = qualityOpen,
                        onQualityOpenChange = onQualityOpenChange,
                        onQualitySelect = onQualitySelect,
                        titleCompact = false,
                        darkOverlay = false,
                        titleBackground = colors.g,
                        playLabel = playLabel,
                        playEnabled = playEnabled,
                        isReconnect = isReconnect,
                        offlineNotice = offlineNotice,
                        playTablet = true,
                        onPlay = onPlay,
                        onPlayLongClick = if (hasMultipleQualities && !isReconnect) ({ onQualityOpenChange(true) }) else null,
                        showFromBeginning = showFromBeginning,
                        onFromBeginning = onPlayFromStart,
                        watched = watched,
                        saving = saving,
                        onToggleWatched = onToggleWatched,
                        onMore = onMore,
                        isTablet = true,
                    )
                    if (!detail.movie.overview.isNullOrBlank()) {
                        Spacer(Modifier.height(16.dp))
                        SynopsisText(text = detail.movie.overview, color = colors.t2)
                    }
                }
                GlassInfoCard(
                    modifier = Modifier
                        .width(392.dp)
                        .heightIn(max = 620.dp)
                        .semantics { contentDescription = versionCardDesc },
                    darkPanel = false,
                ) {
                    Column(
                        Modifier
                            .verticalScroll(cardScroll)
                            .padding(horizontal = 8.dp, vertical = 8.dp),
                    ) {
                        PadCardContent(detail, version, fmt, darkPanel = false, onChooseVersion = onChooseVersion)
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
private fun DetailPadPortrait(
    detail: MovieDetail,
    version: MovieVersion?,
    quality: MediaQuality?,
    hasMultipleQualities: Boolean,
    qualityOpen: Boolean,
    onQualityOpenChange: (Boolean) -> Unit,
    onQualitySelect: (String) -> Unit,
    onChooseVersion: (MovieVersion) -> Unit,
    playLabel: String,
    playEnabled: Boolean,
    isReconnect: Boolean,
    offlineNotice: String?,
    showFromBeginning: Boolean,
    watched: Boolean,
    saving: Boolean,
    onToggleWatched: () -> Unit,
    onPlay: () -> Unit,
    onPlayFromStart: () -> Unit,
    onMore: () -> Unit,
    scroll: androidx.compose.foundation.ScrollState,
    cardScroll: androidx.compose.foundation.ScrollState,
    topOverlayAlpha: Float,
    onBack: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    val artKey = detail.artwork?.backdropKey ?: detail.artwork?.posterKey
    val hasBackdrop = !detail.artwork?.backdropKey.isNullOrBlank()
    val hasPoster = !detail.artwork?.posterKey.isNullOrBlank()
    val posterDesc = stringResource(R.string.cd_poster_art)
    val versionCardDesc = stringResource(R.string.cd_version_card)
    BackHandler(enabled = qualityOpen) { onQualityOpenChange(false) }
    Box(Modifier.fillMaxSize().background(if (hasBackdrop) Color(0xFF0A0A0C) else colors.g)) {
        if (hasBackdrop) {
            if (artKey != null) {
                ArtImage(artKey, Modifier.fillMaxSize())
            }
            Box(
                Modifier.fillMaxSize().background(
                    Brush.verticalGradient(
                        0f to Color(0xFF0A0A0C).copy(alpha = 0f),
                        0.14f to Color(0xFF0A0A0C).copy(alpha = 0f),
                        0.32f to Color(0xFF0A0A0C).copy(alpha = 0.4f),
                        0.48f to Color(0xFF0A0A0C).copy(alpha = 0.74f),
                        0.62f to Color(0xFF0A0A0C),
                        1f to Color(0xFF0A0A0C),
                    ),
                ),
            )
            if (topOverlayAlpha > 0f) {
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(110.dp)
                        .background(padScrimBrush(topOverlayAlpha)),
                )
            }
            BoxWithConstraints(Modifier.fillMaxSize()) {
                Column(
                    modifier = Modifier
                        .align(Alignment.BottomStart)
                        .fillMaxWidth()
                        .heightIn(max = maxHeight)
                        .verticalScroll(scroll)
                        .navigationBarsPadding()
                        .padding(horizontal = 40.dp, vertical = 32.dp),
                ) {
                    MainInfoColumn(
                        detail = detail,
                        version = version,
                        quality = quality,
                        hasMultipleQualities = hasMultipleQualities,
                        qualityOpen = qualityOpen,
                        onQualityOpenChange = onQualityOpenChange,
                        onQualitySelect = onQualitySelect,
                        titleCompact = false,
                        darkOverlay = true,
                        titleBackground = Color(0xFF0A0A0C),
                        playLabel = playLabel,
                        playEnabled = playEnabled,
                        isReconnect = isReconnect,
                        offlineNotice = offlineNotice,
                        playTablet = true,
                        onPlay = onPlay,
                        onPlayLongClick = if (hasMultipleQualities && !isReconnect) ({ onQualityOpenChange(true) }) else null,
                        showFromBeginning = showFromBeginning,
                        onFromBeginning = onPlayFromStart,
                        watched = watched,
                        saving = saving,
                        onToggleWatched = onToggleWatched,
                        onMore = onMore,
                        isTablet = true,
                    )
                    if (!detail.movie.overview.isNullOrBlank()) {
                        Spacer(Modifier.height(14.dp))
                        SynopsisText(text = detail.movie.overview, color = Color(0xFFD8D5CE))
                    }
                    Spacer(Modifier.height(20.dp))
                    GlassInfoCard(
                        modifier = Modifier.fillMaxWidth(),
                        backdropKey = artKey,
                        blurBackdrop = true,
                        darkPanel = true,
                    ) {
                        Column(
                            Modifier.padding(horizontal = 8.dp, vertical = 8.dp),
                        ) {
                            PadCardContent(detail, version, fmt, darkPanel = true, onChooseVersion = onChooseVersion)
                        }
                    }
                }
            }
        } else {
            if (hasPoster) {
                PhoneAmbientBackground(detail.artwork?.posterKey, Modifier.fillMaxSize())
            }
            val statusTop = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
            val posterMinTop = statusTop + 12.dp + VeloxSpace.touch + 16.dp
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(scroll)
                    .padding(
                        start = 40.dp,
                        end = 40.dp,
                        top = if (hasPoster) maxOf(120.dp, posterMinTop) else 120.dp,
                        bottom = 40.dp,
                    ),
            ) {
                if (hasPoster) {
                    ArtImage(
                        artKey = detail.artwork?.posterKey,
                        modifier = Modifier
                            .width(150.dp)
                            .height(225.dp)
                            .clip(RoundedCornerShape(14.dp))
                            .semantics { contentDescription = posterDesc },
                    )
                    Spacer(Modifier.height(18.dp))
                }
                MainInfoColumn(
                    detail = detail,
                    version = version,
                    quality = quality,
                    hasMultipleQualities = hasMultipleQualities,
                    qualityOpen = qualityOpen,
                    onQualityOpenChange = onQualityOpenChange,
                    onQualitySelect = onQualitySelect,
                    titleCompact = false,
                    darkOverlay = false,
                    titleBackground = colors.g,
                    playLabel = playLabel,
                    playEnabled = playEnabled,
                    isReconnect = isReconnect,
                    offlineNotice = offlineNotice,
                    playTablet = true,
                    onPlay = onPlay,
                    onPlayLongClick = if (hasMultipleQualities && !isReconnect) ({ onQualityOpenChange(true) }) else null,
                    showFromBeginning = showFromBeginning,
                    onFromBeginning = onPlayFromStart,
                    watched = watched,
                    saving = saving,
                    onToggleWatched = onToggleWatched,
                    onMore = onMore,
                    isTablet = true,
                )
                if (!detail.movie.overview.isNullOrBlank()) {
                    Spacer(Modifier.height(14.dp))
                    SynopsisText(text = detail.movie.overview, color = colors.t2)
                }
                Spacer(Modifier.height(20.dp))
                GlassInfoCard(
                    modifier = Modifier.fillMaxWidth().semantics { contentDescription = versionCardDesc },
                    darkPanel = false,
                ) {
                    Column(
                        Modifier.padding(horizontal = 8.dp, vertical = 8.dp),
                    ) {
                        PadCardContent(detail, version, fmt, darkPanel = false, onChooseVersion = onChooseVersion)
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

private fun padScrimBrush(alpha: Float): Brush = Brush.verticalGradient(
    0f to Color.Black.copy(alpha = alpha),
    (16f / 110f) to Color.Black.copy(alpha = alpha),
    (30f / 110f) to Color.Black.copy(alpha = alpha * 0.94f),
    (40f / 110f) to Color.Black.copy(alpha = alpha * 0.84f),
    (50f / 110f) to Color.Black.copy(alpha = alpha * 0.70f),
    (60f / 110f) to Color.Black.copy(alpha = alpha * 0.55f),
    (70f / 110f) to Color.Black.copy(alpha = alpha * 0.39f),
    (80f / 110f) to Color.Black.copy(alpha = alpha * 0.24f),
    (90f / 110f) to Color.Black.copy(alpha = alpha * 0.12f),
    (100f / 110f) to Color.Black.copy(alpha = alpha * 0.03f),
    1f to Color.Black.copy(alpha = 0f),
)

@Composable
private fun PadCardContent(
    detail: MovieDetail,
    version: MovieVersion?,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
    darkPanel: Boolean,
    onChooseVersion: (MovieVersion) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val headingColor = if (darkPanel) Color(0xFFD8D5CE) else colors.dm
    val titleColor = if (darkPanel) Color(0xFFF3F1EC) else colors.tx
    val bodyColor = if (darkPanel) Color(0xFFD8D5CE) else colors.t2
    PadCardHeading(stringResource(R.string.versions), headingColor)
    detail.versions.forEach { v ->
        VersionRow(
            version = v,
            fmt = fmt,
            selected = v.file.id == version?.file?.id,
            compact = true,
            onClick = { onChooseVersion(v) },
        )
    }
    val audioTracks = audioTracksForVersion(detail, version)
    val subtitleTracks = subtitleTracksForVersion(detail, version)
    if (audioTracks.isNotEmpty() || subtitleTracks.isNotEmpty()) {
        PadCardHeading(stringResource(R.string.audio_and_subtitles), headingColor)
        audioTracks.joinToString(" / ").takeIf { it.isNotBlank() }?.let {
            TrackValueRow(stringResource(R.string.audio_track), it, compact = true)
        }
        subtitleTracks.joinToString(" / ").takeIf { it.isNotBlank() }?.let {
            TrackValueRow(stringResource(R.string.subtitle_track), it, compact = true)
        }
    }
    if (version != null) {
        PadCardHeading(stringResource(R.string.file), headingColor)
        val fileName = libraryFileName(version.file.locator)
        val subtitle = buildString {
            append(stringResource(R.string.movie_file_label))
            append(" / ")
            append(detail.movie.title)
            detail.movie.year?.let { append(" (").append(it).append(")") }
        }
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text(text = fileName, color = titleColor, style = VeloxType.rowTitle, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(text = subtitle, color = bodyColor, style = VeloxType.small, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun PadCardHeading(text: String, color: Color) {
    Text(
        text = text,
        color = color,
        style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
        modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 12.dp, bottom = 4.dp),
    )
}

@Composable
private fun VersionRow(
    version: MovieVersion,
    fmt: io.github.veloxmediastudio.velox.ui.format.FormatStrings,
    selected: Boolean,
    compact: Boolean = false,
    onClick: () -> Unit = {},
) {
    val colors = LocalVeloxColors.current
    val playable = isVersionPlayable(version)
    val title = versionTitle(version.file.metadata, fmt, libraryFileName(version.file.locator))
    val subtitle = versionSubtitle(version, fmt)
    val active = selected && playable
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(14.dp))
            .selectable(selected = active, role = Role.RadioButton, onClick = onClick)
            .padding(horizontal = if (compact) 14.dp else 16.dp, vertical = if (compact) 10.dp else 13.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (playable) {
            Box(
                Modifier.size(20.dp).clip(CircleShape)
                    .border(if (active) 6.dp else 1.5.dp, if (active) colors.lpf else colors.ft, CircleShape),
            )
        } else {
            Icon(
                imageVector = Icons.Outlined.Cloud,
                contentDescription = null,
                tint = colors.tx,
                modifier = Modifier.size(20.dp),
            )
        }
        Column(Modifier.weight(1f).padding(start = 13.dp)) {
            Text(text = title, color = colors.tx, style = VeloxType.rowTitle, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(text = subtitle, color = colors.dm, style = VeloxType.small, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun TrackValueRow(label: String, value: String, compact: Boolean = false) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(
            horizontal = if (compact) 14.dp else 16.dp,
            vertical = if (compact) 10.dp else 13.dp,
        ),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text = label, color = colors.tx, style = VeloxType.rowTitle, modifier = Modifier.weight(1f))
        Text(
            text = value,
            color = colors.dm,
            style = VeloxType.small,
            textAlign = TextAlign.End,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 240.dp),
        )
    }
}

@Composable
private fun CastRow(people: List<io.github.veloxmediastudio.velox.data.model.Person>) {
    val colors = LocalVeloxColors.current
    LazyRow(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        items(people, key = { "cast-${it.id}" }) { person ->
            Column(
                modifier = Modifier.width(66.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Box(
                    modifier = Modifier.size(60.dp).clip(CircleShape).background(colors.rs),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = person.name.take(1),
                        color = colors.dm,
                        style = VeloxType.sectionTitle.copy(fontWeight = FontWeight.SemiBold, fontSize = 20.sp),
                    )
                }
                Text(
                    text = person.name,
                    color = colors.t2,
                    style = VeloxType.tiny,
                    textAlign = TextAlign.Center,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
        }
    }
}
