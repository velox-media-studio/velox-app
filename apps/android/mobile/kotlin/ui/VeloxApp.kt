package io.github.veloxmediastudio.velox.ui

import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.SharedTransitionLayout
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import io.github.veloxmediastudio.velox.ui.components.Folder
import io.github.veloxmediastudio.velox.ui.components.GridView
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.runtime.rememberNavBackStack
import androidx.navigation3.ui.LocalNavAnimatedContentScope
import androidx.navigation3.ui.NavDisplay
import dev.zacsweers.metro.createGraphFactory
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.core.CoreHostState
import io.github.veloxmediastudio.velox.core.CoreOpenFailure
import io.github.veloxmediastudio.velox.data.LoadViewModel
import io.github.veloxmediastudio.velox.data.SetupStep
import io.github.veloxmediastudio.velox.data.SourceSetupModel
import io.github.veloxmediastudio.velox.data.model.AppearanceChoice
import io.github.veloxmediastudio.velox.data.model.FirstRunRules
import io.github.veloxmediastudio.velox.data.model.FolderRef
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.PlayTarget
import io.github.veloxmediastudio.velox.data.model.SearchScope
import io.github.veloxmediastudio.velox.data.model.SearchSection
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.di.VeloxGraph
import io.github.veloxmediastudio.velox.ui.components.LocalArtworkPipeline
import io.github.veloxmediastudio.velox.ui.screens.AddSourceSheet
import io.github.veloxmediastudio.velox.ui.screens.ContinueAccessoryBar
import io.github.veloxmediastudio.velox.ui.screens.DetailScreen
import io.github.veloxmediastudio.velox.ui.screens.FirstRunScreen
import io.github.veloxmediastudio.velox.ui.screens.FolderPageScreen
import io.github.veloxmediastudio.velox.ui.screens.LibraryScreen
import io.github.veloxmediastudio.velox.ui.screens.PlayerScreen
import io.github.veloxmediastudio.velox.ui.screens.SearchGroupScreen
import io.github.veloxmediastudio.velox.ui.screens.SearchPersonScreen
import io.github.veloxmediastudio.velox.ui.screens.SearchScreen
import io.github.veloxmediastudio.velox.ui.screens.SeriesScreen
import io.github.veloxmediastudio.velox.ui.screens.SettingsScreen
import io.github.veloxmediastudio.velox.ui.screens.SourceDetailScreen
import io.github.veloxmediastudio.velox.ui.screens.SourcesHomeScreen
import io.github.veloxmediastudio.velox.ui.screens.StorageScreen
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxTheme
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.serialization.Serializable

@Serializable data object LibraryKey : NavKey
@Serializable data object SourcesKey : NavKey
@Serializable data object SearchKey : NavKey
@Serializable data object SettingsKey : NavKey
@Serializable data class FolderKey(val sourceId: Long, val path: String = "") : NavKey
@Serializable data class SourceDetailKey(val sourceId: Long) : NavKey
@Serializable data object StorageKey : NavKey
@Serializable data class SearchPersonKey(val personId: Long, val personName: String) : NavKey
@Serializable data class SearchGroupKey(val sectionName: String) : NavKey
@Serializable data class DetailKey(val id: Long, val openQuality: Boolean = false) : NavKey
@Serializable data class SeriesKey(val id: Long, val focusEpisodeId: Long? = null) : NavKey

private enum class TopTab(val labelRes: Int, val icon: ImageVector) {
    Library(R.string.nav_library, Icons.Default.GridView),
    Sources(R.string.nav_sources, Icons.Default.Folder),
    Search(R.string.nav_search, Icons.Default.Search),
}

