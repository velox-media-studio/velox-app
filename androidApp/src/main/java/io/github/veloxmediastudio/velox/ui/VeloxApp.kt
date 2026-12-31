package io.github.veloxmediastudio.velox.ui

import androidx.compose.animation.SharedTransitionLayout
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Density
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation3.runtime.NavKey
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.runtime.rememberNavBackStack
import androidx.navigation3.ui.LocalNavAnimatedContentScope
import androidx.navigation3.ui.NavDisplay
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.LibraryClients
import io.github.veloxmediastudio.velox.data.LoadViewModel
import io.github.veloxmediastudio.velox.data.model.LibraryEntry
import io.github.veloxmediastudio.velox.data.model.LibraryEntryType
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.ui.screens.DetailScreen
import io.github.veloxmediastudio.velox.ui.screens.LibraryScreen
import io.github.veloxmediastudio.velox.ui.screens.PlayerPlaceholderScreen
import io.github.veloxmediastudio.velox.ui.screens.SeriesScreen
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.SystemBarAppearance
import io.github.veloxmediastudio.velox.ui.theme.VeloxTheme
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import kotlinx.serialization.Serializable

data class LaunchConfig(
    val screen: String? = null,
    val scenario: String? = null,
    val theme: String? = null,
    val fontScale: Float = 1f,
    val open: String? = null,
)

@Serializable
data object LibraryKey : NavKey

@Serializable
data object SourcesKey : NavKey

@Serializable
data object SearchKey : NavKey

@Serializable
data class DetailKey(val id: Long, val openQuality: Boolean = false) : NavKey

@Serializable
data class SeriesKey(val id: Long) : NavKey

@Serializable
data class PlayerKey(
    val title: String,
    val fileId: Long? = null,
    val startMs: Long = 0L,
    val qualityId: String? = null,
) : NavKey

private enum class TopTab(val labelRes: Int, val icon: ImageVector) {
    Library(R.string.nav_library, Icons.Default.GridView),
    Sources(R.string.nav_sources, Icons.Default.Folder),
    Search(R.string.nav_search, Icons.Default.Search),
}

