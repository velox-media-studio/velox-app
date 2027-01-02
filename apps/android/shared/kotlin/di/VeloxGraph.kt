package io.github.veloxmediastudio.velox.di

import android.content.Context
import android.content.SharedPreferences
import dev.zacsweers.metro.AppScope
import dev.zacsweers.metro.DependencyGraph
import dev.zacsweers.metro.Provides
import dev.zacsweers.metro.SingleIn
import io.github.veloxmediastudio.velox.BuildConfig
import io.github.veloxmediastudio.velox.core.AndroidNsdDiscovery
import io.github.veloxmediastudio.velox.core.AndroidSecretStore
import io.github.veloxmediastudio.velox.core.ArtworkPipeline
import io.github.veloxmediastudio.velox.core.CoreArtworkSource
import io.github.veloxmediastudio.velox.core.CoreHost
import io.github.veloxmediastudio.velox.core.MemorySecretStore
import io.github.veloxmediastudio.velox.core.NearbyDiscoveryClient
import io.github.veloxmediastudio.velox.data.LibraryBrowseStore
import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.RecentSearchStorage
import io.github.veloxmediastudio.velox.data.SearchModel
import io.github.veloxmediastudio.velox.data.SortPreferencesStore
import io.github.veloxmediastudio.velox.data.model.EmptyPreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.EmptyStorageClient
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.PreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.StorageClient
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.SourceSetupClient
import io.github.veloxmediastudio.velox.data.model.SourcesClient
import io.github.veloxmediastudio.velox.data.model.WallSort
import io.github.veloxmediastudio.velox.live.CoreImageCacheClient
import io.github.veloxmediastudio.velox.live.CoreLibraryBrowseClient
import io.github.veloxmediastudio.velox.live.CoreLibraryClient
import io.github.veloxmediastudio.velox.live.CorePreviewCacheClient
import io.github.veloxmediastudio.velox.live.CoreStorageClient
import io.github.veloxmediastudio.velox.live.CoreSearchClient
import io.github.veloxmediastudio.velox.live.CoreSetupClient
import io.github.veloxmediastudio.velox.live.CoreSourcesClient
import io.github.veloxmediastudio.velox.ui.AppModel
import io.github.veloxmediastudio.velox.ui.LaunchConfig
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import java.io.File

/**
 * Bundle of client implementations resolved for either Live (Rust core),
 * Debug sample scenarios, or Release fallback.
 */
data class VeloxClients(
    val libraryClient: LibraryClient,
    val browseClient: LibraryBrowseClient,
    val sourcesClient: SourcesClient,
    val setupClient: SourceSetupClient,
    val searchClient: SearchClient,
    val nearbyClient: NearbyDiscoveryClient,
    val imageCacheClient: ImageCacheClient,
    val previewCacheClient: PreviewCacheClient = EmptyPreviewCacheClient,
    val storageClient: StorageClient = EmptyStorageClient,
)

/**
 * Variant-specific fallback client factory contributed via `@ContributesTo(AppScope::class)`
 * from `shared/debug` (sample clients) or `shared/release` (empty fallback, zero reflection).
 */
interface FallbackClientsFactory {
    fun create(scenario: String?): VeloxClients
}

/** Indicates whether this session runs in sample UI mode instead of native Rust Core. */
data class VeloxRuntimeMode(val useSampleMode: Boolean)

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
 * Compile-time Metro dependency graph for the Velox Android application.
 *
 * Variant-specific bindings (`FallbackClientsFactory`) are merged automatically
 * via `@ContributesTo(AppScope::class)` from `shared/debug` or `shared/release`.
 */
@DependencyGraph(AppScope::class)
interface VeloxGraph {
    val appModel: AppModel

    @DependencyGraph.Factory
    interface Factory {
        fun create(
            @Provides appContext: Context,
            @Provides launch: LaunchConfig,
        ): VeloxGraph
    }

    @Provides
    @SingleIn(AppScope::class)
    fun provideSharedPreferences(appContext: Context): SharedPreferences =
        appContext.getSharedPreferences("velox_prefs", Context.MODE_PRIVATE)

