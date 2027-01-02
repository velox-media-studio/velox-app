package io.github.veloxmediastudio.velox.ui

import android.content.Context
import android.content.SharedPreferences
import android.net.Uri
import dev.zacsweers.metro.AppScope
import dev.zacsweers.metro.Inject
import dev.zacsweers.metro.SingleIn
import io.github.veloxmediastudio.velox.core.AndroidSafHelper
import io.github.veloxmediastudio.velox.core.ArtworkPipeline
import io.github.veloxmediastudio.velox.core.CoreHost
import io.github.veloxmediastudio.velox.core.NearbyDiscoveryClient
import io.github.veloxmediastudio.velox.core.NetworkWatcher
import io.github.veloxmediastudio.velox.data.LibraryBrowseStore
import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.SearchModel
import io.github.veloxmediastudio.velox.data.SourcesSession
import io.github.veloxmediastudio.velox.data.model.AppearanceChoice
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.PlayTarget
import io.github.veloxmediastudio.velox.data.model.PosterBadgeChoice
import io.github.veloxmediastudio.velox.data.model.PreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SourceSetupClient
import io.github.veloxmediastudio.velox.data.model.SourcesClient
import io.github.veloxmediastudio.velox.data.model.StorageClient
import io.github.veloxmediastudio.velox.di.VeloxRuntimeMode
import io.github.veloxmediastudio.velox.player.PlayerController
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

data class LaunchConfig(
    val screen: String? = null,
    val scenario: String? = null,
    val theme: String? = null,
    val fontScale: Float = 1f,
    val open: String? = null,
)

/**
 * Top-level Android app container mirroring `apps/apple/Velox/App/AppModel.swift`.
 * Dependencies (CoreHost, variant-bound clients, ArtworkPipeline, stores) are
 * wired at compile time by Metro via [io.github.veloxmediastudio.velox.di.VeloxGraph].
 */
@Inject
@SingleIn(AppScope::class)
class AppModel(
    private val appContext: Context,
    val launch: LaunchConfig,
    private val prefs: SharedPreferences,
    val scope: CoroutineScope,
    runtimeMode: VeloxRuntimeMode,
    val coreHost: CoreHost?,
    val artworkPipeline: ArtworkPipeline,
    val libraryClient: LibraryClient,
    val browseClient: LibraryBrowseClient,
    val sourcesClient: SourcesClient,
    val setupClient: SourceSetupClient,
    val searchClient: SearchClient,
    val nearbyClient: NearbyDiscoveryClient,
    val imageCacheClient: ImageCacheClient,
    val previewCacheClient: PreviewCacheClient,
    val storageClient: StorageClient,
    val libraryStore: LibraryBrowseStore,
    val searchModel: SearchModel,
) {
    val useSampleMode: Boolean = runtimeMode.useSampleMode

    private val _appearance = MutableStateFlow(
        when (launch.theme) {
            "dark" -> AppearanceChoice.Dark
            "light" -> AppearanceChoice.Light
            else -> AppearanceChoice.fromStored(prefs.getString("appearance", null))
        },
    )
    val appearance: StateFlow<AppearanceChoice> = _appearance.asStateFlow()

    private val _posterBadges = MutableStateFlow(
        PosterBadgeChoice.fromStored(prefs.getString("posterBadges", null)),
    )
    val posterBadges: StateFlow<PosterBadgeChoice> = _posterBadges.asStateFlow()

    private val _scrubPictures = MutableStateFlow(prefs.getBoolean("scrubPictures", true))
    val scrubPictures: StateFlow<Boolean> = _scrubPictures.asStateFlow()

    @Volatile private var networkMetered: Boolean = false

    private val _playerPresented = MutableStateFlow(false)
    val playerPresented: StateFlow<Boolean> = _playerPresented.asStateFlow()

    val sourcesSession = SourcesSession(
        client = sourcesClient,
        setupClient = setupClient,
        nearbyClient = nearbyClient,
        scope = scope,
        onWillRemoveSource = { _ ->
            if (_playerPresented.value) {
                dismissPlayer()
            }
        },
    )

    private val playerControllerLazy = lazy(LazyThreadSafetyMode.NONE) {
        PlayerController(
            context = appContext,
            coreHost = coreHost,
            onCloseRequested = { dismissPlayer() },
        ).apply {
            setScrubPicturesEnabled(_scrubPictures.value)
            setNetworkMetered(networkMetered)
        }
    }
    val playerController: PlayerController
        get() = playerControllerLazy.value

    private val networkWatcher: NetworkWatcher? = coreHost?.let { host ->
        NetworkWatcher(
            context = appContext,
            scope = scope,
            onMeteredChanged = { metered ->
                networkMetered = metered
                host.setNetworkMetered(metered)
                if (playerControllerLazy.isInitialized()) {
                    playerControllerLazy.value.setNetworkMetered(metered)
                }
            },
            onNetworkChanged = {
                host.onNetworkChanged()
                artworkPipeline.retryFailed()
            },
        )
    }

    val missingMetadataKey: Boolean get() = coreHost?.missingMetadataKey ?: false

    fun start() {
        libraryStore.setPosterBadges(_posterBadges.value.isEnabled)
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

    fun setPosterBadges(choice: PosterBadgeChoice) {
        _posterBadges.value = choice
        prefs.edit().putString("posterBadges", choice.storedValue).apply()
        libraryStore.setPosterBadges(choice.isEnabled)
    }

    fun setScrubPictures(enabled: Boolean) {
        _scrubPictures.value = enabled
        prefs.edit().putBoolean("scrubPictures", enabled).apply()
        if (playerControllerLazy.isInitialized()) {
            playerControllerLazy.value.setScrubPicturesEnabled(enabled)
        }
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
}
