package io.github.veloxmediastudio.velox.ui

import android.content.Context
import android.content.SharedPreferences
import android.net.Uri
import io.github.veloxmediastudio.velox.BuildConfig
import io.github.veloxmediastudio.velox.core.AndroidNsdDiscovery
import io.github.veloxmediastudio.velox.core.AndroidSafHelper
import io.github.veloxmediastudio.velox.core.AndroidSecretStore
import io.github.veloxmediastudio.velox.core.ArtworkPipeline
import io.github.veloxmediastudio.velox.core.CoreArtworkSource
import io.github.veloxmediastudio.velox.core.CoreHost
import io.github.veloxmediastudio.velox.core.EmptyNearbyDiscoveryClient
import io.github.veloxmediastudio.velox.core.MemorySecretStore
import io.github.veloxmediastudio.velox.core.NearbyDiscoveryClient
import io.github.veloxmediastudio.velox.core.NetworkWatcher
import io.github.veloxmediastudio.velox.data.LibraryBrowseStore
import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.LibraryClients
import io.github.veloxmediastudio.velox.data.RecentSearchStorage
import io.github.veloxmediastudio.velox.data.SearchModel
import io.github.veloxmediastudio.velox.data.SortPreferencesStore
import io.github.veloxmediastudio.velox.data.SourcesSession
import io.github.veloxmediastudio.velox.data.model.AppearanceChoice
import io.github.veloxmediastudio.velox.data.model.EmptyImageCacheClient
import io.github.veloxmediastudio.velox.data.model.EmptyLibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.EmptySearchClient
import io.github.veloxmediastudio.velox.data.model.EmptySourceSetupClient
import io.github.veloxmediastudio.velox.data.model.EmptySourcesClient
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.PlayTarget
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.SourceSetupClient
import io.github.veloxmediastudio.velox.data.model.SourcesClient
import io.github.veloxmediastudio.velox.data.model.WallSort
import io.github.veloxmediastudio.velox.live.CoreImageCacheClient
import io.github.veloxmediastudio.velox.live.CoreLibraryBrowseClient
import io.github.veloxmediastudio.velox.live.CoreLibraryClient
import io.github.veloxmediastudio.velox.live.CoreSearchClient
import io.github.veloxmediastudio.velox.live.CoreSetupClient
import io.github.veloxmediastudio.velox.live.CoreSourcesClient
import io.github.veloxmediastudio.velox.player.PlayerController
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

private class PrefsSortStore(private val prefs: SharedPreferences) : SortPreferencesStore {
    override fun loadSort(): Pair<WallSort, SortDirection> {
        val sort = runCatching { WallSort.valueOf(prefs.getString("wall_sort", "") ?: "") }.getOrDefault(WallSort.AddedAt)
        val dir = runCatching { SortDirection.valueOf(prefs.getString("wall_dir", "") ?: "") }.getOrDefault(sort.defaultDirection)
        return sort to dir
    }

    override fun saveSort(sort: WallSort, direction: SortDirection) {
        prefs.edit().putString("wall_sort", sort.name).putString("wall_dir", direction.name).apply()
    }
}

private class PrefsRecentSearchStore(private val prefs: SharedPreferences) : RecentSearchStorage {
    override fun load(): List<String> =
        prefs.getString("recent_searches", "").orEmpty().split("\n").filter { it.isNotBlank() }

    override fun save(items: List<String>) {
        prefs.edit().putString("recent_searches", items.joinToString("\n")).apply()
    }
}

/**
 * Top-level Android app container mirroring `iosApp/Velox/App/AppModel.swift`.
 * Owns CoreHost (when running live), Debug sample clients (when launched in a
 * Debug UI scenario or without native `.so`), ArtworkPipeline, NetworkWatcher,
 * LibraryBrowseStore, SourcesSession, SearchModel, PlayerController, and Appearance.
 */
