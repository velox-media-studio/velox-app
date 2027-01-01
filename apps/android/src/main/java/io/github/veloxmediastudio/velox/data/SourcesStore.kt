package io.github.veloxmediastudio.velox.data

import androidx.compose.runtime.Immutable
import io.github.veloxmediastudio.velox.core.NearbyDiscoveryClient
import io.github.veloxmediastudio.velox.data.model.Certificate
import io.github.veloxmediastudio.velox.data.model.ConnectionUpdate
import io.github.veloxmediastudio.velox.data.model.DraftConnection
import io.github.veloxmediastudio.velox.data.model.FolderKind
import io.github.veloxmediastudio.velox.data.model.FolderOrder
import io.github.veloxmediastudio.velox.data.model.FolderPicks
import io.github.veloxmediastudio.velox.data.model.FolderRef
import io.github.veloxmediastudio.velox.data.model.FolderSelection
import io.github.veloxmediastudio.velox.data.model.FolderSnapshot
import io.github.veloxmediastudio.velox.data.model.FolderSortField
import io.github.veloxmediastudio.velox.data.model.FolderSummary
import io.github.veloxmediastudio.velox.data.model.LibraryFolderRule
import io.github.veloxmediastudio.velox.data.model.LibraryRules
import io.github.veloxmediastudio.velox.data.model.NearbyDiscoveryRules
import io.github.veloxmediastudio.velox.data.model.NearbyServer
import io.github.veloxmediastudio.velox.data.model.PinnedFolder
import io.github.veloxmediastudio.velox.data.model.ScanState
import io.github.veloxmediastudio.velox.data.model.SetupProblem
import io.github.veloxmediastudio.velox.data.model.SourceDraft
import io.github.veloxmediastudio.velox.data.model.SourceError
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceSetupClient
import io.github.veloxmediastudio.velox.data.model.SourceSetupRules
import io.github.veloxmediastudio.velox.data.model.SourcesClient
import io.github.veloxmediastudio.velox.data.model.SuggestedFolder
import io.github.veloxmediastudio.velox.data.model.WatchedChange
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

@Immutable
data class FolderDisplayPrefs(
    val gridMode: Boolean = false,
    val order: FolderOrder = FolderOrder(),
    val showAll: Boolean = false,
)

data class UndoBanner(
    val messageKey: String,
    val change: WatchedChange? = null,
    val undoAction: (suspend () -> Unit)? = null,
)

@Immutable
data class SourcesHomeState(
    val loading: Boolean = true,
    val sources: List<SourceItem> = emptyList(),
    val pinnedFolders: List<PinnedFolder> = emptyList(),
    val scans: Map<Long, ScanState> = emptyMap(),
    val error: SourceError? = null,
    val undoBanner: UndoBanner? = null,
) {
    val localSources: List<SourceItem> get() = sources.filter { it.kind == SourceKind.Local }
    val remoteSources: List<SourceItem> get() = sources.filter { it.kind != SourceKind.Local }
}

/**
 * Shared state for Sources Home, folder preferences, active scans, and source mutations.
 */
