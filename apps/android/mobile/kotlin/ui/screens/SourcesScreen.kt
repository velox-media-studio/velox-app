package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import io.github.veloxmediastudio.velox.ui.components.ViewList
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import io.github.veloxmediastudio.velox.ui.components.ChevronRight
import io.github.veloxmediastudio.velox.ui.components.Dns
import io.github.veloxmediastudio.velox.ui.components.Folder
import io.github.veloxmediastudio.velox.ui.components.GridView
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.MoreVert
import io.github.veloxmediastudio.velox.ui.components.Movie
import io.github.veloxmediastudio.velox.ui.components.PhoneAndroid
import io.github.veloxmediastudio.velox.ui.components.PushPin
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import io.github.veloxmediastudio.velox.ui.components.VideoFile
import io.github.veloxmediastudio.velox.ui.components.CloudOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.FolderBrowseModel
import io.github.veloxmediastudio.velox.data.SourcesSession
import io.github.veloxmediastudio.velox.data.UndoBanner
import io.github.veloxmediastudio.velox.data.model.FileCategory
import io.github.veloxmediastudio.velox.data.model.FolderEntry
import io.github.veloxmediastudio.velox.data.model.FolderRef
import io.github.veloxmediastudio.velox.data.model.FolderSortField
import io.github.veloxmediastudio.velox.data.model.FolderSummary
import io.github.veloxmediastudio.velox.data.model.PinnedFolder
import io.github.veloxmediastudio.velox.data.model.ScanPhase
import io.github.veloxmediastudio.velox.data.model.ScanState
import io.github.veloxmediastudio.velox.data.model.SourceError
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceState
import io.github.veloxmediastudio.velox.ui.components.ArtImage
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.CircleIconButton
import io.github.veloxmediastudio.velox.ui.components.FileInfoData
import io.github.veloxmediastudio.velox.ui.components.FileInfoOverlay
import io.github.veloxmediastudio.velox.ui.components.FileInfoRow
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.format.formatDuration
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxShapes
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

private val FolderSortOptions = listOf(
    FolderSortField.Name to R.string.src_sort_name,
    FolderSortField.Modified to R.string.src_sort_modified,
    FolderSortField.Size to R.string.src_sort_size,
    FolderSortField.Duration to R.string.src_sort_duration,
)

@Immutable
private data class FolderHomeSlice(
    val source: SourceItem?,
    val isPinned: Boolean,
    val undoBanner: UndoBanner?,
)

