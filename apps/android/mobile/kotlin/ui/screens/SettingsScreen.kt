package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import io.github.veloxmediastudio.velox.ui.components.ChevronRight
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.veloxmediastudio.velox.BuildConfig
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.CertificatePrompt
import io.github.veloxmediastudio.velox.data.SourcesSession
import io.github.veloxmediastudio.velox.data.model.AppearanceChoice
import io.github.veloxmediastudio.velox.data.model.EmptyPreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.EmptyStorageClient
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.LibraryFolderRule
import io.github.veloxmediastudio.velox.data.model.LibraryRules
import io.github.veloxmediastudio.velox.data.model.PosterBadgeChoice
import io.github.veloxmediastudio.velox.data.model.PreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceProblem
import io.github.veloxmediastudio.velox.data.model.SourceState
import io.github.veloxmediastudio.velox.data.model.StorageClient
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxType
import kotlinx.coroutines.launch

@Composable
fun SettingsScreen(
    appearance: AppearanceChoice,
    onSelectAppearance: (AppearanceChoice) -> Unit,
    posterBadges: PosterBadgeChoice = PosterBadgeChoice.Off,
    onSelectPosterBadges: (PosterBadgeChoice) -> Unit = {},
    scrubPictures: Boolean = true,
    onToggleScrubPictures: (Boolean) -> Unit = {},
    imageCache: ImageCacheClient,
    previewCache: PreviewCacheClient = EmptyPreviewCacheClient,
    sourcesSession: SourcesSession,
    onBack: () -> Unit,
    onAddSource: () -> Unit,
    onOpenSourceDetail: (Long) -> Unit,
    onClearedCache: () -> Unit,
    onOpenStorage: () -> Unit = {},
    storage: StorageClient = EmptyStorageClient,
) {
    val colors = LocalVeloxColors.current
    val scope = rememberCoroutineScope()
    val fmt = rememberFormatStrings()
    val sourcesState by sourcesSession.state.collectAsStateWithLifecycle()
    var cacheBytes by remember { mutableStateOf<Long?>(null) }
    var previewBytes by remember { mutableStateOf<Long?>(null) }
    var confirmClearCache by remember { mutableStateOf(false) }
    var confirmClearPreview by remember { mutableStateOf(false) }
    var posterBadgeMenuOpen by remember { mutableStateOf(false) }
    var storageBytes by remember { mutableStateOf<Long?>(null) }

    LaunchedEffect(Unit) {
        cacheBytes = runCatching { imageCache.size() }.getOrDefault(0L)
        previewBytes = runCatching { previewCache.size() }.getOrDefault(0L)
        storageBytes = runCatching { storage.usage().totalBytes }.getOrNull()
    }

    Column(Modifier.fillMaxSize().background(colors.g).statusBarsPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            BackButton(onClick = onBack)
            Text(stringResource(R.string.settings_title), color = colors.tx, style = VeloxType.sectionTitle)
        }

        LazyColumn(
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 80.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            // Appearance
            item(key = "appearance") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.settings_appearance), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Row(Modifier.fillMaxWidth().padding(6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            val options = listOf(
                                AppearanceChoice.System to R.string.settings_theme_system,
                                AppearanceChoice.Light to R.string.settings_theme_light,
                                AppearanceChoice.Dark to R.string.settings_theme_dark,
                            )
                            for ((choice, labelRes) in options) {
                                val selected = appearance == choice
                                Box(
                                    modifier = Modifier
                                        .weight(1f)
                                        .clip(RoundedCornerShape(VeloxRadii.thumb))
                                        .background(if (selected) colors.lp else Color.Transparent)
                                        .clickable { onSelectAppearance(choice) }
                                        .padding(vertical = 10.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        text = stringResource(labelRes),
                                        color = if (selected) PlayInk else colors.tx,
                                        style = VeloxType.small.copy(fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal),
                                    )
                                }
                            }
                        }
                    }
                }
            }

            // Playback
            item(key = "playback") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.settings_playback), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                                Text(stringResource(R.string.settings_scrub_preview), color = colors.tx, style = VeloxType.body)
                                Text(stringResource(R.string.settings_scrub_preview_detail), color = colors.t2, style = VeloxType.micro)
                            }
                            Switch(
                                checked = scrubPictures,
                                onCheckedChange = onToggleScrubPictures,
                            )
                        }
                    }
                }
            }

            // Library / Poster Badges, Image Cache & Preview Pictures
            item(key = "library-cache") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.settings_library), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            Box {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(role = Role.Button) { posterBadgeMenuOpen = true }
                                        .padding(horizontal = 16.dp, vertical = 14.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Text(
                                        text = stringResource(R.string.settings_poster_badges),
                                        color = colors.tx,
                                        style = VeloxType.body,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Text(
                                        text = stringResource(
                                            if (posterBadges == PosterBadgeChoice.UhdAndHdr) R.string.settings_poster_badges_uhd_hdr
                                            else R.string.settings_poster_badges_off,
                                        ),
                                        color = colors.t2,
                                        style = VeloxType.small,
                                    )
                                    Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                                }
                                androidx.compose.material3.DropdownMenu(
                                    expanded = posterBadgeMenuOpen,
                                    onDismissRequest = { posterBadgeMenuOpen = false },
                                ) {
                                    androidx.compose.material3.DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = stringResource(R.string.settings_poster_badges_off),
                                                fontWeight = if (posterBadges == PosterBadgeChoice.Off) FontWeight.Bold else FontWeight.Normal,
                                            )
                                        },
                                        onClick = {
                                            posterBadgeMenuOpen = false
                                            onSelectPosterBadges(PosterBadgeChoice.Off)
                                        },
                                    )
                                    androidx.compose.material3.DropdownMenuItem(
                                        text = {
                                            Text(
                                                text = stringResource(R.string.settings_poster_badges_uhd_hdr),
                                                fontWeight = if (posterBadges == PosterBadgeChoice.UhdAndHdr) FontWeight.Bold else FontWeight.Normal,
                                            )
                                        },
                                        onClick = {
                                            posterBadgeMenuOpen = false
                                            onSelectPosterBadges(PosterBadgeChoice.UhdAndHdr)
                                        },
                                    )
                                }
                            }
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text(stringResource(R.string.settings_image_cache), color = colors.tx, style = VeloxType.body)
                                    val sizeLabel = cacheBytes?.let { formatFileSize(it, fmt) } ?: "…"
                                    Text(sizeLabel, color = colors.t2, style = VeloxType.micro)
                                }
                                Text(
                                    text = stringResource(R.string.settings_clear_cache),
                                    color = Color(0xFFFF453A),
                                    style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                                    modifier = Modifier.clickable { confirmClearCache = true },
                                )
                            }
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text(stringResource(R.string.settings_preview_cache), color = colors.tx, style = VeloxType.body)
                                    val sizeLabel = previewBytes?.let { formatFileSize(it, fmt) } ?: "…"
                                    Text(sizeLabel, color = colors.t2, style = VeloxType.micro)
                                }
                                Text(
                                    text = stringResource(R.string.settings_clear_cache),
                                    color = Color(0xFFFF453A),
                                    style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                                    modifier = Modifier.clickable { confirmClearPreview = true },
                                )
                            }
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button, onClick = onOpenStorage)
                                    .padding(horizontal = 16.dp, vertical = 14.dp)
                                    .testTag("settingsStorage"),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Text(
                                    text = stringResource(R.string.settings_storage),
                                    color = colors.tx,
                                    style = VeloxType.body,
                                    modifier = Modifier.weight(1f),
                                )
                                storageBytes?.let {
                                    Text(formatFileSize(it, fmt), color = colors.t2, style = VeloxType.small)
                                }
                                Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                            }
                        }
                    }
                }
            }

            // Sources
            item(key = "sources") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.settings_sources), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            sourcesState.sources.forEachIndexed { idx, src ->
                                val statusColor = when (src.state) {
                                    SourceState.Online -> Color(0xFF34C759)
                                    SourceState.Connecting -> colors.lp
                                    SourceState.Unknown -> colors.t3
                                    else -> Color(0xFFFF453A)
                                }
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(role = Role.Button) { onOpenSourceDetail(src.id) }
                                        .padding(horizontal = 16.dp, vertical = 13.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Box(Modifier.size(8.dp).clip(CircleShape).background(statusColor))
                                    Column(Modifier.weight(1f)) {
                                        Text(src.name, color = colors.tx, style = VeloxType.body)
                                        Text(sourceStatusLabel(src, sourcesState.scans[src.id]), color = colors.t2, style = VeloxType.micro)
                                    }
                                    Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                                }
                                Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(role = Role.Button, onClick = onAddSource)
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Icon(Icons.Default.Add, null, tint = colors.lpt, modifier = Modifier.size(20.dp))
                                Text(stringResource(R.string.src_add_source), color = colors.lpt, style = VeloxType.body)
                            }
                        }
                    }
                }
            }

            // About
            item(key = "about") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.settings_about), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                Text(stringResource(R.string.settings_version), color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                                Text(BuildConfig.VERSION_NAME, color = colors.t2, style = VeloxType.body)
                            }
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            Text(stringResource(R.string.settings_tmdb_notice), color = colors.t2, style = VeloxType.micro)
                        }
                    }
                }
            }
        }
    }

    if (confirmClearCache) {
        AlertDialog(
            onDismissRequest = { confirmClearCache = false },
            title = { Text(stringResource(R.string.settings_clear_cache)) },
            text = { Text(stringResource(R.string.settings_clear_cache_confirm)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmClearCache = false
                        scope.launch {
                            runCatching { imageCache.clear() }
                            cacheBytes = runCatching { imageCache.size() }.getOrDefault(0L)
                            onClearedCache()
                        }
                    },
                ) { Text(stringResource(R.string.settings_clear_cache), color = Color(0xFFFF453A)) }
            },
            dismissButton = {
                TextButton(onClick = { confirmClearCache = false }) { Text(stringResource(R.string.add_cancel)) }
            },
        )
    }

    if (confirmClearPreview) {
        AlertDialog(
            onDismissRequest = { confirmClearPreview = false },
            title = { Text(stringResource(R.string.settings_preview_clear_title)) },
            text = { Text(stringResource(R.string.settings_preview_clear_text)) },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmClearPreview = false
                        scope.launch {
                            runCatching { previewCache.clear() }
                            previewBytes = runCatching { previewCache.size() }.getOrDefault(0L)
                        }
                    },
                ) { Text(stringResource(R.string.settings_clear_cache), color = Color(0xFFFF453A)) }
            },
            dismissButton = {
                TextButton(onClick = { confirmClearPreview = false }) { Text(stringResource(R.string.add_cancel)) }
            },
        )
    }
}

