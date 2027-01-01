package io.github.veloxmediastudio.velox.data.model

import androidx.compose.runtime.Immutable
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow

enum class SourceKind { Local, Smb, Webdav, Jellyfin, Emby, Plex }

@Immutable
data class Certificate(
    val sha256: String,
    val subject: String,
    val notBefore: String,
    val notAfter: String,
)

@Immutable
sealed interface SourceState {
    data object Unknown : SourceState
    data object Connecting : SourceState
    data object Online : SourceState
    data object Offline : SourceState
    data object WrongPassword : SourceState
    data class CertificateUntrusted(val certificate: Certificate) : SourceState
    data class CertificateChanged(val expected: List<String>, val presented: Certificate) : SourceState
    data object KeychainUnavailable : SourceState
    data object NotFound : SourceState
}

enum class ScanStatus { Completed, Interrupted, Failed }

@Immutable
data class SourceItem(
    val id: Long,
    val kind: SourceKind,
    val name: String,
    val displayAddress: String,
    val username: String? = null,
    val state: SourceState = SourceState.Unknown,
    val lastConnectedAtEpochSec: Long? = null,
    val lastScanAtEpochSec: Long? = null,
    val lastScanResult: ScanStatus? = null,
    val libraryItemCount: Long = 0L,
    val checkOnOpen: Boolean = false,
)

@Immutable
data class SourceStatus(
    val sourceId: Long,
    val state: SourceState,
    val lastConnectedAtEpochSec: Long? = null,
)

@Immutable
data class FolderRef(
    val sourceId: Long,
    val path: String = "",
) {
    val isRoot: Boolean get() = path.isEmpty()
    val components: List<String> get() = if (path.isEmpty()) emptyList() else path.split('/').filter { it.isNotEmpty() }
    val name: String get() = components.lastOrNull() ?: ""
    val parent: FolderRef?
        get() = if (isRoot) null else FolderRef(sourceId, components.dropLast(1).joinToString("/"))

    fun appending(childName: String): FolderRef =
        FolderRef(sourceId, if (isRoot) childName else "$path/$childName")
}

enum class FolderSortField { Name, Modified, Size, Duration }

@Immutable
data class FolderOrder(
    val field: FolderSortField = FolderSortField.Name,
    val descending: Boolean = false,
)

enum class FileCategory { Video, Photo, Subtitle, Other }

enum class FolderKind { Auto, Movie, Show }

@Immutable
data class PlayState(
    val fileId: Long,
    val positionMs: Long,
    val durationMs: Long,
    val watched: Boolean,
    val lastPlayedAtEpochSec: Long? = null,
    val updatedAtEpochSec: Long = 0L,
) {
    val ratio: Float get() = if (durationMs <= 0L) 0f else (positionMs.toFloat() / durationMs).coerceIn(0f, 1f)
    val inProgress: Boolean get() = !watched && positionMs >= 60_000L && ratio < 0.9f
}

@Immutable
data class FolderEntry(
    val name: String,
    val path: String,
    val isFolder: Boolean,
    val category: FileCategory? = null,
    val sizeBytes: Long? = null,
    val modifiedAtEpochSec: Long? = null,
    val hidden: Boolean = false,
    val inLibrary: Boolean? = null,
    val folderKind: FolderKind? = null,
    val pinned: Boolean = false,
    val fileId: Long? = null,
    val title: String? = null,
    val movieId: Long? = null,
    val episodeId: Long? = null,
    val progress: PlayState? = null,
    val watched: Boolean = false,
    val durationMs: Long? = null,
    val thumbnail: ImageRef? = null,
    val badges: List<QualityBadge> = emptyList(),
)

enum class RefreshProblem {
    WrongPassword,
    CertificateUntrusted,
    CertificateChanged,
    Offline,
    TemporarilyUnavailable,
    PermissionDenied,
    NotFound,
    Other,
}

@Immutable
data class FolderSnapshot(
    val path: String,
    val entries: List<FolderEntry>,
    val complete: Boolean,
    val hiddenOtherCount: Long = 0L,
    val readAtEpochSec: Long = 0L,
    val readElapsedMs: Long = 0L,
    val stale: Boolean = false,
    val truncated: Boolean = false,
    val refreshProblem: RefreshProblem? = null,
)

@Immutable
data class FolderSummary(
    val path: String,
    val folderCount: Long = 0L,
    val videoCount: Long = 0L,
    val photoCount: Long = 0L,
    val subtitleCount: Long = 0L,
    val otherCount: Long = 0L,
    val locked: Boolean = false,
    val lockedAccount: String? = null,
    val over2000: Boolean = false,
    val unreadable: Boolean = false,
)