@Composable
fun SourcesHomeScreen(
    session: SourcesSession,
    showSettingsButton: Boolean,
    onOpenSettings: () -> Unit,
    onAddSource: () -> Unit,
    onChooseLocalFolder: () -> Unit,
    onOpenSingleFile: () -> Unit,
    onOpenFolder: (FolderRef) -> Unit,
    onOpenSourceDetail: (Long) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val state by session.state.collectAsStateWithLifecycle()
    val localSources = remember(state.sources) { state.localSources }
    val remoteSources = remember(state.sources) { state.remoteSources }
    val pinnedPairs = remember(state.pinnedFolders) { state.pinnedFolders.chunked(2) }

    Box(Modifier.fillMaxSize().background(colors.g)) {
        LazyColumn(
            modifier = Modifier.fillMaxSize().statusBarsPadding(),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 100.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            item(key = "header", contentType = "header") {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = stringResource(R.string.sources_title),
                        color = colors.tx,
                        style = VeloxType.pageTitle,
                        modifier = Modifier.weight(1f),
                    )
                    CircleIconButton(
                        icon = Icons.Default.Add,
                        contentDescription = stringResource(R.string.src_add_source),
                        onClick = onAddSource,
                    )
                    if (showSettingsButton) {
                        CircleIconButton(
                            icon = Icons.Default.Settings,
                            contentDescription = stringResource(R.string.nav_settings),
                            onClick = onOpenSettings,
                        )
                    }
                }
            }

            // Pinned folders
            if (pinnedPairs.isNotEmpty()) {
                item(key = "pinned-title", contentType = "section-title") {
                    Text(
                        text = stringResource(R.string.src_pinned),
                        color = colors.t2,
                        style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                    )
                }
                item(key = "pinned-grid", contentType = "pinned-grid") {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        pinnedPairs.forEach { pair ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                for (pin in pair) {
                                    PinnedFolderCard(
                                        pin = pin,
                                        onOpen = { onOpenFolder(pin.ref) },
                                        onUnpin = { session.unpinFolder(pin.sourceId, pin.path) },
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                                if (pair.size == 1) Spacer(Modifier.weight(1f))
                            }
                        }
                    }
                }
            }

            // Local device folders section
            item(key = "local-section", contentType = "source-group") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        text = stringResource(R.string.src_this_device),
                        color = colors.t2,
                        style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                    )
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            localSources.forEachIndexed { index, src ->
                                SourceRow(
                                    source = src,
                                    scan = state.scans[src.id],
                                    onOpen = { onOpenFolder(FolderRef(src.id, "")) },
                                    onInspect = { onOpenSourceDetail(src.id) },
                                )
                                if (index < localSources.lastIndex) {
                                    Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                                }
                            }
                            if (localSources.isNotEmpty()) {
                                Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button, onClick = onChooseLocalFolder)
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Icon(Icons.Default.Folder, contentDescription = null, tint = colors.lpt, modifier = Modifier.size(20.dp))
                                Text(stringResource(R.string.src_choose_folder), color = colors.lpt, style = VeloxType.body)
                            }
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button, onClick = onOpenSingleFile)
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Icon(Icons.Default.VideoFile, contentDescription = null, tint = colors.t2, modifier = Modifier.size(20.dp))
                                Text(stringResource(R.string.src_open_file), color = colors.tx, style = VeloxType.body)
                            }
                        }
                    }
                }
            }

            // Network sources section
            if (remoteSources.isNotEmpty()) {
                item(key = "remote-title", contentType = "section-title") {
                    Text(
                        text = stringResource(R.string.src_network_sources),
                        color = colors.t2,
                        style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                    )
                }
                item(key = "remote-card", contentType = "source-group") {
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            remoteSources.forEachIndexed { index, src ->
                                SourceRow(
                                    source = src,
                                    scan = state.scans[src.id],
                                    onOpen = { onOpenFolder(FolderRef(src.id, "")) },
                                    onInspect = { onOpenSourceDetail(src.id) },
                                )
                                if (index < remoteSources.lastIndex) {
                                    Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                                }
                            }
                        }
                    }
                }
            }
        }

        state.undoBanner?.let { banner ->
            UndoBannerBar(
                banner = banner,
                onUndo = session::undoLastAction,
                onDismiss = session::dismissUndoBanner,
                modifier = Modifier.align(Alignment.BottomCenter).padding(horizontal = 16.dp, vertical = 16.dp),
            )
        }
    }
}

@Composable
private fun PinnedFolderCard(
    pin: PinnedFolder,
    onOpen: () -> Unit,
    onUnpin: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    var menuOpen by remember { mutableStateOf(false) }
    GlassCard(modifier = modifier.clickable(role = Role.Button, onClick = onOpen)) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(Icons.Default.Folder, contentDescription = null, tint = colors.lp, modifier = Modifier.size(22.dp))
            Column(Modifier.weight(1f)) {
                Text(pin.name, color = colors.tx, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(pin.sourceName, color = colors.t2, style = VeloxType.micro, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Box {
                Icon(
                    Icons.Default.MoreVert,
                    contentDescription = stringResource(R.string.cd_more_actions),
                    tint = colors.t2,
                    modifier = Modifier.size(18.dp).clickable { menuOpen = true },
                )
                DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.src_unpin_folder)) },
                        onClick = { menuOpen = false; onUnpin() },
                    )
                }
            }
        }
    }
}

