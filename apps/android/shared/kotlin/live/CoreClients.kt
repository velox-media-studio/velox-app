package io.github.veloxmediastudio.velox.live

import io.github.veloxmediastudio.velox.core.CoreHost
import io.github.veloxmediastudio.velox.data.LibraryClient
import io.github.veloxmediastudio.velox.data.model.Artwork
import io.github.veloxmediastudio.velox.data.model.ConnectionUpdate
import io.github.veloxmediastudio.velox.data.model.ContinueItem
import io.github.veloxmediastudio.velox.data.model.DatabaseTable
import io.github.veloxmediastudio.velox.data.model.DatabaseUsage
import io.github.veloxmediastudio.velox.data.model.DraftConnection
import io.github.veloxmediastudio.velox.data.model.DraftInfo
import io.github.veloxmediastudio.velox.data.model.FileDetail
import io.github.veloxmediastudio.velox.data.model.FolderKind
import io.github.veloxmediastudio.velox.data.model.FolderOrder
import io.github.veloxmediastudio.velox.data.model.FolderSelection
import io.github.veloxmediastudio.velox.data.model.FolderSnapshot
import io.github.veloxmediastudio.velox.data.model.FolderSuggestions
import io.github.veloxmediastudio.velox.data.model.FolderSummary
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.LibraryEntry
import io.github.veloxmediastudio.velox.data.model.LibraryEntryType
import io.github.veloxmediastudio.velox.data.model.LibraryFolderRule
import io.github.veloxmediastudio.velox.data.model.LibraryOverview
import io.github.veloxmediastudio.velox.data.model.LibraryUpdate
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.PinnedFolder
import io.github.veloxmediastudio.velox.data.model.ScanPhase
import io.github.veloxmediastudio.velox.data.model.ScanProgress
import io.github.veloxmediastudio.velox.data.model.ScanState
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SearchMedia
import io.github.veloxmediastudio.velox.data.model.SearchQuery
import io.github.veloxmediastudio.velox.data.model.SearchResults
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.data.model.SourceDraft
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceSetupClient
import io.github.veloxmediastudio.velox.data.model.SourceState
import io.github.veloxmediastudio.velox.data.model.SourceStatus
import io.github.veloxmediastudio.velox.data.model.SourcesClient
import io.github.veloxmediastudio.velox.data.model.StorageClient
import io.github.veloxmediastudio.velox.data.model.StorageItem
import io.github.veloxmediastudio.velox.data.model.StorageKind
import io.github.veloxmediastudio.velox.data.model.StorageUsage
import io.github.veloxmediastudio.velox.data.model.WallPage
import io.github.veloxmediastudio.velox.data.model.WallQuery
import io.github.veloxmediastudio.velox.data.model.WallSection
import io.github.veloxmediastudio.velox.data.model.WatchedChange
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.velox_ffi.FfiCancel
import uniffi.velox_ffi.FfiDraftConnection
import uniffi.velox_ffi.FfiFolderCursor
import uniffi.velox_ffi.FfiLibraryQuery
import uniffi.velox_ffi.FfiSummaryCursor
import uniffi.velox_ffi.FfiWatchedChange
import java.util.TimeZone
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** Runs an FFI operation that accepts an FfiCancel token, forwarding coroutine cancellation. */
private suspend inline fun <T> cancellableFfi(crossinline block: suspend (FfiCancel) -> T): T {
    val cancel = FfiCancel()
    return try {
        coreCall { block(cancel) }
    } catch (e: CancellationException) {
        runCatching { cancel.cancel() }
        throw e
    } finally {
        runCatching { cancel.close() }
    }
}

private fun folderCursorFlow(createCursor: suspend () -> FfiFolderCursor): Flow<FolderSnapshot> = flow {
    val cursor = coreCall { createCursor() }
    try {
        while (true) {
            val next = coreCall { cursor.next() } ?: break
            emit(next.toModel())
        }
    } catch (e: CancellationException) {
        runCatching { cursor.cancel() }
        throw e
    } finally {
        runCatching { cursor.close() }
    }
}

private fun summaryCursorFlow(createCursor: suspend () -> FfiSummaryCursor): Flow<FolderSummary> = flow {
    val cursor = coreCall { createCursor() }
    try {
        while (true) {
            val next = coreCall { cursor.next() } ?: break
            emit(next.toModel())
        }
    } catch (e: CancellationException) {
        runCatching { cursor.cancel() }
        throw e
    } finally {
        runCatching { cursor.close() }
    }
}