enum class MetadataStatus { Ok, Offline, NotConfigured, KeyRejected }

enum class ScanFailure {
    Offline,
    WrongPassword,
    Certificate,
    KeychainUnavailable,
    NotFound,
    SourceRemoved,
    Storage,
    Other,
}

@Immutable
sealed interface ScanPhase {
    data object Queued : ScanPhase
    data object Listing : ScanPhase
    data class Identifying(
        val recognized: Long,
        val filesDone: Long,
        val filesTotal: Long,
        val listingDone: Boolean,
    ) : ScanPhase
    data class Completed(
        val added: Long,
        val unmatched: Long,
        val metadata: MetadataStatus,
    ) : ScanPhase
    data class Failed(val reason: ScanFailure) : ScanPhase
    data object Cancelled : ScanPhase

    val isFinal: Boolean
        get() = this is Completed || this is Failed || this is Cancelled
}

@Immutable
data class ScanState(
    val sourceId: Long,
    val path: String? = null,
    val phase: ScanPhase,
)

enum class AddressProblem {
    Empty,
    InvalidSyntax,
    InvalidScheme,
    MissingHost,
    InvalidPort,
    InvalidPath,
    UnsupportedKind,
    InvalidCredentials,
}

sealed class SourceError(message: String? = null) : Exception(message) {
    data object Offline : SourceError("offline")
    data object TemporarilyUnavailable : SourceError("temporarilyUnavailable")
    data object WrongPassword : SourceError("wrongPassword")
    data class PermissionDenied(val account: String? = null) : SourceError("permissionDenied")
    data object NotFound : SourceError("notFound")
    data class CertificateUntrusted(val certificate: Certificate) : SourceError("certificateUntrusted")
    data class CertificateChanged(val expected: List<String>, val presented: Certificate) : SourceError("certificateChanged")
    data object ShareListingDenied : SourceError("shareListingDenied")
    data object NotAServer : SourceError("notAServer")
    data object Unsupported : SourceError("unsupported")
    data object KeychainLocked : SourceError("keychainLocked")
    data object KeychainUnavailable : SourceError("keychainUnavailable")
    data class InvalidAddress(val problem: AddressProblem) : SourceError("invalidAddress:$problem")
    data class AlreadyExists(val sourceId: Long) : SourceError("alreadyExists:$sourceId")
    data object SourceRemoved : SourceError("sourceRemoved")
    data object Cancelled : SourceError("cancelled")
    data object Storage : SourceError("storage")
    data object Closed : SourceError("closed")
    data object Other : SourceError("other")
}

@Immutable
data class PinnedFolder(
    val sourceId: Long,
    val sourceName: String,
    val path: String,
    val name: String,
    val available: Boolean = true,
) {
    val ref: FolderRef get() = FolderRef(sourceId, path)
}

data class LibraryFolderRule(
    val path: String,
    val included: Boolean,
    val kind: FolderKind = FolderKind.Auto,
)

data class FolderSelection(
    val path: String,
    val kind: FolderKind = FolderKind.Auto,
)

data class WatchedChange(
    val opaqueId: String,
    val affectedCount: Int,
)

data class SourceDraft(
    val kind: SourceKind,
    val address: String,
    val username: String? = null,
    val password: String? = null,
    val domain: String? = null,
    val trustedCertificate: String? = null,
)

data class DraftInfo(
    val kind: SourceKind,
    val suggestedName: String,
    val displayAddress: String,
)

data class ConnectionUpdate(
    val address: String,
    val username: String? = null,
    val password: String? = null,
    val keepPassword: Boolean = false,
    val domain: String? = null,
    val trustedCertificate: String? = null,
)

data class SuggestedFolder(
    val path: String,
    val name: String,
    val videoCount: Long = 0L,
    val over2000: Boolean = false,
    val locked: Boolean = false,
    val kind: FolderKind = FolderKind.Auto,
)

data class FolderSuggestions(
    val folders: List<SuggestedFolder>,
    val complete: Boolean = true,
)