@Composable
private fun SourceRow(
    source: SourceItem,
    scan: ScanState?,
    onOpen: () -> Unit,
    onInspect: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val statusColor = when (source.state) {
        SourceState.Online -> Color(0xFF34C759)
        SourceState.Connecting -> colors.lp
        SourceState.Unknown -> colors.t3
        else -> Color(0xFFFF453A)
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onOpen)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = if (source.kind == SourceKind.Local) Icons.Default.PhoneAndroid else Icons.Default.Dns,
                contentDescription = null,
                tint = colors.tx,
                modifier = Modifier.size(22.dp),
            )
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(source.name, color = colors.tx, style = VeloxType.body.copy(fontWeight = FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Box(Modifier.size(8.dp).clip(CircleShape).background(statusColor))
                }
                val sub = sourceStatusLabel(source, scan)
                Text(sub, color = colors.t2, style = VeloxType.micro, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            IconButton(onClick = onInspect) {
                Icon(Icons.Default.Info, contentDescription = stringResource(R.string.nav_settings), tint = colors.t2, modifier = Modifier.size(20.dp))
            }
            Icon(Icons.Default.ChevronRight, contentDescription = null, tint = colors.t3, modifier = Modifier.size(18.dp))
        }
        if (scan != null && !scan.phase.isFinal) {
            val phase = scan.phase
            if (phase is ScanPhase.Identifying && phase.listingDone && phase.filesTotal > 0L) {
                LinearProgressIndicator(
                    progress = { (phase.filesDone.toFloat() / phase.filesTotal.toFloat()).coerceIn(0f, 1f) },
                    modifier = Modifier.fillMaxWidth(),
                    color = colors.lp,
                    trackColor = colors.on,
                )
            } else {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth(), color = colors.lp, trackColor = colors.on)
            }
        }
    }
}

@Composable
fun sourceStatusLabel(source: SourceItem, scan: ScanState? = null): String {
    if (scan != null && !scan.phase.isFinal) return stringResource(R.string.src_scanning)
    return when (source.state) {
        SourceState.Online -> {
            if (source.libraryItemCount > 0L) stringResource(R.string.src_items_count, source.libraryItemCount.toInt())
            else stringResource(R.string.src_state_online)
        }
        SourceState.Offline -> stringResource(R.string.src_state_offline)
        SourceState.Connecting -> stringResource(R.string.src_state_connecting)
        SourceState.WrongPassword -> stringResource(R.string.src_state_wrong_password)
        is SourceState.CertificateUntrusted, is SourceState.CertificateChanged -> stringResource(R.string.src_state_cert)
        SourceState.KeychainUnavailable -> stringResource(R.string.src_state_keychain)
        SourceState.NotFound -> stringResource(R.string.src_state_not_found)
        SourceState.Unknown -> source.displayAddress
    }
}