@Composable
private fun TopLevelScaffold(
    selected: TopTab,
    isTablet: Boolean,
    onSelect: (TopTab) -> Unit,
    onOpenSettings: () -> Unit,
    content: @Composable () -> Unit,
) {
    val colors = LocalVeloxColors.current
    SystemBarAppearance(darkBackground = colors.isDark)
    NavigationSuiteScaffold(
        containerColor = colors.g,
        contentColor = colors.tx,
        navigationSuiteItems = {
            TopTab.entries.forEach { tab ->
                item(
                    selected = tab == selected,
                    onClick = { onSelect(tab) },
                    icon = { Icon(imageVector = tab.icon, contentDescription = null) },
                    label = {
                        Text(
                            text = stringResource(tab.labelRes),
                            style = VeloxType.navLabel,
                            fontWeight = if (tab == selected) FontWeight.SemiBold else FontWeight.Medium,
                        )
                    },
                )
            }
            if (isTablet) {
                item(
                    selected = false,
                    onClick = onOpenSettings,
                    icon = { Icon(imageVector = Icons.Default.Settings, contentDescription = null) },
                    label = {
                        Text(
                            text = stringResource(R.string.nav_settings),
                            style = VeloxType.navLabel,
                            fontWeight = FontWeight.Medium,
                        )
                    },
                )
            }
        },
    ) {
        Box(Modifier.fillMaxSize().background(colors.g)) { content() }
    }
}

@Suppress("UNCHECKED_CAST")
private fun <VM : ViewModel> factory(create: () -> VM): ViewModelProvider.Factory =
    object : ViewModelProvider.Factory {
        override fun <T : ViewModel> create(modelClass: Class<T>): T = create() as T
    }