interface DraftConnection {
    val info: DraftInfo
    fun openFolder(path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot>
    fun summarize(paths: List<String>): Flow<FolderSummary>
    suspend fun suggestFolders(): FolderSuggestions
    suspend fun save(name: String, checkOnOpen: Boolean, selections: List<FolderSelection>): SourceItem
}

interface SourcesClient {
    suspend fun listSources(): List<SourceItem>
    suspend fun listPinnedFolders(): List<PinnedFolder>
    fun openFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot>
    fun summarize(sourceId: Long, paths: List<String>): Flow<FolderSummary>
    suspend fun check(sourceId: Long): SourceStatus
    suspend fun reconnect(sourceId: Long): SourceStatus
    suspend fun rename(sourceId: Long, name: String)
    suspend fun updateConnection(sourceId: Long, update: ConnectionUpdate)
    suspend fun trustCertificate(sourceId: Long, sha256: String)
    suspend fun setCheckOnOpen(sourceId: Long, checkOnOpen: Boolean)
    suspend fun remove(sourceId: Long)
    suspend fun startScan(sourceId: Long, path: String? = null)
    suspend fun cancelScan(sourceId: Long)
    fun scanStates(): List<ScanState>
    suspend fun pinFolder(sourceId: Long, path: String)
    suspend fun unpinFolder(sourceId: Long, path: String)
    suspend fun listLibraryFolders(sourceId: Long): List<LibraryFolderRule>
    suspend fun setLibraryFolders(sourceId: Long, rules: List<LibraryFolderRule>)
    suspend fun setFolderInLibrary(sourceId: Long, path: String, included: Boolean, kind: FolderKind = FolderKind.Auto)
    suspend fun markFilesWatched(sourceId: Long, paths: List<String>, watched: Boolean): WatchedChange?
    suspend fun undoWatchedChange(change: WatchedChange)
    suspend fun fileDetail(fileId: Long): FileDetail?
    fun sourceChanges(): Flow<SourceStatus>
    fun scanChanges(): Flow<ScanState>
    fun libraryChanges(): Flow<Long>
}

interface SourceSetupClient {
    suspend fun connect(draft: SourceDraft): DraftConnection
    suspend fun suggestFolders(sourceId: Long): FolderSuggestions
    fun openSavedFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot>
    fun summarizeSaved(sourceId: Long, paths: List<String>): Flow<FolderSummary>
}

object EmptySourcesClient : SourcesClient {
    override suspend fun listSources(): List<SourceItem> = emptyList()
    override suspend fun listPinnedFolders(): List<PinnedFolder> = emptyList()
    override fun openFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> = emptyFlow()
    override fun summarize(sourceId: Long, paths: List<String>): Flow<FolderSummary> = emptyFlow()
    override suspend fun check(sourceId: Long): SourceStatus = SourceStatus(sourceId, SourceState.Offline)
    override suspend fun reconnect(sourceId: Long): SourceStatus = SourceStatus(sourceId, SourceState.Offline)
    override suspend fun rename(sourceId: Long, name: String) {}
    override suspend fun updateConnection(sourceId: Long, update: ConnectionUpdate) {}
    override suspend fun trustCertificate(sourceId: Long, sha256: String) {}
    override suspend fun setCheckOnOpen(sourceId: Long, checkOnOpen: Boolean) {}
    override suspend fun remove(sourceId: Long) {}
    override suspend fun startScan(sourceId: Long, path: String?) {}
    override suspend fun cancelScan(sourceId: Long) {}
    override fun scanStates(): List<ScanState> = emptyList()
    override suspend fun pinFolder(sourceId: Long, path: String) {}
    override suspend fun unpinFolder(sourceId: Long, path: String) {}
    override suspend fun listLibraryFolders(sourceId: Long): List<LibraryFolderRule> = emptyList()
    override suspend fun setLibraryFolders(sourceId: Long, rules: List<LibraryFolderRule>) {}
    override suspend fun setFolderInLibrary(sourceId: Long, path: String, included: Boolean, kind: FolderKind) {}
    override suspend fun markFilesWatched(sourceId: Long, paths: List<String>, watched: Boolean): WatchedChange? = null
    override suspend fun undoWatchedChange(change: WatchedChange) {}
    override suspend fun fileDetail(fileId: Long): FileDetail? = null
    override fun sourceChanges(): Flow<SourceStatus> = emptyFlow()
    override fun scanChanges(): Flow<ScanState> = emptyFlow()
    override fun libraryChanges(): Flow<Long> = emptyFlow()
}

object EmptySourceSetupClient : SourceSetupClient {
    override suspend fun connect(draft: SourceDraft): DraftConnection = throw SourceError.Closed
    override suspend fun suggestFolders(sourceId: Long): FolderSuggestions = FolderSuggestions(emptyList())
    override fun openSavedFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> = emptyFlow()
    override fun summarizeSaved(sourceId: Long, paths: List<String>): Flow<FolderSummary> = emptyFlow()
}