@Composable
fun SourceDetailScreen(
    sourceId: Long,
    session: SourcesSession,
    onBack: () -> Unit,
    onEditConnection: (SourceItem) -> Unit,
    onRepickFolders: (SourceItem) -> Unit,
    onRelocateLocalFolder: (SourceItem) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val scope = rememberCoroutineScope()
    val state by session.state.collectAsStateWithLifecycle()
    val source = state.sources.firstOrNull { it.id == sourceId }
    val scan = state.scans[sourceId]

    var rules by remember { mutableStateOf<List<LibraryFolderRule>>(emptyList()) }
    var renameDialog by remember { mutableStateOf(false) }
    var renameInput by remember { mutableStateOf("") }
    var removeDialog by remember { mutableStateOf(false) }
    var certPrompt by remember { mutableStateOf<CertificatePrompt?>(null) }

    LaunchedEffect(sourceId, state.sources) {
        rules = runCatching { session.client.listLibraryFolders(sourceId) }.getOrDefault(emptyList())
    }

    if (source == null) {
        LaunchedEffect(Unit) { onBack() }
        return
    }

    val problem = SourceProblem.from(source)
    val includedRules = LibraryRules.included(rules)
    val isScanning = scan != null && !scan.phase.isFinal

    Column(Modifier.fillMaxSize().background(colors.g).statusBarsPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            BackButton(onClick = onBack)
            Text(source.name, color = colors.tx, style = VeloxType.sectionTitle, modifier = Modifier.weight(1f))
        }

        LazyColumn(
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 80.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            // Contextual Problem Banner
            if (problem != null) {
                item(key = "problem") {
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Icon(Icons.Default.Warning, null, tint = Color(0xFFFF453A), modifier = Modifier.size(20.dp))
                            Text(sourceStatusLabel(source), color = colors.tx, style = VeloxType.small, modifier = Modifier.weight(1f))
                            val (btnText, btnAction) = when (problem) {
                                SourceProblem.Offline -> stringResource(R.string.reconnect) to { session.reconnect(source.id) }
                                SourceProblem.WrongPassword -> stringResource(R.string.src_detail_edit_connection) to { onEditConnection(source) }
                                is SourceProblem.CertificateUntrusted -> stringResource(R.string.src_detail_trust_cert) to {
                                    certPrompt = CertificatePrompt.Untrusted(problem.certificate)
                                }
                                is SourceProblem.CertificateChanged -> stringResource(R.string.src_detail_trust_cert) to {
                                    certPrompt = CertificatePrompt.Changed(emptyList(), problem.certificate)
                                }
                                SourceProblem.FolderGone -> stringResource(R.string.src_detail_relocate) to { onRelocateLocalFolder(source) }
                                SourceProblem.Keychain -> stringResource(R.string.retry) to { session.reconnect(source.id) }
                            }
                            Text(
                                text = btnText,
                                color = colors.lpt,
                                style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                                modifier = Modifier.clickable(onClick = btnAction),
                            )
                        }
                    }
                }
            }

            // Connection section
            item(key = "connection") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.src_detail_connection), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { renameInput = source.name; renameDialog = true }
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(stringResource(R.string.src_detail_rename), color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                                Text(source.name, color = colors.t2, style = VeloxType.small)
                            }
                            if (source.kind != SourceKind.Local) {
                                Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { onEditConnection(source) }
                                        .padding(horizontal = 16.dp, vertical = 14.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(Modifier.weight(1f)) {
                                        Text(stringResource(R.string.src_detail_edit_connection), color = colors.tx, style = VeloxType.body)
                                        Text(source.displayAddress, color = colors.t2, style = VeloxType.micro)
                                    }
                                    Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                                }
                            }
                        }
                    }
                }
            }

            // Library folders section
            item(key = "folders") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.src_detail_library_folders), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            includedRules.forEach { rule ->
                                Row(
                                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(rule.path.ifEmpty { "/" }, color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                                    Text(rule.kind.name, color = colors.t2, style = VeloxType.micro)
                                }
                                Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { onRepickFolders(source) }
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(stringResource(R.string.src_detail_change_folders), color = colors.lpt, style = VeloxType.body, modifier = Modifier.weight(1f))
                                Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                            }
                        }
                    }
                }
            }

            // Scanning section
            item(key = "scanning") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(stringResource(R.string.src_detail_scanning), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(stringResource(R.string.add_check_on_open), color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                                Switch(
                                    checked = source.checkOnOpen,
                                    onCheckedChange = { checked ->
                                        scope.launch {
                                            runCatching { session.client.setCheckOnOpen(source.id, checked) }
                                            session.refresh()
                                        }
                                    },
                                )
                            }
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable {
                                        if (isScanning) session.cancelScan(source.id)
                                        else session.startScan(source.id)
                                    }
                                    .padding(horizontal = 16.dp, vertical = 14.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = stringResource(if (isScanning) R.string.src_detail_stop_scan else R.string.src_detail_scan_now),
                                    color = if (isScanning) Color(0xFFFF453A) else colors.lp,
                                    style = VeloxType.body,
                                )
                            }
                        }
                    }
                }
            }

            // Remove source
            item(key = "remove") {
                GlassCard(modifier = Modifier.fillMaxWidth()) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { removeDialog = true }
                            .padding(vertical = 14.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = stringResource(R.string.src_detail_remove),
                            color = Color(0xFFFF453A),
                            style = VeloxType.body.copy(fontWeight = FontWeight.SemiBold),
                        )
                    }
                }
            }
        }
    }

    if (renameDialog) {
        AlertDialog(
            onDismissRequest = { renameDialog = false },
            title = { Text(stringResource(R.string.src_detail_rename)) },
            text = {
                OutlinedTextField(
                    value = renameInput,
                    onValueChange = { renameInput = it },
                    singleLine = true,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val trimmed = renameInput.trim()
                        renameDialog = false
                        if (trimmed.isNotEmpty()) {
                            scope.launch {
                                runCatching { session.client.rename(source.id, trimmed) }
                                session.refresh()
                            }
                        }
                    },
                ) { Text(stringResource(R.string.add_save)) }
            },
            dismissButton = {
                TextButton(onClick = { renameDialog = false }) { Text(stringResource(R.string.add_cancel)) }
            },
        )
    }

    if (removeDialog) {
        AlertDialog(
            onDismissRequest = { removeDialog = false },
            title = { Text(stringResource(R.string.src_detail_remove)) },
            text = { Text(stringResource(R.string.src_detail_remove_confirm, source.name, source.libraryItemCount.toInt())) },
            confirmButton = {
                TextButton(
                    onClick = {
                        removeDialog = false
                        scope.launch {
                            runCatching { session.removeSource(source.id) }
                            onBack()
                        }
                    },
                ) { Text(stringResource(R.string.src_detail_remove), color = Color(0xFFFF453A)) }
            },
            dismissButton = {
                TextButton(onClick = { removeDialog = false }) { Text(stringResource(R.string.add_cancel)) }
            },
        )
    }

    certPrompt?.let { prompt ->
        CertificateDialog(
            prompt = prompt,
            onTrust = {
                certPrompt = null
                scope.launch {
                    runCatching {
                        session.client.trustCertificate(source.id, prompt.certificate.sha256)
                        session.client.check(source.id)
                    }
                    session.refresh()
                }
            },
            onDismiss = { certPrompt = null },
        )
    }
}