@Composable
fun FolderPageScreen(
    ref: FolderRef,
    session: SourcesSession,
    onBack: () -> Unit,
    onOpenFolder: (FolderRef) -> Unit,
    onSearchInFolder: (FolderRef, String) -> Unit,
    onPlayFile: (sourceId: Long, path: String, fileId: Long?, title: String, startMs: Long) -> Unit,
    onOpenMovie: (Long) -> Unit,
    onOpenSourceDetail: (Long) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val scope = rememberCoroutineScope()
    val homeSlice by remember(session, ref) {
        session.state
            .map { s ->
                FolderHomeSlice(
                    source = s.sources.firstOrNull { it.id == ref.sourceId },
                    isPinned = s.pinnedFolders.any { it.sourceId == ref.sourceId && it.path == ref.path },
                    undoBanner = s.undoBanner,
                )
            }
            .distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = FolderHomeSlice(null, false, null))
    val prefs by remember(session, ref.sourceId) {
        session.prefs
            .map { it[ref.sourceId] ?: session.prefsFor(ref.sourceId) }
            .distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = session.prefsFor(ref.sourceId))
    val source = homeSlice.source
    val title = ref.name.ifEmpty { source?.name ?: stringResource(R.string.sources_title) }
    val isPinned = homeSlice.isPinned

    val model = remember(ref) { FolderBrowseModel(session.client, scope, ref) }
    val state by model.state.collectAsStateWithLifecycle()

    LaunchedEffect(ref, prefs.order, prefs.showAll) {
        model.open(ref, prefs.order, prefs.showAll)
    }
    DisposableEffect(model) { onDispose { model.close() } }

    var menuOpen by remember { mutableStateOf(false) }
    var fileInfoEntry by remember { mutableStateOf<FolderEntry?>(null) }

    Box(Modifier.fillMaxSize().background(colors.g)) {
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            // Top bar
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                BackButton(onClick = onBack)
                Column(Modifier.weight(1f)) {
                    Text(title, color = colors.tx, style = VeloxType.rowTitle.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (source != null && !ref.isRoot) {
                        Text(source.name, color = colors.t2, style = VeloxType.micro, maxLines = 1)
                    }
                }
                CircleIconButton(
                    icon = Icons.Default.Search,
                    contentDescription = stringResource(R.string.nav_search),
                    onClick = { onSearchInFolder(ref, title) },
                )
                Box {
                    CircleIconButton(
                        icon = Icons.Default.MoreVert,
                        contentDescription = stringResource(R.string.cd_more_actions),
                        onClick = { menuOpen = true },
                    )
                    DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                        DropdownMenuItem(
                            text = { Text(stringResource(if (prefs.gridMode) R.string.src_view_list else R.string.src_view_grid)) },
                            leadingIcon = { Icon(if (prefs.gridMode) Icons.AutoMirrored.Filled.ViewList else Icons.Default.GridView, null) },
                            onClick = {
                                menuOpen = false
                                session.updatePrefs(ref.sourceId) { it.copy(gridMode = !it.gridMode) }
                            },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(if (isPinned) R.string.src_unpin_folder else R.string.src_pin_folder)) },
                            leadingIcon = { Icon(Icons.Default.PushPin, null) },
                            onClick = {
                                menuOpen = false
                                if (isPinned) session.unpinFolder(ref.sourceId, ref.path)
                                else session.pinFolder(ref.sourceId, ref.path)
                            },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.src_show_all_files) + if (prefs.showAll) " ✓" else "") },
                            onClick = {
                                menuOpen = false
                                session.updatePrefs(ref.sourceId) { it.copy(showAll = !it.showAll) }
                            },
                        )
                        for ((field, labelRes) in FolderSortOptions) {
                            val active = prefs.order.field == field
                            DropdownMenuItem(
                                text = {
                                    Text(
                                        text = stringResource(labelRes) + if (active) (if (prefs.order.descending) " ↓" else " ↑") else "",
                                        fontWeight = if (active) FontWeight.Bold else FontWeight.Normal,
                                    )
                                },
                                onClick = {
                                    menuOpen = false
                                    session.updatePrefs(ref.sourceId) { cur ->
                                        val desc = if (cur.order.field == field) !cur.order.descending else false
                                        cur.copy(order = cur.order.copy(field = field, descending = desc))
                                    }
                                },
                            )
                        }
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.src_rescan)) },
                            onClick = {
                                menuOpen = false
                                session.startScan(ref.sourceId, ref.path.ifEmpty { null })
                            },
                        )
                    }
                }
            }

            // Breadcrumbs
            if (ref.components.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 16.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = source?.name ?: "/",
                        color = colors.lp,
                        style = VeloxType.micro,
                        modifier = Modifier.clickable { onOpenFolder(FolderRef(ref.sourceId, "")) },
                    )
                    var acc = ""
                    ref.components.forEachIndexed { idx, part ->
                        acc = if (acc.isEmpty()) part else "$acc/$part"
                        val target = acc
                        Text("›", color = colors.t3, style = VeloxType.micro)
                        Text(
                            text = part,
                            color = if (idx == ref.components.lastIndex) colors.tx else colors.lp,
                            style = VeloxType.micro,
                            modifier = Modifier.clickable(enabled = idx < ref.components.lastIndex) {
                                onOpenFolder(FolderRef(ref.sourceId, target))
                            },
                        )
                    }
                }
            }

            // Stale offline cache banner
            if (state.snapshot?.stale == true) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 6.dp)
                        .clip(VeloxShapes.thumb)
                        .background(colors.sf)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(Icons.Outlined.CloudOff, null, tint = colors.t2, modifier = Modifier.size(16.dp))
                    Text(stringResource(R.string.src_stale_cache_banner), color = colors.t2, style = VeloxType.micro, modifier = Modifier.weight(1f))
                    Text(
                        text = stringResource(R.string.retry),
                        color = colors.lp,
                        style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                        modifier = Modifier.clickable { model.open(ref, prefs.order, prefs.showAll) },
                    )
                }
            }

            // Body
            when {
                state.loading -> {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(color = colors.lp, trackColor = colors.on)
                    }
                }
                state.error != null -> {
                    FolderErrorView(
                        error = state.error!!,
                        onRetry = { model.open(ref, prefs.order, prefs.showAll) },
                        onOpenSettings = { onOpenSourceDetail(ref.sourceId) },
                    )
                }
                state.snapshot?.entries.isNullOrEmpty() -> {
                    val hidden = state.snapshot?.hiddenOtherCount ?: 0L
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Text(stringResource(R.string.src_folder_empty), color = colors.tx, style = VeloxType.rowTitle)
                            if (hidden > 0L) {
                                Text(stringResource(R.string.src_hidden_files_note, hidden.toInt()), color = colors.t2, style = VeloxType.small)
                                Box(
                                    modifier = Modifier
                                        .clip(VeloxShapes.pill)
                                        .background(colors.lp)
                                        .clickable { session.updatePrefs(ref.sourceId) { it.copy(showAll = true) } }
                                        .padding(horizontal = 18.dp, vertical = 8.dp),
                                ) {
                                    Text(stringResource(R.string.src_show_all_files), color = PlayInk, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                                }
                            }
                        }
                    }
                }
                prefs.gridMode -> {
                    val entries = state.snapshot!!.entries
                    LazyVerticalGrid(
                        columns = GridCells.Adaptive(minSize = 140.dp),
                        contentPadding = PaddingValues(16.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        items(
                            items = entries,
                            key = { it.path },
                            contentType = { if (it.isFolder) "folder" else "file" },
                        ) { entry ->
                            FolderGridItem(
                                entry = entry,
                                summary = state.summaries[entry.path],
                                onClick = {
                                    if (entry.isFolder) onOpenFolder(FolderRef(ref.sourceId, entry.path))
                                    else if (entry.category == FileCategory.Video) {
                                        val startMs = if (entry.progress?.inProgress == true) entry.progress.positionMs else 0L
                                        onPlayFile(ref.sourceId, entry.path, entry.fileId, entry.title ?: entry.name, startMs)
                                    } else {
                                        fileInfoEntry = entry
                                    }
                                },
                            )
                        }
                    }
                }
                else -> {
                    val entries = state.snapshot!!.entries
                    LazyColumn(
                        contentPadding = PaddingValues(bottom = 100.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        items(
                            items = entries,
                            key = { it.path },
                            contentType = { if (it.isFolder) "folder" else "file" },
                        ) { entry ->
                            FolderListRow(
                                entry = entry,
                                summary = state.summaries[entry.path],
                                onClick = {
                                    if (entry.isFolder) onOpenFolder(FolderRef(ref.sourceId, entry.path))
                                    else if (entry.category == FileCategory.Video) {
                                        val startMs = if (entry.progress?.inProgress == true) entry.progress.positionMs else 0L
                                        onPlayFile(ref.sourceId, entry.path, entry.fileId, entry.title ?: entry.name, startMs)
                                    } else {
                                        fileInfoEntry = entry
                                    }
                                },
                                onPlayFromStart = {
                                    onPlayFile(ref.sourceId, entry.path, entry.fileId, entry.title ?: entry.name, 0L)
                                },
                                onPinToggle = {
                                    if (entry.pinned) session.unpinFolder(ref.sourceId, entry.path)
                                    else session.pinFolder(ref.sourceId, entry.path)
                                },
                                onLibraryToggle = {
                                    session.setFolderInLibrary(ref.sourceId, entry.path, included = entry.inLibrary != true)
                                },
                                onRescan = { session.startScan(ref.sourceId, entry.path) },
                                onMarkWatched = { watched -> session.markFilesWatched(ref.sourceId, listOf(entry.path), watched) },
                                onOpenMovie = { entry.movieId?.let(onOpenMovie) },
                                onFileInfo = { fileInfoEntry = entry },
                            )
                        }
                    }
                }
            }
        }

        homeSlice.undoBanner?.let { banner ->
            UndoBannerBar(
                banner = banner,
                onUndo = session::undoLastAction,
                onDismiss = session::dismissUndoBanner,
                modifier = Modifier.align(Alignment.BottomCenter).padding(16.dp),
            )
        }

        fileInfoEntry?.let { entry ->
            val fmt = rememberFormatStrings()
            val rows = buildList {
                add(FileInfoRow(stringResource(R.string.file_info_name), entry.name))
                add(FileInfoRow(stringResource(R.string.file_info_location), entry.path))
                entry.sizeBytes?.let { add(FileInfoRow(stringResource(R.string.file_info_size), formatFileSize(it, fmt))) }
                entry.durationMs?.let { add(FileInfoRow(stringResource(R.string.file_info_duration), formatDuration(it, fmt))) }
            }
            FileInfoOverlay(
                data = FileInfoData(fileName = entry.title ?: entry.name, rows = rows),
                isTablet = false,
                onDismiss = { fileInfoEntry = null },
            )
        }
    }
}