    @Provides
    @SingleIn(AppScope::class)
    fun provideAppScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @Provides
    @SingleIn(AppScope::class)
    fun provideSortPreferencesStore(prefs: SharedPreferences): SortPreferencesStore =
        PrefsSortStore(prefs)

    @Provides
    @SingleIn(AppScope::class)
    fun provideRecentSearchStorage(prefs: SharedPreferences): RecentSearchStorage =
        PrefsRecentSearchStore(prefs)

    @Provides
    @SingleIn(AppScope::class)
    fun provideRuntimeMode(launch: LaunchConfig): VeloxRuntimeMode =
        VeloxRuntimeMode(
            useSampleMode = BuildConfig.DEBUG && (
                launch.scenario != null || launch.screen != null || !isNativeCoreAvailable()
                ),
        )

    @Provides
    @SingleIn(AppScope::class)
    fun provideCoreHost(
        appContext: Context,
        launch: LaunchConfig,
        mode: VeloxRuntimeMode,
    ): CoreHost? = if (!mode.useSampleMode) {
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

    @Provides
    @SingleIn(AppScope::class)
    fun provideArtworkPipeline(coreHost: CoreHost?): ArtworkPipeline =
        ArtworkPipeline().apply {
            coreHost?.let { source = CoreArtworkSource(it) }
        }

    @Provides
    @SingleIn(AppScope::class)
    fun provideClients(
        appContext: Context,
        launch: LaunchConfig,
        coreHost: CoreHost?,
        fallbackFactory: FallbackClientsFactory,
    ): VeloxClients = if (coreHost != null) {
        val playerCacheDir = File(appContext.cacheDir, "velox-player").apply { mkdirs() }.absolutePath
        VeloxClients(
            libraryClient = CoreLibraryClient(coreHost),
            browseClient = CoreLibraryBrowseClient(coreHost),
            sourcesClient = CoreSourcesClient(coreHost),
            setupClient = CoreSetupClient(coreHost),
            searchClient = CoreSearchClient(coreHost),
            nearbyClient = AndroidNsdDiscovery(appContext),
            imageCacheClient = CoreImageCacheClient(coreHost),
            previewCacheClient = CorePreviewCacheClient(playerCacheDir),
            storageClient = CoreStorageClient(appContext, playerCacheDir),
        )
    } else {
        fallbackFactory.create(launch.scenario)
    }

    @Provides
    fun provideLibraryClient(clients: VeloxClients): LibraryClient = clients.libraryClient

    @Provides
    fun provideLibraryBrowseClient(clients: VeloxClients): LibraryBrowseClient = clients.browseClient

    @Provides
    fun provideSourcesClient(clients: VeloxClients): SourcesClient = clients.sourcesClient

    @Provides
    fun provideSourceSetupClient(clients: VeloxClients): SourceSetupClient = clients.setupClient

    @Provides
    fun provideSearchClient(clients: VeloxClients): SearchClient = clients.searchClient

    @Provides
    fun provideNearbyDiscoveryClient(clients: VeloxClients): NearbyDiscoveryClient = clients.nearbyClient

    @Provides
    fun provideImageCacheClient(clients: VeloxClients): ImageCacheClient = clients.imageCacheClient

    @Provides
    fun providePreviewCacheClient(clients: VeloxClients): PreviewCacheClient = clients.previewCacheClient

    @Provides
    fun provideStorageClient(clients: VeloxClients): StorageClient = clients.storageClient

    @Provides
    @SingleIn(AppScope::class)
    fun provideLibraryBrowseStore(
        browseClient: LibraryBrowseClient,
        scope: CoroutineScope,
        sortPrefs: SortPreferencesStore,
    ): LibraryBrowseStore = LibraryBrowseStore(browseClient, scope, sortPrefs)

    @Provides
    @SingleIn(AppScope::class)
    fun provideSearchModel(
        searchClient: SearchClient,
        scope: CoroutineScope,
        recentStorage: RecentSearchStorage,
    ): SearchModel = SearchModel(searchClient, scope, recentStorage)

    companion object {
        private fun isNativeCoreAvailable(): Boolean = runCatching {
            System.loadLibrary("velox_ffi")
            true
        }.getOrDefault(false)
    }
}