class AppModel(
    context: Context,
    val launch: LaunchConfig,
) {
    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences("velox_prefs", Context.MODE_PRIVATE)
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    val useSampleMode: Boolean = BuildConfig.DEBUG && (
        launch.scenario != null || launch.screen != null || !isNativeCoreAvailable()
        )

    val coreHost: CoreHost? = if (!useSampleMode) {
        CoreHost(
            config = CoreHost.defaultConfig(appContext),
            secretStore = if (BuildConfig.DEBUG && launch.scenario == "memorySecrets") {
                MemorySecretStore()
            } else {
                AndroidSecretStore(appContext)
            },
            localRoots = CoreHost.defaultLocalRoots(appContext),
        )
    } else {
        null
    }

    val artworkPipeline = ArtworkPipeline().apply {
        coreHost?.let { source = CoreArtworkSource(it) }
    }

    val libraryClient: LibraryClient
    val browseClient: LibraryBrowseClient
    val sourcesClient: SourcesClient
    val setupClient: SourceSetupClient
    val searchClient: SearchClient
    val nearbyClient: NearbyDiscoveryClient
    val imageCacheClient: ImageCacheClient

    init {
        if (coreHost != null) {
            libraryClient = CoreLibraryClient(coreHost)
            browseClient = CoreLibraryBrowseClient(coreHost)
            sourcesClient = CoreSourcesClient(coreHost)
            setupClient = CoreSetupClient(coreHost)
            searchClient = CoreSearchClient(coreHost)
            nearbyClient = AndroidNsdDiscovery(appContext)
            imageCacheClient = CoreImageCacheClient(coreHost)
        } else if (BuildConfig.DEBUG) {
            libraryClient = LibraryClients.create(launch.scenario)
            val sampleSources = instantiateSample<SourcesClient>("SampleSourcesClient", launch.scenario) ?: EmptySourcesClient
            sourcesClient = sampleSources
            browseClient = instantiateSample<LibraryBrowseClient>("SampleLibraryBrowseClient", launch.scenario) ?: EmptyLibraryBrowseClient
            setupClient = instantiateSampleWithArg<SourceSetupClient>("SampleSetupClient", sampleSources) ?: EmptySourceSetupClient
            searchClient = instantiateNoArg<SearchClient>("SampleSearchClient") ?: EmptySearchClient
            nearbyClient = instantiateNoArg<NearbyDiscoveryClient>("SampleNearbyDiscoveryClient") ?: EmptyNearbyDiscoveryClient
            imageCacheClient = instantiateNoArg<ImageCacheClient>("SampleImageCacheClient") ?: EmptyImageCacheClient
        } else {
            libraryClient = LibraryClients.create(null)
            browseClient = EmptyLibraryBrowseClient
            sourcesClient = EmptySourcesClient
            setupClient = EmptySourceSetupClient
            searchClient = EmptySearchClient
            nearbyClient = EmptyNearbyDiscoveryClient
            imageCacheClient = EmptyImageCacheClient
        }
    }

    private val _appearance = MutableStateFlow(
        when (launch.theme) {
            "dark" -> AppearanceChoice.Dark
            "light" -> AppearanceChoice.Light
            else -> AppearanceChoice.fromStored(prefs.getString("appearance", null))
        },
    )
    val appearance: StateFlow<AppearanceChoice> = _appearance.asStateFlow()

    private val _playerPresented = MutableStateFlow(false)
    val playerPresented: StateFlow<Boolean> = _playerPresented.asStateFlow()

    val libraryStore = LibraryBrowseStore(browseClient, scope, PrefsSortStore(prefs))
    val sourcesSession = SourcesSession(
        client = sourcesClient,
        setupClient = setupClient,
        nearbyClient = nearbyClient,
        scope = scope,
        onWillRemoveSource = { removedId ->
            if (_playerPresented.value) {
                dismissPlayer()
            }
        },
    )
    val searchModel = SearchModel(searchClient, scope, PrefsRecentSearchStore(prefs))

    private val playerControllerLazy = lazy(LazyThreadSafetyMode.NONE) {
        PlayerController(
            context = appContext,
            coreHost = coreHost,
            onCloseRequested = { dismissPlayer() },
        )
    }
    val playerController: PlayerController
        get() = playerControllerLazy.value

    private val networkWatcher: NetworkWatcher? = coreHost?.let { host ->
        NetworkWatcher(
            context = appContext,
            scope = scope,
            onMeteredChanged = { host.setNetworkMetered(it) },
            onNetworkChanged = {
                host.onNetworkChanged()
                artworkPipeline.retryFailed()
            },
        )
    }

    val missingMetadataKey: Boolean get() = coreHost?.missingMetadataKey ?: false

    fun start() {
        networkWatcher?.start()
        libraryStore.start()
        sourcesSession.start()
    }

    fun onForeground() {
        coreHost?.setForeground(true)
        if (playerControllerLazy.isInitialized()) {
            playerControllerLazy.value.onForeground()
        }
    }

    fun onBackground() {
        coreHost?.setForeground(false)
        artworkPipeline.trimMemory(aggressive = false)
        if (playerControllerLazy.isInitialized()) {
            playerControllerLazy.value.onBackground()
        }
    }

    fun setAppearance(choice: AppearanceChoice) {
        _appearance.value = choice
        prefs.edit().putString("appearance", choice.storedValue).apply()
    }

    fun play(target: PlayTarget) {
        _playerPresented.value = true
        playerController.open(target)
    }

    fun openSingleVideoUri(uri: Uri) {
        val title = uri.lastPathSegment?.substringAfterLast('/')?.substringBeforeLast('.') ?: "Video"
        play(PlayTarget.LocalUri(uriString = uri.toString(), displayTitle = title))
    }

    fun registerLocalTreeUri(treeUri: Uri): Pair<String, String>? {
        AndroidSafHelper.takePersistableReadPermission(appContext, treeUri)
        val path = AndroidSafHelper.resolveTreeUriToPath(treeUri) ?: return null
        val displayName = AndroidSafHelper.displayNameForTreeUri(treeUri)
        val entry = coreHost?.localRoots?.add(path, treeUri.toString(), displayName)
        return (entry?.address ?: path) to displayName
    }

    fun dismissPlayer() {
        if (!_playerPresented.value) return
        _playerPresented.value = false
        if (playerControllerLazy.isInitialized()) {
            playerControllerLazy.value.stopAndClose()
        }
        libraryStore.reload(silent = true)
        sourcesSession.refresh()
        searchModel.refresh()
    }

    fun shutdown() {
        networkWatcher?.stop()
        libraryStore.stop()
        sourcesSession.stop()
        if (playerControllerLazy.isInitialized()) {
            playerControllerLazy.value.shutdown()
        }
        coreHost?.shutdownNow()
        scope.cancel()
    }

    companion object {
        private fun isNativeCoreAvailable(): Boolean = runCatching {
            System.loadLibrary("velox_ffi")
            true
        }.getOrDefault(false)

        @Suppress("UNCHECKED_CAST")
        private fun <T> instantiateSample(simpleName: String, scenario: String?): T? = runCatching {
            val cls = Class.forName("io.github.veloxmediastudio.velox.sample.$simpleName")
            cls.getConstructor(String::class.java).newInstance(scenario) as T
        }.getOrNull()

        @Suppress("UNCHECKED_CAST")
        private fun <T> instantiateSampleWithArg(simpleName: String, arg: Any): T? = runCatching {
            val cls = Class.forName("io.github.veloxmediastudio.velox.sample.$simpleName")
            cls.getConstructor(arg.javaClass).newInstance(arg) as T
        }.getOrNull()

        @Suppress("UNCHECKED_CAST")
        private fun <T> instantiateNoArg(simpleName: String): T? = runCatching {
            val cls = Class.forName("io.github.veloxmediastudio.velox.sample.$simpleName")
            cls.getConstructor().newInstance() as T
        }.getOrNull()
    }
}