@Composable
private fun FolderListRow(
    entry: FolderEntry,
    summary: FolderSummary?,
    onClick: () -> Unit,
    onPlayFromStart: () -> Unit,
    onPinToggle: () -> Unit,
    onLibraryToggle: () -> Unit,
    onRescan: () -> Unit,
    onMarkWatched: (Boolean) -> Unit,
    onOpenMovie: () -> Unit,
    onFileInfo: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    var menuOpen by remember { mutableStateOf(false) }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (entry.isFolder) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(VeloxShapes.thumb)
                    .background(colors.sf),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = if (summary?.locked == true) Icons.Default.Lock else Icons.Default.Folder,
                    contentDescription = null,
                    tint = if (entry.inLibrary == true) colors.lp else colors.t2,
                    modifier = Modifier.size(22.dp),
                )
            }
        } else {
            Box(
                modifier = Modifier
                    .width(64.dp)
                    .aspectRatio(16f / 10f)
                    .clip(VeloxShapes.small)
                    .background(colors.sf),
                contentAlignment = Alignment.Center,
            ) {
                if (entry.thumbnail != null) {
                    ArtImage(imageRef = entry.thumbnail, modifier = Modifier.fillMaxSize(), minWidthPx = 180)
                } else {
                    Icon(Icons.Default.Movie, null, tint = colors.t2, modifier = Modifier.size(20.dp))
                }
                if (entry.progress?.inProgress == true) {
                    Box(
                        modifier = Modifier.align(Alignment.BottomStart).fillMaxWidth().height(2.5.dp).background(Color.Black.copy(alpha = 0.5f)),
                    ) {
                        Box(Modifier.fillMaxHeight().fillMaxWidth(entry.progress.ratio).background(colors.lp))
                    }
                }
            }
        }

        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = entry.name,
                    color = colors.tx,
                    style = VeloxType.body,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (entry.watched) {
                    Icon(Icons.Default.CheckCircle, contentDescription = null, tint = colors.lp, modifier = Modifier.size(15.dp))
                }
            }
            val caption = if (entry.isFolder) {
                formatFolderSummary(summary)
            } else {
                buildList {
                    entry.durationMs?.let { add(formatDuration(it, fmt)) }
                    entry.sizeBytes?.let { add(formatFileSize(it, fmt)) }
                }.joinToString(" · ")
            }
            if (caption.isNotEmpty()) {
                Text(caption, color = colors.t2, style = VeloxType.micro, maxLines = 1)
            }
            if (!entry.isFolder && entry.badges.isNotEmpty()) {
                val compact = remember(entry.badges) {
                    io.github.veloxmediastudio.velox.data.model.QualityBadgeRules.compact(entry.badges)
                }
                if (compact.isNotEmpty()) {
                    io.github.veloxmediastudio.velox.ui.components.QualityBadges(
                        badges = compact,
                        size = io.github.veloxmediastudio.velox.ui.components.QualityBadgeSize.Small,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                }
            }
        }

        Box {
            IconButton(onClick = { menuOpen = true }) {
                Icon(Icons.Default.MoreVert, contentDescription = stringResource(R.string.cd_more_actions), tint = colors.t2, modifier = Modifier.size(20.dp))
            }
            DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                if (entry.isFolder) {
                    DropdownMenuItem(
                        text = { Text(stringResource(if (entry.pinned) R.string.src_unpin_folder else R.string.src_pin_folder)) },
                        onClick = { menuOpen = false; onPinToggle() },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(if (entry.inLibrary == true) R.string.src_remove_from_library else R.string.src_add_to_library)) },
                        onClick = { menuOpen = false; onLibraryToggle() },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.src_rescan)) },
                        onClick = { menuOpen = false; onRescan() },
                    )
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.src_mark_all_watched)) },
                        onClick = { menuOpen = false; onMarkWatched(true) },
                    )
                } else {
                    if (entry.category == FileCategory.Video) {
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.play_from_beginning)) },
                            onClick = { menuOpen = false; onPlayFromStart() },
                        )
                        DropdownMenuItem(
                            text = { Text(stringResource(if (entry.watched) R.string.mark_unwatched else R.string.mark_watched)) },
                            onClick = { menuOpen = false; onMarkWatched(!entry.watched) },
                        )
                        if (entry.movieId != null) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.lib_details)) },
                                onClick = { menuOpen = false; onOpenMovie() },
                            )
                        }
                    }
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.more_file_info)) },
                        onClick = { menuOpen = false; onFileInfo() },
                    )
                }
            }
        }
    }
}