class CoreLibraryClient(private val host: CoreHost) : LibraryClient {
    override suspend fun libraryEntries(): List<LibraryEntry> = coreCall {
        val services = host.openServices()
        val page = services.library.getLibraryPage(
            FfiLibraryQuery(
                filter = WallQuery().toFfiFilter(),
                sort = WallQuery().sort.toFfi(),
                direction = WallQuery().direction.toFfi(),
                limit = 100u,
                offset = 0u,
            ),
        )
        page.items.map { item ->
            LibraryEntry(
                id = item.id.toLong(),
                type = if (item.mediaType.toModel() == MediaType.Movie) LibraryEntryType.Movie else LibraryEntryType.Show,
                title = item.title,
                artwork = Artwork(posterKey = item.poster.toImageRef()?.toKey()),
            )
        }
    }

    override suspend fun movieDetail(id: Long): MovieDetail = coreCall {
        val services = host.openServices()
        val ffi = services.library.getMovieDetail(id.toULong())
        val unprobed = ffi.versions.filter { it.file.metadata.durationMs == null }.map { it.file.id }
        if (unprobed.isNotEmpty()) {
            runCatching { services.core.readMediaInfo(unprobed) }
        }
        ffi.toModel()
    }

    override suspend fun showDetail(id: Long): ShowDetail = coreCall {
        val services = host.openServices()
        val ffi = services.library.getShowDetail(id.toULong())
        val unprobed = ffi.seasons.flatMap { it.episodes }
            .filter { it.durationMs == null && it.fileId != null }
            .mapNotNull { it.fileId }
        if (unprobed.isNotEmpty()) {
            runCatching { services.core.readMediaInfo(unprobed) }
        }
        ffi.toModel()
    }

    override suspend fun setMovieWatched(id: Long, watched: Boolean): MovieDetail = coreCall {
        val services = host.openServices()
        services.library.markMovieWatched(id.toULong(), watched)
        services.library.getMovieDetail(id.toULong()).toModel()
    }

    override suspend fun setShowWatched(id: Long, watched: Boolean): ShowDetail = coreCall {
        val services = host.openServices()
        services.library.markShowWatched(id.toULong(), watched)
        services.library.getShowDetail(id.toULong()).toModel()
    }

    override suspend fun fileDetail(fileId: Long): FileDetail? = coreCall {
        val services = host.openServices()
        services.library.getFileDetail(fileId.toULong()).toModel()
    }
}

class CoreLibraryBrowseClient(private val host: CoreHost) : LibraryBrowseClient {
    override suspend fun overview(): LibraryOverview = coreCall {
        val services = host.openServices()
        val ffiOverview = services.library.getLibraryOverview()
        val activeScan = computeFirstScanProgress(services.core.scanStates().map { it.toModel() }, services.sources.list().map { it.toModel() })
        ffiOverview.toModel(scan = activeScan)
    }

    override suspend fun page(query: WallQuery, offset: Int, limit: Int): WallPage = coreCall {
        val services = host.openServices()
        val ffiPage = services.library.getLibraryPage(
            FfiLibraryQuery(
                filter = query.toFfiFilter(),
                sort = query.sort.toFfi(),
                direction = query.direction.toFfi(),
                limit = limit.coerceAtLeast(1).toUInt(),
                offset = offset.coerceAtLeast(0).toUInt(),
                posterBadges = query.posterBadges,
            ),
        )
        ffiPage.toModel()
    }

    override suspend fun sections(query: WallQuery): List<WallSection> = coreCall {
        val services = host.openServices()
        val utcOffsetMinutes = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60_000
        val ffiSections = services.library.getLibrarySections(
            filter = query.toFfiFilter(),
            sort = query.sort.toFfi(),
            direction = query.direction.toFfi(),
            utcOffsetMinutes = utcOffsetMinutes,
        )
        ffiSections.sections.map { it.toModel() }
    }

    override suspend fun continueWatching(limit: Int): List<ContinueItem> = coreCall {
        val services = host.openServices()
        services.library.getContinueWatching(limit.coerceAtLeast(1).toUInt()).map { it.toModel() }
    }

    override fun updates(): Flow<LibraryUpdate> = merge(
        host.events.libraryChanges().map { LibraryUpdate.Changed(it.toLong()) },
        host.events.sourceChanges().map { LibraryUpdate.Sources },
        host.events.scanChanges().map { state ->
            val services = host.currentServices()
            val sources = runCatching { services?.sources?.list()?.map { it.toModel() } }.getOrNull().orEmpty()
            val progress = computeFirstScanProgress(listOf(state.toModel()), sources)
            LibraryUpdate.Scan(progress)
        },
    )