@Composable
fun VeloxApp(
    launch: LaunchConfig,
    onExit: () -> Unit,
) {
    val context = LocalContext.current
    val app = remember(launch) {
        createGraphFactory<VeloxGraph.Factory>().create(context.applicationContext, launch).appModel
    }

    DisposableEffect(app) {
        app.start()
        onDispose { app.shutdown() }
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner, app) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_START -> app.onForeground()
                Lifecycle.Event.ON_STOP -> app.onBackground()
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val appearance by app.appearance.collectAsStateWithLifecycle()
    val systemDark = isSystemInDarkTheme()
    val darkTheme = when (appearance) {
        AppearanceChoice.Dark -> true
        AppearanceChoice.Light -> false
        AppearanceChoice.System -> systemDark
    }

    val baseDensity = LocalDensity.current
    val density = remember(baseDensity, launch.fontScale) {
        if (kotlin.math.abs(launch.fontScale - 1f) > 0.01f) {
            Density(baseDensity.density, launch.fontScale)
        } else {
            baseDensity
        }
    }

    val coreState = app.coreHost?.state?.collectAsStateWithLifecycle()?.value
    val playerPresented by app.playerPresented.collectAsStateWithLifecycle()
    val sourcesReadyAndEmpty by remember(app) {
        app.sourcesSession.state
            .map { !it.loading && FirstRunRules.wanted(it.sources, app.coreHost?.localRoots?.appFolderHasContent() == true) }
            .distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = false)
    val sourcesLoaded by remember(app) {
        app.sourcesSession.state.map { !it.loading }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = false)

    var activeSetupModel by remember { mutableStateOf<SourceSetupModel?>(null) }
    var relocatingSource by remember { mutableStateOf<SourceItem?>(null) }

    fun openAddSource(initialStep: SetupStep = SetupStep.Choose) {
        activeSetupModel = SourceSetupModel(
            setupClient = app.setupClient,
            sourcesClient = app.sourcesClient,
            nearbyClient = app.nearbyClient,
            savedSourcesProvider = { app.sourcesSession.state.value.sources },
            scope = app.scope,
            initialStep = initialStep,
        )
    }

    fun openEditSource(source: SourceItem) {
        activeSetupModel = SourceSetupModel(
            setupClient = app.setupClient,
            sourcesClient = app.sourcesClient,
            nearbyClient = app.nearbyClient,
            savedSourcesProvider = { app.sourcesSession.state.value.sources },
            scope = app.scope,
        ).apply { startForEdit(source) }
    }

    fun openRepickFolders(source: SourceItem) {
        activeSetupModel = SourceSetupModel(
            setupClient = app.setupClient,
            sourcesClient = app.sourcesClient,
            nearbyClient = app.nearbyClient,
            savedSourcesProvider = { app.sourcesSession.state.value.sources },
            scope = app.scope,
        ).apply { startForRepick(source) }
    }

    val folderPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri: Uri? ->
        if (uri == null) return@rememberLauncherForActivityResult
        val relocating = relocatingSource
        relocatingSource = null
        val registered = app.registerLocalTreeUri(uri) ?: return@rememberLauncherForActivityResult
        if (relocating != null) {
            app.coreHost?.localRoots?.replace(relocating.displayAddress, registered.first, uri.toString(), registered.second)
            app.sourcesSession.reconnect(relocating.id)
            app.sourcesSession.startScan(relocating.id)
        } else {
            val setup = activeSetupModel ?: SourceSetupModel(
                setupClient = app.setupClient,
                sourcesClient = app.sourcesClient,
                nearbyClient = app.nearbyClient,
                savedSourcesProvider = { app.sourcesSession.state.value.sources },
                scope = app.scope,
            )
            setup.connectLocalFolder(registered.first, registered.second) {
                activeSetupModel = null
                app.sourcesSession.refresh()
                app.libraryStore.reload(silent = true)
            }
        }
    }

    val singleVideoPicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) {
            activeSetupModel = null
            app.openSingleVideoUri(uri)
        }
    }

    VeloxTheme(darkTheme = darkTheme) {
        CompositionLocalProvider(
            LocalDensity provides density,
            LocalArtworkPipeline provides app.artworkPipeline,
        ) {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                val isTablet = maxWidth >= 600.dp

                // 1. Core open failure
                if (coreState is CoreHostState.Failed) {
                    CoreFailureScreen(
                        reason = coreState.reason,
                        onRetry = { app.coreHost.retry() },
                    )
                } else {
                    val initialKeys = remember {
                        when (launch.screen) {
                            "detail" -> arrayOf<NavKey>(LibraryKey, DetailKey(0L, false))
                            "quality" -> arrayOf<NavKey>(LibraryKey, DetailKey(0L, true))
                            "series" -> arrayOf<NavKey>(LibraryKey, SeriesKey(0L))
                            "files" -> arrayOf<NavKey>(SourcesKey)
                            "search" -> arrayOf<NavKey>(SearchKey)
                            "settings" -> arrayOf<NavKey>(LibraryKey, SettingsKey)
                            else -> arrayOf<NavKey>(LibraryKey)
                        }
                    }
                    val backStack = rememberNavBackStack(*initialKeys)
                    var refreshTick by rememberSaveable { mutableIntStateOf(0) }
                    val goBack: () -> Unit = remember(backStack, onExit) {
                        {
                            if (backStack.size > 1) {
                                backStack.removeAt(backStack.lastIndex)
                            } else {
                                onExit()
                            }
                        }
                    }
                    val openSettings: () -> Unit = remember(backStack) { { backStack.add(SettingsKey) } }

                    val showFirstRun = launch.screen == null &&
                        launch.scenario != "default" &&
                        sourcesLoaded &&
                        activeSetupModel == null &&
                        backStack.lastOrNull() != SettingsKey &&
                        (launch.scenario == "firstrun" || (!app.useSampleMode && sourcesReadyAndEmpty))

                    if (showFirstRun) {
                        FirstRunScreen(
                            onPickLocalFolder = { folderPicker.launch(null) },
                            onAddNetworkShare = { openAddSource(SetupStep.Form) },
                            onOpenSingleFile = { singleVideoPicker.launch(arrayOf("video/*")) },
                            onOpenSettings = openSettings,
                        )
                    } else {
                        SharedTransitionLayout {
                            val sharedScope = this
                            val switchTab: (TopTab) -> Unit = remember(backStack) {
                                { tab ->
                                    backStack.clear()
                                    backStack.add(
                                        when (tab) {
                                            TopTab.Library -> LibraryKey
                                            TopTab.Sources -> SourcesKey
                                            TopTab.Search -> SearchKey
                                        },
                                    )
                                }
                            }
                            NavDisplay(
                                backStack = backStack,
                                sharedTransitionScope = sharedScope,
                                modifier = Modifier.fillMaxSize(),
                                onBack = goBack,
                                entryProvider = entryProvider {
                                    entry<LibraryKey> { _ ->
                                        val libraryState by app.libraryStore.state.collectAsStateWithLifecycle()
                                        var pastHero by remember { mutableStateOf(false) }
                                        val animated = LocalNavAnimatedContentScope.current
                                        TopLevelScaffold(
                                            selected = TopTab.Library,
                                            isTablet = isTablet,
                                            onSelect = switchTab,
                                            onOpenSettings = openSettings,
                                        ) {
                                            Box(Modifier.fillMaxSize()) {
                                                LibraryScreen(
                                                    state = libraryState,
                                                    missingMetadataKey = app.missingMetadataKey,
                                                    showSettingsButton = !isTablet,
                                                    onOpenSettings = openSettings,
                                                    onOpenSources = { switchTab(TopTab.Sources) },
                                                    onOpenMovie = { id -> backStack.add(DetailKey(id)) },
                                                    onOpenShow = { id -> backStack.add(SeriesKey(id)) },
                                                    onPlayContinue = { item ->
                                                        if (item.movie != null) {
                                                            app.play(PlayTarget.Movie(item.movie.id, item.fileId, item.title, item.action.startMs))
                                                        } else if (item.episode != null) {
                                                            app.play(
                                                                PlayTarget.Episode(
                                                                    showId = item.show?.id ?: item.episode.showId,
                                                                    episodeId = item.episode.id,
                                                                    fileId = item.fileId,
                                                                    displayTitle = item.title,
                                                                    startMs = item.action.startMs,
                                                                ),
                                                            )
                                                        }
                                                    },
                                                    onSelectCategory = app.libraryStore::setCategory,
                                                    onToggleUnwatched = app.libraryStore::toggleUnwatched,
                                                    onToggleLongUnwatched = app.libraryStore::toggleLongUnwatched,
                                                    onToggle4K = app.libraryStore::toggleUhd4K,
                                                    onToggleHdr = app.libraryStore::toggleHdr,
                                                    onSelectYear = app.libraryStore::setYear,
                                                    onSelectGenre = app.libraryStore::setGenre,
                                                    onSelectSort = app.libraryStore::setSort,
                                                    onClearFilters = app.libraryStore::clearFilters,
                                                    onRetry = { app.libraryStore.reload(silent = false) },
                                                    onRetryOffline = app.libraryStore::retryOffline,
                                                    onDismissStillOffline = app.libraryStore::dismissStillOfflineNotice,
                                                    onLoadMore = app.libraryStore::loadMoreIfNeeded,
                                                    onPastHeroChanged = { pastHero = it },
                                                    sharedTransitionScope = sharedScope,
                                                    animatedContentScope = animated,
                                                )
                                                val resumeItem = libraryState.resumeItem
                                                if (pastHero && resumeItem != null && !isTablet) {
                                                    ContinueAccessoryBar(
                                                        item = resumeItem,
                                                        onPlay = {
                                                            if (resumeItem.movie != null) {
                                                                app.play(PlayTarget.Movie(resumeItem.movie.id, resumeItem.fileId, resumeItem.title, resumeItem.action.startMs))
                                                            } else if (resumeItem.episode != null) {
                                                                app.play(PlayTarget.Episode(resumeItem.show?.id ?: resumeItem.episode.showId, resumeItem.episode.id, resumeItem.fileId, resumeItem.title, resumeItem.action.startMs))
                                                            }
                                                        },
                                                        modifier = Modifier
                                                            .align(Alignment.BottomCenter)
                                                            .fillMaxWidth()
                                                            .padding(horizontal = 16.dp, vertical = 12.dp),
                                                    )
                                                }
                                            }
                                        }
                                    }

                                    entry<SourcesKey> { _ ->
                                        TopLevelScaffold(
                                            selected = TopTab.Sources,
                                            isTablet = isTablet,
                                            onSelect = switchTab,
                                            onOpenSettings = openSettings,
                                        ) {
                                            SourcesHomeScreen(
                                                session = app.sourcesSession,
                                                showSettingsButton = !isTablet,
                                                onOpenSettings = openSettings,
                                                onAddSource = { openAddSource(SetupStep.Choose) },
                                                onChooseLocalFolder = { folderPicker.launch(null) },
                                                onOpenSingleFile = { singleVideoPicker.launch(arrayOf("video/*")) },
                                                onOpenFolder = { ref -> backStack.add(FolderKey(ref.sourceId, ref.path)) },
                                                onOpenSourceDetail = { id -> backStack.add(SourceDetailKey(id)) },
                                            )
                                        }
                                    }

                                    entry<FolderKey> { key ->
                                        FolderPageScreen(
                                            ref = FolderRef(key.sourceId, key.path),
                                            session = app.sourcesSession,
                                            onBack = goBack,
                                            onOpenFolder = { ref -> backStack.add(FolderKey(ref.sourceId, ref.path)) },
                                            onSearchInFolder = { ref, name ->
                                                app.searchModel.setScope(SearchScope(ref.sourceId, ref.path, name))
                                                backStack.add(SearchKey)
                                            },
                                            onPlayFile = { srcId, path, fileId, title, startMs ->
                                                app.play(PlayTarget.SourceFile(srcId, path, fileId, displayTitle = title, startMs = startMs))
                                            },
                                            onOpenMovie = { id -> backStack.add(DetailKey(id)) },
                                            onOpenSourceDetail = { id -> backStack.add(SourceDetailKey(id)) },
                                        )
                                    }

                                    entry<SearchKey> { _ ->
                                        TopLevelScaffold(
                                            selected = TopTab.Search,
                                            isTablet = isTablet,
                                            onSelect = switchTab,
                                            onOpenSettings = openSettings,
                                        ) {
                                            SearchScreen(
                                                model = app.searchModel,
                                                onOpenMovie = { id -> backStack.add(DetailKey(id)) },
                                                onOpenShow = { id, epId -> backStack.add(SeriesKey(id, epId)) },
                                                onOpenFolder = { ref -> backStack.add(FolderKey(ref.sourceId, ref.path)) },
                                                onPlayFile = { file ->
                                                    app.play(PlayTarget.SourceFile(file.sourceId, file.path, file.fileId, file.sourceName, file.name))
                                                },
                                                onOpenPerson = { p -> backStack.add(SearchPersonKey(p.id, p.name)) },
                                                onExpandSection = { sec -> backStack.add(SearchGroupKey(sec.name)) },
                                            )
                                        }
                                    }

                                    entry<SearchPersonKey> { key ->
                                        SearchPersonScreen(
                                            personId = key.personId,
                                            personName = key.personName,
                                            model = app.searchModel,
                                            onBack = goBack,
                                            onOpenMovie = { id -> backStack.add(DetailKey(id)) },
                                            onOpenShow = { id -> backStack.add(SeriesKey(id)) },
                                        )
                                    }

                                    entry<SearchGroupKey> { key ->
                                        val section = runCatching { SearchSection.valueOf(key.sectionName) }.getOrDefault(SearchSection.Media)
                                        SearchGroupScreen(
                                            section = section,
                                            model = app.searchModel,
                                            onBack = goBack,
                                            onOpenMovie = { id -> backStack.add(DetailKey(id)) },
                                            onOpenShow = { id, epId -> backStack.add(SeriesKey(id, epId)) },
                                            onOpenFolder = { ref -> backStack.add(FolderKey(ref.sourceId, ref.path)) },
                                            onPlayFile = { file ->
                                                app.play(PlayTarget.SourceFile(file.sourceId, file.path, file.fileId, file.sourceName, file.name))
                                            },
                                            onOpenPerson = { p -> backStack.add(SearchPersonKey(p.id, p.name)) },
                                        )
                                    }

                                    entry<SettingsKey> { _ ->
                                        val posterBadges by app.posterBadges.collectAsStateWithLifecycle()
                                        val scrubPictures by app.scrubPictures.collectAsStateWithLifecycle()
                                        SettingsScreen(
                                            appearance = appearance,
                                            onSelectAppearance = app::setAppearance,
                                            posterBadges = posterBadges,
                                            onSelectPosterBadges = app::setPosterBadges,
                                            scrubPictures = scrubPictures,
                                            onToggleScrubPictures = app::setScrubPictures,
                                            imageCache = app.imageCacheClient,
                                            previewCache = app.previewCacheClient,
                                            sourcesSession = app.sourcesSession,
                                            onBack = goBack,
                                            onAddSource = { openAddSource(SetupStep.Choose) },
                                            onOpenSourceDetail = { id -> backStack.add(SourceDetailKey(id)) },
                                            onClearedCache = { app.artworkPipeline.clearAll() },
                                            onOpenStorage = { backStack.add(StorageKey) },
                                            storage = app.storageClient,
                                        )
                                    }

                                    entry<StorageKey> { _ ->
                                        StorageScreen(
                                            storage = app.storageClient,
                                            imageCache = app.imageCacheClient,
                                            previewCache = app.previewCacheClient,
                                            onBack = goBack,
                                            onClearedImages = { app.artworkPipeline.clearAll() },
                                        )
                                    }

                                    entry<SourceDetailKey> { key ->
                                        SourceDetailScreen(
                                            sourceId = key.sourceId,
                                            session = app.sourcesSession,
                                            onBack = goBack,
                                            onEditConnection = ::openEditSource,
                                            onRepickFolders = ::openRepickFolders,
                                            onRelocateLocalFolder = { src ->
                                                relocatingSource = src
                                                folderPicker.launch(null)
                                            },
                                        )
                                    }

                                    entry<DetailKey> { key ->
                                        val vm: LoadViewModel<MovieDetail> = viewModel(
                                            key = "detail-${key.id}-${launch.scenario.orEmpty()}",
                                            factory = factory { LoadViewModel { app.libraryClient.movieDetail(key.id) } },
                                        )
                                        val state by vm.state.collectAsStateWithLifecycle()
                                        val saving by vm.saving.collectAsStateWithLifecycle()
                                        val libraryRevision by remember(app) {
                                            app.libraryStore.state.map { it.revision }.distinctUntilChanged()
                                        }.collectAsStateWithLifecycle(initialValue = 0L)
                                        val animated = LocalNavAnimatedContentScope.current
                                        LaunchedEffect(refreshTick, libraryRevision) {
                                            if (refreshTick > 0 || libraryRevision > 0L) vm.refreshSilently()
                                        }
                                        DetailScreen(
                                            state = state,
                                            initialQualityOpen = key.openQuality,
                                            initialOpen = launch.open,
                                            onBack = goBack,
                                            onRetry = vm::retry,
                                            onPlay = { title, fileId, startMs, qualityId ->
                                                app.play(
                                                    PlayTarget.Movie(
                                                        movieId = key.id,
                                                        fileId = fileId ?: 0L,
                                                        displayTitle = title,
                                                        startMs = startMs,
                                                        qualityId = qualityId,
                                                    ),
                                                )
                                            },
                                            onSetWatched = { watched, onError ->
                                                vm.save({ app.libraryClient.setMovieWatched(key.id, watched) }, onError)
                                            },
                                            saving = saving,
                                            sharedTransitionScope = sharedScope,
                                            animatedContentScope = animated,
                                        )
                                    }

                                    entry<SeriesKey> { key ->
                                        val vm: LoadViewModel<ShowDetail> = viewModel(
                                            key = "series-${key.id}-${launch.scenario.orEmpty()}",
                                            factory = factory { LoadViewModel { app.libraryClient.showDetail(key.id) } },
                                        )
                                        val state by vm.state.collectAsStateWithLifecycle()
                                        val saving by vm.saving.collectAsStateWithLifecycle()
                                        val libraryRevision by remember(app) {
                                            app.libraryStore.state.map { it.revision }.distinctUntilChanged()
                                        }.collectAsStateWithLifecycle(initialValue = 0L)
                                        val animated = LocalNavAnimatedContentScope.current
                                        LaunchedEffect(refreshTick, libraryRevision) {
                                            if (refreshTick > 0 || libraryRevision > 0L) vm.refreshSilently()
                                        }
                                        SeriesScreen(
                                            state = state,
                                            initialOpen = launch.open,
                                            onBack = goBack,
                                            onRetry = vm::retry,
                                            onPlay = { title, fileId, startMs, qualityId ->
                                                val epId = (state as? io.github.veloxmediastudio.velox.data.LoadUiState.Success)?.detail
                                                    ?.seasons?.flatMap { it.episodes }
                                                    ?.firstOrNull { it.fileId == fileId }?.episode?.id ?: 0L
                                                app.play(
                                                    PlayTarget.Episode(
                                                        showId = key.id,
                                                        episodeId = epId,
                                                        fileId = fileId ?: 0L,
                                                        displayTitle = title,
                                                        startMs = startMs,
                                                        qualityId = qualityId,
                                                    ),
                                                )
                                            },
                                            onSetWatched = { watched, onError ->
                                                vm.save({ app.libraryClient.setShowWatched(key.id, watched) }, onError)
                                            },
                                            saving = saving,
                                            sharedTransitionScope = sharedScope,
                                            animatedContentScope = animated,
                                        )
                                    }
                                },
                            )
                        }
                    }

                    // Add / Edit / Repick Source Modal Sheet overlay
                    activeSetupModel?.let { setupModel ->
                        BackHandler {
                            val s = setupModel.state.value
                            if (s.step == SetupStep.Choose || (s.step == SetupStep.Form && s.isEditMode) || (s.step == SetupStep.Folders && s.isRepickMode)) {
                                activeSetupModel = null
                            } else {
                                setupModel.goBack()
                            }
                        }
                        AddSourceSheet(
                            model = setupModel,
                            onPickLocalFolder = { folderPicker.launch(null) },
                            onOpenSingleFile = { singleVideoPicker.launch(arrayOf("video/*")) },
                            onDismiss = { activeSetupModel = null },
                            onSaved = {
                                activeSetupModel = null
                                app.sourcesSession.refresh()
                                app.libraryStore.reload(silent = true)
                            },
                        )
                    }

                    // Full-screen Player overlay (z-order above everything, matching iOS RootView zIndex(20))
                    if (playerPresented) {
                        BackHandler {
                            app.dismissPlayer()
                            refreshTick++
                        }
                        PlayerScreen(
                            controller = app.playerController,
                            onClose = {
                                app.dismissPlayer()
                                refreshTick++
                            },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun CoreFailureScreen(
    reason: CoreOpenFailure,
    onRetry: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Box(Modifier.fillMaxSize().background(colors.g), contentAlignment = Alignment.Center) {
        Column(
            modifier = Modifier.padding(32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.core_failed_title), color = colors.tx, style = VeloxType.sectionTitle)
            Text(
                text = when (reason) {
                    CoreOpenFailure.Storage -> stringResource(R.string.core_failed_storage)
                    CoreOpenFailure.NativeLibraryMissing -> stringResource(R.string.core_failed_native)
                    else -> stringResource(R.string.load_error)
                },
                color = colors.t2,
                style = VeloxType.body,
            )
            Box(
                modifier = Modifier
                    .clip(RoundedCornerShape(VeloxRadii.pill))
                    .background(colors.lp)
                    .clickable(onClick = onRetry)
                    .padding(horizontal = 24.dp, vertical = 12.dp),
            ) {
                Text(stringResource(R.string.retry), color = PlayInk, style = VeloxType.button)
            }
        }
    }
}