@Composable
private fun FolderGridItem(
    entry: FolderEntry,
    summary: FolderSummary?,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .aspectRatio(16f / 10f)
                .clip(VeloxShapes.thumb)
                .background(colors.sf),
            contentAlignment = Alignment.Center,
        ) {
            if (entry.isFolder) {
                Icon(Icons.Default.Folder, null, tint = if (entry.inLibrary == true) colors.lp else colors.t2, modifier = Modifier.size(36.dp))
            } else if (entry.thumbnail != null) {
                ArtImage(imageRef = entry.thumbnail, modifier = Modifier.fillMaxSize(), minWidthPx = 360)
            } else {
                Icon(Icons.Default.Movie, null, tint = colors.t2, modifier = Modifier.size(32.dp))
            }
        }
        Text(entry.name, color = colors.tx, style = VeloxType.small, maxLines = 2, overflow = TextOverflow.Ellipsis)
        if (entry.isFolder) {
            val sub = formatFolderSummary(summary)
            if (sub.isNotEmpty()) Text(sub, color = colors.t2, style = VeloxType.micro, maxLines = 1)
        } else if (entry.badges.isNotEmpty()) {
            val compact = remember(entry.badges) {
                io.github.veloxmediastudio.velox.data.model.QualityBadgeRules.compact(entry.badges)
            }
            if (compact.isNotEmpty()) {
                io.github.veloxmediastudio.velox.ui.components.QualityBadges(
                    badges = compact,
                    size = io.github.veloxmediastudio.velox.ui.components.QualityBadgeSize.Small,
                )
            }
        }
    }
}