    override suspend fun retryOffline() {
        val services = host.currentServices() ?: return
        val offline = runCatching { services.sources.list() }.getOrNull()
            .orEmpty()
            .filter { it.state.toModel() is SourceState.Offline }
            .take(4)
        coroutineScope {
            offline.map { src ->
                async {
                    withTimeoutOrNull(10_000L) {
                        runCatching {
                            cancellableFfi { cancel -> services.sources.reconnect(src.id, cancel) }
                        }
                    }
                }
            }.awaitAll()
        }
    }

    private fun computeFirstScanProgress(scans: List<ScanState>, sources: List<SourceItem>): ScanProgress? {
        val active = scans.firstOrNull { !it.phase.isFinal } ?: return null
        val source = sources.firstOrNull { it.id == active.sourceId }
        // Only treat as first scan if no source has completed a scan yet.
        val anyCompleted = sources.any { it.lastScanAtEpochSec != null }
        if (anyCompleted) return null
        val name = source?.name ?: ""
        return when (val p = active.phase) {
            is ScanPhase.Queued, is ScanPhase.Listing ->
                ScanProgress(sourceName = name, recognized = 0, scannedFiles = 0, totalFiles = null)
            is ScanPhase.Identifying ->
                ScanProgress(
                    sourceName = name,
                    recognized = p.recognized.toInt(),
                    scannedFiles = p.filesDone.toInt(),
                    totalFiles = if (p.listingDone) p.filesTotal.toInt() else null,
                )
            else -> null
        }
    }
}

class CoreSourcesClient(private val host: CoreHost) : SourcesClient {
    private val undoCache = ConcurrentHashMap<String, FfiWatchedChange>()

    override suspend fun listSources(): List<SourceItem> = coreCall {
        host.openServices().sources.list().map { it.toModel() }
    }

    override suspend fun listPinnedFolders(): List<PinnedFolder> = coreCall {
        val services = host.openServices()
        val sourcesById = services.sources.list().associateBy { it.id.toLong() }
        services.library.listPinnedFolders().map { pin ->
            val src = sourcesById[pin.sourceId.toLong()]
            val name = pin.path.substringAfterLast('/').ifEmpty { src?.name ?: "" }
            PinnedFolder(
                sourceId = pin.sourceId.toLong(),
                sourceName = src?.name ?: "",
                path = pin.path,
                name = name,
                available = src?.state?.toModel() !is SourceState.Offline,
            )
        }
    }

    override fun openFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> =
        folderCursorFlow {
            host.openServices().sources.openFolder(sourceId.toULong(), path, order.toFfi(), showAll)
        }

    override fun summarize(sourceId: Long, paths: List<String>): Flow<FolderSummary> =
        summaryCursorFlow {
            host.openServices().sources.summarize(sourceId.toULong(), paths)
        }

    override suspend fun check(sourceId: Long): SourceStatus =
        cancellableFfi { cancel -> host.openServices().sources.check(sourceId.toULong(), cancel).toModel() }

    override suspend fun reconnect(sourceId: Long): SourceStatus =
        cancellableFfi { cancel -> host.openServices().sources.reconnect(sourceId.toULong(), cancel).toModel() }

    override suspend fun rename(sourceId: Long, name: String) = coreCall {
        host.openServices().sources.rename(sourceId.toULong(), name)
    }

    override suspend fun updateConnection(sourceId: Long, update: ConnectionUpdate) =
        cancellableFfi { cancel ->
            host.openServices().sources.updateConnection(sourceId.toULong(), update.toFfi(), cancel)
        }

    override suspend fun trustCertificate(sourceId: Long, sha256: String) = coreCall {
        host.openServices().sources.trustCertificate(sourceId.toULong(), sha256)
    }

    override suspend fun setCheckOnOpen(sourceId: Long, checkOnOpen: Boolean) = coreCall {
        host.openServices().sources.setCheckOnOpen(sourceId.toULong(), checkOnOpen)
    }

    override suspend fun remove(sourceId: Long) = coreCall {
        val services = host.openServices()
        val existing = services.sources.list().firstOrNull { it.id.toLong() == sourceId }
        services.core.cancelScan(sourceId.toULong())
        services.sources.remove(sourceId.toULong())
        if (existing != null && existing.kind.toModel() == SourceKind.Local) {
            host.localRoots.remove(existing.displayAddress)
        }
    }