@Composable
private fun TopLevelScaffold(
    selected: TopTab,
    onSelect: (TopTab) -> Unit,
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
                    icon = {
                        Icon(
                            imageVector = tab.icon,
                            contentDescription = null,
                        )
                    },
                    label = {
                        Text(
                            text = stringResource(tab.labelRes),
                            style = VeloxType.navLabel,
                            fontWeight = if (tab == selected) FontWeight.SemiBold else FontWeight.Medium,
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
    val systemDark = isSystemInDarkTheme()
    val darkTheme = when (launch.theme) {
        "dark" -> true
        "light" -> false
        else -> systemDark
    }
    val baseDensity = LocalDensity.current
    val density = remember(baseDensity, launch.fontScale) {
        if (kotlin.math.abs(launch.fontScale - 1f) > 0.01f) {
            Density(baseDensity.density, launch.fontScale)
        } else {
            baseDensity
        }
    }
    VeloxTheme(darkTheme = darkTheme) {
        CompositionLocalProvider(LocalDensity provides density) {
            val client = remember(launch.scenario) { LibraryClients.create(launch.scenario) }
            val initialKeys = remember {
                when (launch.screen) {
                    "detail" -> arrayOf<NavKey>(LibraryKey, DetailKey(0L, false))
                    "quality" -> arrayOf<NavKey>(LibraryKey, DetailKey(0L, true))
                    "series" -> arrayOf<NavKey>(LibraryKey, SeriesKey(0L))
                    "files" -> arrayOf<NavKey>(SourcesKey)
                    "search" -> arrayOf<NavKey>(SearchKey)
                    else -> arrayOf<NavKey>(LibraryKey)
                }
            }
            val backStack = rememberNavBackStack(*initialKeys)
            var refreshTick by rememberSaveable { mutableIntStateOf(0) }
            val goBack: () -> Unit = {
                if (backStack.size > 1) {
                    val top = backStack.lastOrNull()
                    backStack.removeAt(backStack.lastIndex)
                    if (top is PlayerKey) refreshTick++
                } else {
                    onExit()
                }
            }
            val scope = androidx.compose.runtime.rememberCoroutineScope()
            val browseClient = remember(launch.scenario) {
                if (io.github.veloxmediastudio.velox.BuildConfig.DEBUG) {
                    runCatching {
                        Class.forName("io.github.veloxmediastudio.velox.sample.SampleLibraryBrowseClient")
                            .getConstructor(String::class.java)
                            .newInstance(launch.scenario) as io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
                    }.getOrDefault(io.github.veloxmediastudio.velox.data.model.EmptyLibraryBrowseClient)
                } else {
                    io.github.veloxmediastudio.velox.data.model.EmptyLibraryBrowseClient
                }
            }
            val libraryStore = remember(browseClient) {
                io.github.veloxmediastudio.velox.data.LibraryBrowseStore(browseClient, scope)
            }
            androidx.compose.runtime.DisposableEffect(libraryStore) {
                libraryStore.start()
                onDispose { libraryStore.stop() }
            }
            val libraryState by libraryStore.state.collectAsStateWithLifecycle()
            var pastHero by remember { androidx.compose.runtime.mutableStateOf(false) }

            SharedTransitionLayout {
                val sharedScope = this
                NavDisplay(
                    backStack = backStack,
                    sharedTransitionScope = sharedScope,
                    modifier = Modifier.fillMaxSize(),
                    onBack = goBack,
                    entryProvider = entryProvider {
                        entry<LibraryKey> { _ ->
                            val animated = LocalNavAnimatedContentScope.current
                            TopLevelScaffold(selected = TopTab.Library, onSelect = { tab ->
                                backStack.clear()
                                backStack.add(when (tab) { TopTab.Library -> LibraryKey; TopTab.Sources -> SourcesKey; TopTab.Search -> SearchKey })
                            }) {
                                Box(Modifier.fillMaxSize()) {
                                    LibraryScreen(
                                        state = libraryState,
                                        missingMetadataKey = false,
                                        showSettingsButton = false,
                                        onOpenSettings = {},
                                        onOpenSources = {
                                            backStack.clear()
                                            backStack.add(SourcesKey)
                                        },
                                        onOpenMovie = { id -> backStack.add(DetailKey(id)) },
                                        onOpenShow = { id -> backStack.add(SeriesKey(id)) },
                                        onPlayContinue = { item ->
                                            backStack.add(PlayerKey(item.title, item.fileId, item.action.startMs))
                                        },
                                        onSelectCategory = libraryStore::setCategory,
                                        onToggleUnwatched = libraryStore::toggleUnwatched,
                                        onToggleLongUnwatched = libraryStore::toggleLongUnwatched,
                                        onToggle4K = libraryStore::toggleUhd4K,
                                        onToggleHdr = libraryStore::toggleHdr,
                                        onSelectYear = libraryStore::setYear,
                                        onSelectGenre = libraryStore::setGenre,
                                        onSelectSort = libraryStore::setSort,
                                        onClearFilters = libraryStore::clearFilters,
                                        onRetry = { libraryStore.reload(silent = false) },
                                        onRetryOffline = libraryStore::retryOffline,
                                        onDismissStillOffline = libraryStore::dismissStillOfflineNotice,
                                        onLoadMore = libraryStore::loadMoreIfNeeded,
                                        onPastHeroChanged = { pastHero = it },
                                        sharedTransitionScope = sharedScope,
                                        animatedContentScope = animated,
                                    )
                                }
                            }
                        }
                        entry<SourcesKey> { _ ->
                            TopLevelScaffold(selected = TopTab.Sources, onSelect = { tab ->
                                backStack.clear()
                                backStack.add(when (tab) { TopTab.Library -> LibraryKey; TopTab.Sources -> SourcesKey; TopTab.Search -> SearchKey })
                            }) {
                                Box(Modifier.fillMaxSize())
                            }
                        }
                        entry<SearchKey> { _ ->
                            TopLevelScaffold(selected = TopTab.Search, onSelect = { tab ->
                                backStack.clear()
                                backStack.add(when (tab) { TopTab.Library -> LibraryKey; TopTab.Sources -> SourcesKey; TopTab.Search -> SearchKey })
                            }) {
                                Box(Modifier.fillMaxSize())
                            }
                        }
                        entry<DetailKey> { key ->
                            val vm: LoadViewModel<MovieDetail> = viewModel(
                                key = "detail-${key.id}-${launch.scenario.orEmpty()}",
                                factory = factory { LoadViewModel { client.movieDetail(key.id) } },
                            )
                            val state by vm.state.collectAsStateWithLifecycle()
                            val saving by vm.saving.collectAsStateWithLifecycle()
                            val animated = LocalNavAnimatedContentScope.current
                            LaunchedEffect(refreshTick) {
                                if (refreshTick > 0) vm.refreshSilently()
                            }
                            DetailScreen(
                                state = state,
                                initialQualityOpen = key.openQuality,
                                initialOpen = launch.open,
                                onBack = goBack,
                                onRetry = vm::retry,
                                onPlay = { title, fileId, startMs, qualityId ->
                                    backStack.add(PlayerKey(title, fileId, startMs, qualityId))
                                },
                                onSetWatched = { watched, onError ->
                                    vm.save({ client.setMovieWatched(key.id, watched) }, onError)
                                },
                                saving = saving,
                                sharedTransitionScope = sharedScope,
                                animatedContentScope = animated,
                            )
                        }
                        entry<SeriesKey> { key ->
                            val vm: LoadViewModel<ShowDetail> = viewModel(
                                key = "series-${key.id}-${launch.scenario.orEmpty()}",
                                factory = factory { LoadViewModel { client.showDetail(key.id) } },
                            )
                            val state by vm.state.collectAsStateWithLifecycle()
                            val saving by vm.saving.collectAsStateWithLifecycle()
                            val animated = LocalNavAnimatedContentScope.current
                            LaunchedEffect(refreshTick) {
                                if (refreshTick > 0) vm.refreshSilently()
                            }
                            SeriesScreen(
                                state = state,
                                initialOpen = launch.open,
                                onBack = goBack,
                                onRetry = vm::retry,
                                onPlay = { title, fileId, startMs, qualityId ->
                                    backStack.add(PlayerKey(title, fileId, startMs, qualityId))
                                },
                                onSetWatched = { watched, onError ->
                                    vm.save({ client.setShowWatched(key.id, watched) }, onError)
                                },
                                saving = saving,
                                sharedTransitionScope = sharedScope,
                                animatedContentScope = animated,
                            )
                        }
                        entry<PlayerKey> { key ->
                            PlayerPlaceholderScreen(
                                title = key.title,
                                startMs = key.startMs,
                                fileId = key.fileId,
                                qualityId = key.qualityId,
                                onBack = goBack,
                            )
                        }
                    },
                )
            }
        }
    }
}
