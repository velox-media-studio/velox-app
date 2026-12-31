package io.github.veloxmediastudio.velox.core

import android.content.Context
import android.os.Environment
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import uniffi.velox_ffi.FfiCore
import uniffi.velox_ffi.FfiCoreConfig
import uniffi.velox_ffi.FfiCoreException
import uniffi.velox_ffi.FfiLibrary
import uniffi.velox_ffi.FfiSecretStore
import uniffi.velox_ffi.FfiSources
import java.io.File
import java.util.Locale
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

data class CoreServices(
    val core: FfiCore,
    val sources: FfiSources,
    val library: FfiLibrary,
)

enum class CoreOpenFailure { Storage, Closed, NativeLibraryMissing, Other }

sealed interface CoreHostState {
    data object Opening : CoreHostState
    data class Ready(val services: CoreServices) : CoreHostState
    data class Failed(val reason: CoreOpenFailure, val detail: String = "") : CoreHostState
}

/**
 * Thread-safe blocking latch so off-main-thread playback control threads can
 * wait briefly for FfiLibrary on cold launch without touching UI state.
 */
class CoreGate {
    private val lock = ReentrantLock()
    private val ready = lock.newCondition()
    private var resolved = false
    private var library: FfiLibrary? = null

    fun setLibrary(lib: FfiLibrary?) {
        lock.withLock {
            library = lib
            resolved = true
            ready.signalAll()
        }
    }

    fun reset() {
        lock.withLock {
            library = null
            resolved = false
        }
    }

    fun waitForLibrary(timeoutMs: Long): FfiLibrary? {
        val deadlineNanos = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs)
        return lock.withLock {
            while (!resolved) {
                val remaining = deadlineNanos - System.nanoTime()
                if (remaining <= 0L) break
                runCatching { ready.awaitNanos(remaining) }
            }
            library
        }
    }
}

/**
 * Owns the native Rust `FfiCore` singleton lifecycle on Android, matching iOS `CoreHost`.
 */
class CoreHost(
    private val config: FfiCoreConfig,
    private val secretStore: FfiSecretStore,
    val localRoots: LocalRootRegistry,
    private val metadataKey: String? = null,
) {
    val events = CoreEvents()
    val gate = CoreGate()
    val missingMetadataKey: Boolean get() = metadataKey.isNullOrBlank()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _state = MutableStateFlow<CoreHostState>(CoreHostState.Opening)
    val state: StateFlow<CoreHostState> = _state.asStateFlow()

    @Volatile
    private var openDeferred: CompletableDeferred<CoreServices?> = CompletableDeferred()
    @Volatile
    private var isShutdown = false

    init {
        openInternal()
    }

    private fun openInternal() {
        if (isShutdown) return
        _state.value = CoreHostState.Opening
        gate.reset()
        val deferred = CompletableDeferred<CoreServices?>()
        openDeferred = deferred

        scope.launch {
            try {
                File(config.databasePath).parentFile?.mkdirs()
                File(config.cacheDir).mkdirs()
                val core = FfiCore.open(
                    config = config,
                    secretStore = secretStore,
                    localRoots = localRoots,
                    listener = events,
                )
                runCatching { core.setMetadataKey(metadataKey?.takeIf { it.isNotBlank() }) }
                val services = CoreServices(
                    core = core,
                    sources = core.sources(),
                    library = core.library(),
                )
                if (isShutdown) {
                    runCatching { core.shutdown() }
                    deferred.complete(null)
                    gate.setLibrary(null)
                    return@launch
                }
                _state.value = CoreHostState.Ready(services)
                gate.setLibrary(services.library)
                deferred.complete(services)
            } catch (e: UnsatisfiedLinkError) {
                _state.value = CoreHostState.Failed(CoreOpenFailure.NativeLibraryMissing, e.message.orEmpty())
                gate.setLibrary(null)
                deferred.complete(null)
            } catch (e: FfiCoreException.Storage) {
                _state.value = CoreHostState.Failed(CoreOpenFailure.Storage, e.message.orEmpty())
                gate.setLibrary(null)
                deferred.complete(null)
            } catch (e: FfiCoreException.Closed) {
                _state.value = CoreHostState.Failed(CoreOpenFailure.Closed, e.message.orEmpty())
                gate.setLibrary(null)
                deferred.complete(null)
            } catch (e: Throwable) {
                _state.value = CoreHostState.Failed(CoreOpenFailure.Other, e.message.orEmpty())
                gate.setLibrary(null)
                deferred.complete(null)
            }
        }
    }

    fun retry() {
        if (isShutdown) return
        if (_state.value is CoreHostState.Failed) {
            openInternal()
        }
    }

    suspend fun services(): CoreServices? = openDeferred.await()

    fun currentServices(): CoreServices? = (_state.value as? CoreHostState.Ready)?.services

    fun setForeground(foreground: Boolean) {
        currentServices()?.core?.let { runCatching { it.setForeground(foreground) } }
    }

    fun setNetworkMetered(metered: Boolean) {
        currentServices()?.core?.let { runCatching { it.setNetworkMetered(metered) } }
    }

    fun onNetworkChanged() {
        currentServices()?.core?.let { runCatching { it.onNetworkChanged() } }
    }

    fun shutdownNow() {
        if (isShutdown) return
        isShutdown = true
        val current = currentServices()
        gate.setLibrary(null)
        events.finish()
        if (current != null) {
            runCatching { current.core.shutdown() }
        }
        openDeferred.complete(null)
    }

    companion object {
        fun defaultConfig(context: Context): FfiCoreConfig {
            val appCtx = context.applicationContext
            val dataDir = File(appCtx.filesDir, "velox").apply { mkdirs() }
            val cacheDir = File(appCtx.cacheDir, "velox").apply { mkdirs() }
            return FfiCoreConfig(
                databasePath = File(dataDir, "velox.db").absolutePath,
                cacheDir = cacheDir.absolutePath,
                language = defaultLanguageTag(),
            )
        }

        fun defaultLocalRoots(context: Context): LocalRootRegistry {
            val appCtx = context.applicationContext
            val appMedia = appCtx.getExternalFilesDir(Environment.DIRECTORY_MOVIES)
                ?: File(appCtx.filesDir, "media")
            val foldersJson = File(File(appCtx.filesDir, "velox"), "folders.json")
            return LocalRootRegistry(appDocumentsDir = appMedia, storageFile = foldersJson)
        }

        fun defaultLanguageTag(locale: Locale = Locale.getDefault()): String {
            val lang = locale.language.lowercase(Locale.ROOT)
            val script = locale.script.lowercase(Locale.ROOT)
            val country = locale.country.uppercase(Locale.ROOT)
            return when {
                lang == "zh" && (script == "hant" || country in setOf("TW", "HK", "MO")) -> "zh-TW"
                lang == "zh" -> "zh-CN"
                lang == "en" -> "en-US"
                else -> if (country.isNotEmpty()) "$lang-$country" else lang
            }
        }
    }
}