@Composable
private fun formatFolderSummary(summary: FolderSummary?): String {
    if (summary == null) return ""
    if (summary.locked) return stringResource(R.string.src_summary_locked)
    val parts = buildList {
        if (summary.folderCount > 0L) add(stringResource(R.string.src_summary_folders, summary.folderCount.toInt()))
        if (summary.videoCount > 0L) add(stringResource(R.string.src_summary_videos, summary.videoCount.toInt()))
    }
    val base = parts.joinToString(" · ")
    return if (summary.over2000 && base.isNotEmpty()) "$base+" else base
}

@Composable
private fun FolderErrorView(
    error: SourceError,
    onRetry: () -> Unit,
    onOpenSettings: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val msg = when (error) {
        SourceError.WrongPassword -> stringResource(R.string.add_err_wrong_password)
        is SourceError.PermissionDenied -> stringResource(R.string.add_err_permission)
        SourceError.NotFound -> stringResource(R.string.add_err_not_found)
        is SourceError.CertificateUntrusted, is SourceError.CertificateChanged -> stringResource(R.string.src_state_cert)
        else -> stringResource(R.string.load_error)
    }
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Column(
            modifier = Modifier.padding(32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(msg, color = colors.tx, style = VeloxType.rowTitle)
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(
                    modifier = Modifier
                        .clip(VeloxShapes.pill)
                        .background(colors.lp)
                        .clickable(onClick = onRetry)
                        .padding(horizontal = 20.dp, vertical = 10.dp),
                ) {
                    Text(stringResource(R.string.retry), color = PlayInk, style = VeloxType.button)
                }
                if (error is SourceError.WrongPassword || error is SourceError.CertificateUntrusted || error is SourceError.CertificateChanged) {
                    Box(
                        modifier = Modifier
                            .clip(VeloxShapes.pill)
                            .background(colors.sf)
                            .clickable(onClick = onOpenSettings)
                            .padding(horizontal = 20.dp, vertical = 10.dp),
                    ) {
                        Text(stringResource(R.string.nav_settings), color = colors.tx, style = VeloxType.button)
                    }
                }
            }
        }
    }
}

@Composable
private fun UndoBannerBar(
    banner: UndoBanner,
    onUndo: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = LocalVeloxColors.current
    val text = when (banner.messageKey) {
        "folder_added_to_library" -> stringResource(R.string.src_toast_added_library)
        "folder_removed_from_library" -> stringResource(R.string.src_toast_removed_library)
        "marked_watched" -> stringResource(R.string.src_toast_marked_watched)
        "marked_unwatched" -> stringResource(R.string.src_toast_marked_unwatched)
        else -> banner.messageKey
    }
    GlassCard(strong = true, shape = VeloxShapes.pill, modifier = modifier) {
        Row(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(text, color = colors.tx, style = VeloxType.small)
            if (banner.undoAction != null) {
                Text(
                    text = stringResource(R.string.src_undo),
                    color = colors.lp,
                    style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                    modifier = Modifier.clickable(onClick = onUndo),
                )
            }
            Text("✕", color = colors.t2, style = VeloxType.small, modifier = Modifier.clickable(onClick = onDismiss))
        }
    }
}