    override suspend fun startScan(sourceId: Long, path: String?) = coreCall {
        host.openServices().core.startScan(sourceId.toULong(), path)
    }

    override suspend fun cancelScan(sourceId: Long) = coreCall {
        host.openServices().core.cancelScan(sourceId.toULong())
    }

    override fun scanStates(): List<ScanState> =
        host.currentServices()?.core?.scanStates()?.map { it.toModel() }.orEmpty()

    override suspend fun pinFolder(sourceId: Long, path: String) = coreCall {
        host.openServices().library.pinFolder(sourceId.toULong(), path)
    }

    override suspend fun unpinFolder(sourceId: Long, path: String) = coreCall {
        host.openServices().library.unpinFolder(sourceId.toULong(), path)
        Unit
    }

    override suspend fun listLibraryFolders(sourceId: Long): List<LibraryFolderRule> = coreCall {
        host.openServices().library.listLibraryFolders(sourceId.toULong()).map { it.toModel() }
    }

    override suspend fun setLibraryFolders(sourceId: Long, rules: List<LibraryFolderRule>) = coreCall {
        val services = host.openServices()
        services.library.setLibraryFolders(sourceId.toULong(), rules.map { it.toFfi() })
        if (rules.any { it.included }) {
            runCatching { services.core.startScan(sourceId.toULong(), null) }
        }
    }

    override suspend fun setFolderInLibrary(sourceId: Long, path: String, included: Boolean, kind: FolderKind) = coreCall {
        val services = host.openServices()
        services.library.setFolderInLibrary(sourceId.toULong(), path, included, kind.toFfi())
        if (included) {
            runCatching { services.core.startScan(sourceId.toULong(), path.ifEmpty { null }) }
        }
    }

    override suspend fun markFilesWatched(sourceId: Long, paths: List<String>, watched: Boolean): WatchedChange? = coreCall {
        val ffiChange = host.openServices().library.markFilesWatched(sourceId.toULong(), paths, watched)
        if (ffiChange.previous.isEmpty()) return@coreCall null
        val id = UUID.randomUUID().toString()
        undoCache[id] = ffiChange
        WatchedChange(opaqueId = id, affectedCount = ffiChange.previous.size)
    }

    override suspend fun undoWatchedChange(change: WatchedChange) = coreCall {
        val ffiChange = undoCache.remove(change.opaqueId) ?: return@coreCall
        host.openServices().library.undoWatchedChange(ffiChange)
    }

    override suspend fun fileDetail(fileId: Long): FileDetail? = coreCall {
        host.openServices().library.getFileDetail(fileId.toULong()).toModel()
    }

    override fun sourceChanges(): Flow<SourceStatus> = host.events.sourceChanges().map { it.toModel() }
    override fun scanChanges(): Flow<ScanState> = host.events.scanChanges().map { it.toModel() }
    override fun libraryChanges(): Flow<Long> = host.events.libraryChanges().map { it.toLong() }
}