class SourcesSession(
    val client: SourcesClient,
    val setupClient: SourceSetupClient,
    val nearbyClient: NearbyDiscoveryClient,
    private val scope: CoroutineScope,
    private val onWillRemoveSource: (Long) -> Unit = {},
) {
    private val _state = MutableStateFlow(SourcesHomeState())
    val state: StateFlow<SourcesHomeState> = _state.asStateFlow()

    private val _prefs = MutableStateFlow<Map<Long, FolderDisplayPrefs>>(emptyMap())
    val prefs: StateFlow<Map<Long, FolderDisplayPrefs>> = _prefs.asStateFlow()

    private var observeJob: Job? = null

    fun start() {
        if (observeJob == null) {
            observeJob = scope.launch {
                launch {
                    client.sourceChanges().collect { status ->
                        _state.update { s ->
                            s.copy(
                                sources = s.sources.map { item ->
                                    if (item.id == status.sourceId) {
                                        item.copy(
                                            state = status.state,
                                            lastConnectedAtEpochSec = status.lastConnectedAtEpochSec ?: item.lastConnectedAtEpochSec,
                                        )
                                    } else {
                                        item
                                    }
                                },
                            )
                        }
                    }
                }
                launch {
                    client.scanChanges().collect { scan ->
                        _state.update { s ->
                            val nextScans = s.scans.toMutableMap()
                            if (scan.phase.isFinal) nextScans.remove(scan.sourceId) else nextScans[scan.sourceId] = scan
                            s.copy(scans = nextScans)
                        }
                        if (scan.phase.isFinal) refresh()
                    }
                }
                launch {
                    client.libraryChanges().collect { refresh() }
                }
            }
        }
        refresh()
    }

    fun stop() {
        observeJob?.cancel()
        observeJob = null
    }

    fun refresh() {
        scope.launch {
            try {
                val sources = client.listSources()
                val pinned = client.listPinnedFolders()
                val activeScans = client.scanStates().filterNot { it.phase.isFinal }.associateBy { it.sourceId }
                _state.update {
                    it.copy(
                        loading = false,
                        sources = sources,
                        pinnedFolders = pinned,
                        scans = activeScans,
                        error = null,
                    )
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                _state.update {
                    it.copy(loading = false, error = e as? SourceError ?: SourceError.Other)
                }
            }
        }
    }

    fun prefsFor(sourceId: Long): FolderDisplayPrefs = _prefs.value[sourceId] ?: FolderDisplayPrefs()

    fun updatePrefs(sourceId: Long, transform: (FolderDisplayPrefs) -> FolderDisplayPrefs) {
        _prefs.update { map ->
            val current = map[sourceId] ?: FolderDisplayPrefs()
            map + (sourceId to transform(current))
        }
    }

    fun pinFolder(sourceId: Long, path: String) {
        scope.launch {
            runCatching { client.pinFolder(sourceId, path) }
            refresh()
        }
    }

    fun unpinFolder(sourceId: Long, path: String) {
        scope.launch {
            runCatching { client.unpinFolder(sourceId, path) }
            refresh()
        }
    }

    fun setFolderInLibrary(sourceId: Long, path: String, included: Boolean, kind: FolderKind = FolderKind.Auto) {
        scope.launch {
            runCatching {
                client.setFolderInLibrary(sourceId, path, included, kind)
                _state.update {
                    it.copy(
                        undoBanner = UndoBanner(
                            messageKey = if (included) "folder_added_to_library" else "folder_removed_from_library",
                            undoAction = {
                                client.setFolderInLibrary(sourceId, path, !included, kind)
                                refresh()
                            },
                        ),
                    )
                }
            }
            refresh()
        }
    }

    fun markFilesWatched(sourceId: Long, paths: List<String>, watched: Boolean) {
        scope.launch {
            runCatching {
                val change = client.markFilesWatched(sourceId, paths, watched)
                if (change != null) {
                    _state.update {
                        it.copy(
                            undoBanner = UndoBanner(
                                messageKey = if (watched) "marked_watched" else "marked_unwatched",
                                change = change,
                                undoAction = {
                                    client.undoWatchedChange(change)
                                    refresh()
                                },
                            ),
                        )
                    }
                }
            }
            refresh()
        }
    }

    fun undoLastAction() {
        val banner = _state.value.undoBanner ?: return
        _state.update { it.copy(undoBanner = null) }
        scope.launch {
            runCatching { banner.undoAction?.invoke() }
        }
    }

    fun dismissUndoBanner() {
        _state.update { it.copy(undoBanner = null) }
    }

    fun startScan(sourceId: Long, path: String? = null) {
        scope.launch { runCatching { client.startScan(sourceId, path) } }
    }

    fun cancelScan(sourceId: Long) {
        scope.launch { runCatching { client.cancelScan(sourceId) } }
    }

    fun reconnect(sourceId: Long) {
        scope.launch {
            runCatching { client.reconnect(sourceId) }
            refresh()
        }
    }

    suspend fun removeSource(sourceId: Long) {
        onWillRemoveSource(sourceId)
        client.remove(sourceId)
        refresh()
    }
}

data class FolderBrowseState(
    val ref: FolderRef,
    val loading: Boolean = true,
    val snapshot: FolderSnapshot? = null,
    val summaries: Map<String, FolderSummary> = emptyMap(),
    val error: SourceError? = null,
)

/** Streams a folder's entries and sub-folder summaries. */
class FolderBrowseModel(
    private val client: SourcesClient,
    private val scope: CoroutineScope,
    initialRef: FolderRef,
) {
    private val _state = MutableStateFlow(FolderBrowseState(ref = initialRef))
    val state: StateFlow<FolderBrowseState> = _state.asStateFlow()

    private var listJob: Job? = null
    private var summaryJob: Job? = null

    fun open(ref: FolderRef, order: FolderOrder, showAll: Boolean) {
        listJob?.cancel()
        summaryJob?.cancel()
        _state.value = FolderBrowseState(ref = ref, loading = true)
        listJob = scope.launch {
            try {
                client.openFolder(ref.sourceId, ref.path, order, showAll).collect { snap ->
                    _state.update { it.copy(loading = !snap.complete && snap.entries.isEmpty(), snapshot = snap, error = null) }
                    if (snap.complete) {
                        val folderPaths = snap.entries.filter { it.isFolder }.map { it.path }
                        if (folderPaths.isNotEmpty()) {
                            loadSummaries(ref.sourceId, folderPaths)
                        }
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                _state.update { it.copy(loading = false, error = e as? SourceError ?: SourceError.Other) }
            }
        }
    }

    private fun loadSummaries(sourceId: Long, paths: List<String>) {
        summaryJob?.cancel()
        summaryJob = scope.launch {
            try {
                client.summarize(sourceId, paths).collect { summary ->
                    _state.update { s -> s.copy(summaries = s.summaries + (summary.path to summary)) }
                }
            } catch (_: CancellationException) {
                // Ignore cancellation
            } catch (_: Throwable) {
                // Best-effort folder count captions
            }
        }
    }

    fun close() {
        listJob?.cancel()
        summaryJob?.cancel()
    }
}

// MARK: - Add / Edit / Repick Source Setup Model

enum class SetupStep { Choose, Form, Folders, FolderBrowser }

sealed interface CertificatePrompt {
    val certificate: Certificate
    val changed: Boolean

    data class Untrusted(override val certificate: Certificate) : CertificatePrompt {
        override val changed: Boolean = false
    }

    data class Changed(val expected: List<String>, override val certificate: Certificate) : CertificatePrompt {
        override val changed: Boolean = true
    }
}

data class SourceSetupUiState(
    val step: SetupStep = SetupStep.Choose,
    val editingSourceId: Long? = null,
    val repickSourceId: Long? = null,
    val kind: SourceKind = SourceKind.Smb,
    val address: String = "",
    val username: String = "",
    val password: String = "",
    val sourceName: String = "",
    val checkOnOpen: Boolean = true,
    val nearby: List<NearbyServer> = emptyList(),
    val connecting: Boolean = false,
    val saving: Boolean = false,
    val problem: SetupProblem? = null,
    val certificatePrompt: CertificatePrompt? = null,
    val loadingSuggestions: Boolean = false,
    val suggestions: List<SuggestedFolder> = emptyList(),
    val suggestionsComplete: Boolean = true,
    val picks: FolderPicks = FolderPicks(),
    val folderKinds: Map<String, FolderKind> = emptyMap(),
    val existingRules: List<LibraryFolderRule> = emptyList(),
    val browserPath: String = "",
    val browserEntries: List<io.github.veloxmediastudio.velox.data.model.FolderEntry> = emptyList(),
    val browserLoading: Boolean = false,
) {
    val isUnencryptedWarning: Boolean get() = SourceSetupRules.isUnencrypted(kind, address)
    val isEditMode: Boolean get() = editingSourceId != null
    val isRepickMode: Boolean get() = repickSourceId != null
}

class SourceSetupModel(
    private val setupClient: SourceSetupClient,
    private val sourcesClient: SourcesClient,
    private val nearbyClient: NearbyDiscoveryClient,
    private val savedSourcesProvider: () -> List<SourceItem>,
    private val scope: CoroutineScope,
    initialStep: SetupStep = SetupStep.Choose,
) {
    private val _state = MutableStateFlow(SourceSetupUiState(step = initialStep))
    val state: StateFlow<SourceSetupUiState> = _state.asStateFlow()

    private var draftConnection: DraftConnection? = null
    private var connectJob: Job? = null
    private var nearbyJob: Job? = null
    private var browserJob: Job? = null

    fun startNearbyDiscovery() {
        if (nearbyJob != null) return
        nearbyJob = scope.launch {
            nearbyClient.discover().collect { discovered ->
                val merged = NearbyDiscoveryRules.merge(discovered, savedSourcesProvider())
                _state.update { it.copy(nearby = merged) }
            }
        }
    }

    fun stopNearbyDiscovery() {
        nearbyJob?.cancel()
        nearbyJob = null
    }

    fun startForEdit(source: SourceItem) {
        _state.value = SourceSetupUiState(
            step = SetupStep.Form,
            editingSourceId = source.id,
            kind = source.kind,
            address = source.displayAddress,
            username = source.username.orEmpty(),
            password = "",
            sourceName = source.name,
            checkOnOpen = source.checkOnOpen,
        )
    }

    fun startForRepick(source: SourceItem) {
        _state.value = SourceSetupUiState(
            step = SetupStep.Folders,
            repickSourceId = source.id,
            kind = source.kind,
            sourceName = source.name,
            loadingSuggestions = true,
        )
        scope.launch {
            val rules = runCatching { sourcesClient.listLibraryFolders(source.id) }.getOrDefault(emptyList())
            var picks = FolderPicks()
            val kinds = mutableMapOf<String, FolderKind>()
            for (r in LibraryRules.included(rules)) {
                picks = picks.set(r.path, true)
                kinds[r.path] = r.kind
            }
            _state.update { it.copy(existingRules = rules, picks = picks, folderKinds = kinds) }
            loadSuggestions(sourceId = source.id)
        }
    }

    fun pickNearby(server: NearbyServer) {
        _state.update {
            it.copy(
                step = SetupStep.Form,
                kind = server.kind,
                address = server.address ?: server.name,
                sourceName = server.name,
                problem = null,
            )
        }
    }

    fun goToForm(kind: SourceKind = SourceKind.Smb) {
        _state.update { it.copy(step = SetupStep.Form, kind = kind, problem = null) }
    }

    fun goBack() {
        connectJob?.cancel()
        browserJob?.cancel()
        _state.update { s ->
            when (s.step) {
                SetupStep.FolderBrowser -> s.copy(step = SetupStep.Folders)
                SetupStep.Folders -> if (s.isRepickMode) s else s.copy(step = SetupStep.Form, connecting = false)
                SetupStep.Form -> if (s.isEditMode) s else s.copy(step = SetupStep.Choose, connecting = false, problem = null)
                SetupStep.Choose -> s
            }
        }
    }

    fun setKind(kind: SourceKind) = _state.update { it.copy(kind = kind, problem = null) }
    fun setAddress(value: String) = _state.update { it.copy(address = value, problem = null) }
    fun setUsername(value: String) = _state.update { it.copy(username = value, problem = null) }
    fun setPassword(value: String) = _state.update { it.copy(password = value, problem = null) }
    fun setSourceName(value: String) = _state.update { it.copy(sourceName = value) }
    fun setCheckOnOpen(value: Boolean) = _state.update { it.copy(checkOnOpen = value) }

    fun cancelConnect() {
        connectJob?.cancel()
        connectJob = null
        _state.update { it.copy(connecting = false) }
    }

    fun dismissCertificate() {
        _state.update { it.copy(certificatePrompt = null) }
    }

    fun trustCertificateAndRetry(onSaved: (SourceItem?) -> Unit) {
        val cert = _state.value.certificatePrompt?.certificate ?: return
        _state.update { it.copy(certificatePrompt = null) }
        connect(trustedCertSha256 = cert.sha256, onEditSaved = onSaved)
    }

    fun connectLocalFolder(address: String, displayName: String, onSaved: (SourceItem) -> Unit) {
        connectJob?.cancel()
        _state.update { it.copy(connecting = true, problem = null) }
        connectJob = scope.launch {
            val draft = SourceDraft(kind = SourceKind.Local, address = address)
            try {
                val conn = setupClient.connect(draft)
                draftConnection = conn
                val saved = conn.save(
                    name = displayName.ifBlank { conn.info.suggestedName },
                    checkOnOpen = true,
                    selections = listOf(FolderSelection(path = "", kind = FolderKind.Auto)),
                )
                _state.update { it.copy(connecting = false) }
                onSaved(saved)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                _state.update {
                    it.copy(connecting = false, problem = SetupProblem.connecting(e, draft))
                }
            }
        }
    }

    fun connect(trustedCertSha256: String? = null, onEditSaved: (SourceItem?) -> Unit = {}) {
        val s = _state.value
        val draft = SourceSetupRules.draft(
            kind = s.kind,
            address = s.address,
            username = s.username,
            password = s.password,
            trustedCertificate = trustedCertSha256,
        )
        connectJob?.cancel()
        _state.update { it.copy(connecting = true, problem = null) }
        connectJob = scope.launch {
            try {
                val editId = s.editingSourceId
                if (editId != null) {
                    val (domain, user) = SourceSetupRules.login(s.kind, s.username)
                    sourcesClient.updateConnection(
                        editId,
                        ConnectionUpdate(
                            address = SourceSetupRules.trimmed(s.address),
                            username = user,
                            password = s.password.ifEmpty { null },
                            keepPassword = s.password.isEmpty(),
                            domain = domain,
                            trustedCertificate = trustedCertSha256,
                        ),
                    )
                    _state.update { it.copy(connecting = false) }
                    onEditSaved(null)
                } else {
                    val conn = setupClient.connect(draft)
                    draftConnection = conn
                    _state.update {
                        it.copy(
                            connecting = false,
                            step = SetupStep.Folders,
                            sourceName = it.sourceName.ifBlank { conn.info.suggestedName },
                            loadingSuggestions = true,
                        )
                    }
                    loadSuggestions(sourceId = null)
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: SourceError.CertificateUntrusted) {
                _state.update { it.copy(connecting = false, certificatePrompt = CertificatePrompt.Untrusted(e.certificate)) }
            } catch (e: SourceError.CertificateChanged) {
                _state.update {
                    it.copy(
                        connecting = false,
                        certificatePrompt = CertificatePrompt.Changed(e.expected, e.presented),
                    )
                }
            } catch (e: Throwable) {
                _state.update { it.copy(connecting = false, problem = SetupProblem.connecting(e, draft)) }
            }
        }
    }

    private suspend fun loadSuggestions(sourceId: Long?) {
        _state.update { it.copy(loadingSuggestions = true) }
        try {
            val result = if (sourceId != null) {
                setupClient.suggestFolders(sourceId)
            } else {
                draftConnection?.suggestFolders() ?: return
            }
            _state.update { current ->
                var picks = current.picks
                val kinds = current.folderKinds.toMutableMap()
                if (!current.isRepickMode && picks.paths.isEmpty()) {
                    for (folder in result.folders) {
                        if (!folder.locked && folder.videoCount > 0L) {
                            picks = picks.set(folder.path, true)
                            kinds[folder.path] = folder.kind
                        }
                    }
                }
                current.copy(
                    loadingSuggestions = false,
                    suggestions = result.folders,
                    suggestionsComplete = result.complete,
                    picks = picks,
                    folderKinds = kinds,
                )
            }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Throwable) {
            _state.update { it.copy(loadingSuggestions = false, suggestionsComplete = false) }
        }
    }

    fun toggleFolderPick(path: String) {
        _state.update { s ->
            val next = s.picks.set(path, !s.picks.contains(path))
            s.copy(picks = next)
        }
    }

    fun setFolderKind(path: String, kind: FolderKind) {
        _state.update { s -> s.copy(folderKinds = s.folderKinds + (path to kind)) }
    }

    fun openFolderBrowser(path: String = "") {
        val s = _state.value
        _state.update { it.copy(step = SetupStep.FolderBrowser, browserPath = path, browserLoading = true, browserEntries = emptyList()) }
        browserJob?.cancel()
        browserJob = scope.launch {
            val order = FolderOrder(FolderSortField.Name, descending = false)
            val flow = when {
                s.repickSourceId != null -> setupClient.openSavedFolder(s.repickSourceId, path, order, showAll = false)
                draftConnection != null -> draftConnection!!.openFolder(path, order, showAll = false)
                else -> return@launch
            }
            try {
                flow.collect { snap ->
                    _state.update {
                        it.copy(
                            browserLoading = !snap.complete,
                            browserEntries = snap.entries.filter { e -> e.isFolder },
                        )
                    }
                }
            } catch (_: Throwable) {
                _state.update { it.copy(browserLoading = false) }
            }
        }
    }

    fun save(skipFolders: Boolean = false, onDone: (SourceItem?) -> Unit) {
        val s = _state.value
        if (s.saving) return
        _state.update { it.copy(saving = true, problem = null) }
        scope.launch {
            try {
                val selections = if (skipFolders) {
                    emptyList()
                } else {
                    s.picks.paths.sorted().map { path ->
                        FolderSelection(path = path, kind = s.folderKinds[path] ?: FolderKind.Auto)
                    }
                }
                val repickId = s.repickSourceId
                if (repickId != null) {
                    val merged = LibraryRules.merged(s.existingRules, selections)
                    sourcesClient.setLibraryFolders(repickId, merged)
                    _state.update { it.copy(saving = false) }
                    onDone(null)
                } else {
                    val conn = draftConnection ?: throw SourceError.Closed
                    val saved = conn.save(
                        name = s.sourceName.ifBlank { conn.info.suggestedName },
                        checkOnOpen = s.checkOnOpen,
                        selections = selections,
                    )
                    _state.update { it.copy(saving = false) }
                    onDone(saved)
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Throwable) {
                _state.update { it.copy(saving = false, problem = SetupProblem.saving(e)) }
            }
        }
    }

    fun cleanup() {
        stopNearbyDiscovery()
        connectJob?.cancel()
        browserJob?.cancel()
    }
}