private class CoreDraftConnection(
    private val ffi: FfiDraftConnection,
    private val kind: SourceKind,
) : DraftConnection {
    override val info: DraftInfo = ffi.info().toModel(kind)

    override fun openFolder(path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> =
        folderCursorFlow { ffi.openFolder(path, order.toFfi(), showAll) }

    override fun summarize(paths: List<String>): Flow<FolderSummary> =
        summaryCursorFlow { ffi.summarize(paths) }

    override suspend fun suggestFolders(): FolderSuggestions =
        cancellableFfi { cancel -> ffi.suggestFolders(cancel).toModel() }

    override suspend fun save(name: String, checkOnOpen: Boolean, selections: List<FolderSelection>): SourceItem = coreCall {
        ffi.save(name, checkOnOpen, selections.map { it.toFfi() }).toModel()
    }
}

class CoreSetupClient(private val host: CoreHost) : SourceSetupClient {
    override suspend fun connect(draft: SourceDraft): DraftConnection {
        val attempt = coreCall { host.openServices().sources.startConnect(draft.toFfi()) }
        return try {
            val conn = coreCall { attempt.result() }
            CoreDraftConnection(conn, draft.kind)
        } catch (e: CancellationException) {
            runCatching { attempt.cancel() }
            throw e
        } finally {
            runCatching { attempt.close() }
        }
    }

    override suspend fun suggestFolders(sourceId: Long): FolderSuggestions =
        cancellableFfi { cancel -> host.openServices().sources.suggestFolders(sourceId.toULong(), cancel).toModel() }

    override fun openSavedFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> =
        folderCursorFlow { host.openServices().sources.openFolder(sourceId.toULong(), path, order.toFfi(), showAll) }

    override fun summarizeSaved(sourceId: Long, paths: List<String>): Flow<FolderSummary> =
        summaryCursorFlow { host.openServices().sources.summarize(sourceId.toULong(), paths) }
}

class CoreSearchClient(private val host: CoreHost) : SearchClient {
    override suspend fun search(query: SearchQuery): SearchResults = coreCall {
        val services = host.openServices()
        val ticket = services.library.beginSearch()
        try {
            services.library.search(
                ticket = ticket,
                text = query.text,
                scope = query.scope?.toFfi(),
                limit = query.limit.coerceAtLeast(1).toUInt(),
            ).toModel()
        } finally {
            runCatching { ticket.close() }
        }
    }

    override suspend fun personWorks(id: Long): List<SearchMedia> = coreCall {
        host.openServices().library.personWorks(id.toULong()).map { it.toModel() }
    }
}

class CoreImageCacheClient(private val host: CoreHost) : ImageCacheClient {
    override suspend fun size(): Long = coreCall {
        host.openServices().core.imageCacheSize().toLong()
    }

    override suspend fun clear() = coreCall {
        host.openServices().core.clearImageCache()
    }
}

class CorePreviewCacheClient(private val cacheDir: String) : io.github.veloxmediastudio.velox.data.model.PreviewCacheClient {
    override suspend fun size(): Long = coreCall {
        uniffi.velox_ffi.previewCacheSize(cacheDir).toLong()
    }

    override suspend fun clear() = coreCall {
        uniffi.velox_ffi.clearPreviewCache(cacheDir)
    }
}

/** Every folder this app owns, measured by the core. Needs no open core. */
class CoreStorageClient(
    private val context: android.content.Context,
    private val playerCacheDir: String,
) : StorageClient {
    override suspend fun usage(): StorageUsage =
        withContext(Dispatchers.IO) {
            val app = context.applicationContext
            val config = CoreHost.defaultConfig(app)
            val info = app.applicationInfo
            val usage = uniffi.velox_ffi.storageUsage(
                uniffi.velox_ffi.FfiStoragePlaces(
                    databasePath = config.databasePath,
                    coreCacheDir = config.cacheDir,
                    playerCacheDir = playerCacheDir,
                    appPaths = listOfNotNull(info.sourceDir, info.nativeLibraryDir) +
                        info.splitSourceDirs.orEmpty().toList(),
                    // The folder offered as the "on this device" source.
                    documentsDir = app.getExternalFilesDir(android.os.Environment.DIRECTORY_MOVIES)?.absolutePath,
                    dataDirs = listOfNotNull(
                        app.dataDir.absolutePath,
                        app.getExternalFilesDir(null)?.parentFile?.absolutePath,
                        app.externalCacheDir?.absolutePath,
                    ),
                ),
            )
            usage.toModel()
        }
}

internal fun uniffi.velox_ffi.FfiStorageUsage.toModel() = StorageUsage(
    items = items.map {
        StorageItem(
            kind = when (it.kind) {
                uniffi.velox_ffi.FfiStorageKind.APP -> StorageKind.App
                uniffi.velox_ffi.FfiStorageKind.DATABASE -> StorageKind.Database
                uniffi.velox_ffi.FfiStorageKind.IMAGES -> StorageKind.Images
                uniffi.velox_ffi.FfiStorageKind.FOLDER_LISTINGS -> StorageKind.FolderListings
                uniffi.velox_ffi.FfiStorageKind.PREVIEWS -> StorageKind.Previews
                uniffi.velox_ffi.FfiStorageKind.SUBTITLES -> StorageKind.Subtitles
                uniffi.velox_ffi.FfiStorageKind.DOCUMENTS -> StorageKind.Documents
                uniffi.velox_ffi.FfiStorageKind.OTHER -> StorageKind.Other
            },
            bytes = it.bytes.toLong(),
            files = it.files.toLong(),
        )
    },
    totalBytes = totalBytes.toLong(),
    database = DatabaseUsage(
        fileBytes = database.fileBytes.toLong(),
        walBytes = database.walBytes.toLong(),
        otherBytes = database.otherBytes.toLong(),
        freeBytes = database.freeBytes.toLong(),
        tables = database.tables.map { DatabaseTable(it.name, it.bytes.toLong()) },
        unreadable = database.unreadable,
    ),
)
