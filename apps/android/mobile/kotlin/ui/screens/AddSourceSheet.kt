package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import io.github.veloxmediastudio.velox.ui.components.ChevronRight
import androidx.compose.material.icons.filled.Close
import io.github.veloxmediastudio.velox.ui.components.Dns
import io.github.veloxmediastudio.velox.ui.components.Folder
import androidx.compose.material.icons.filled.Lock
import io.github.veloxmediastudio.velox.ui.components.VideoFile
import io.github.veloxmediastudio.velox.ui.components.Visibility
import io.github.veloxmediastudio.velox.ui.components.VisibilityOff
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.CertificatePrompt
import io.github.veloxmediastudio.velox.data.SetupStep
import io.github.veloxmediastudio.velox.data.SourceSetupModel
import io.github.veloxmediastudio.velox.data.SourceSetupUiState
import io.github.veloxmediastudio.velox.data.model.FolderKind
import io.github.veloxmediastudio.velox.data.model.SetupProblem
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceSetupRules
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.CircleIconButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxRadii
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

@Composable
fun AddSourceSheet(
    model: SourceSetupModel,
    onPickLocalFolder: () -> Unit,
    onOpenSingleFile: () -> Unit,
    onDismiss: () -> Unit,
    onSaved: (SourceItem?) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val state by model.state.collectAsStateWithLifecycle()

    LaunchedEffect(state.step) {
        if (state.step == SetupStep.Choose) model.startNearbyDiscovery()
        else model.stopNearbyDiscovery()
    }
    DisposableEffect(model) { onDispose { model.cleanup() } }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.g)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Column(Modifier.fillMaxSize()) {
            // Top bar
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                val showBack = when (state.step) {
                    SetupStep.Choose -> false
                    SetupStep.Form -> !state.isEditMode
                    SetupStep.Folders -> !state.isRepickMode
                    SetupStep.FolderBrowser -> true
                }
                if (showBack) {
                    BackButton(onClick = model::goBack)
                }
                Text(
                    text = when {
                        state.isEditMode -> stringResource(R.string.add_edit_title)
                        state.isRepickMode -> stringResource(R.string.add_repick_title)
                        else -> stringResource(R.string.add_title)
                    },
                    color = colors.tx,
                    style = VeloxType.sectionTitle,
                    modifier = Modifier.weight(1f),
                )
                CircleIconButton(
                    icon = Icons.Default.Close,
                    contentDescription = stringResource(R.string.cd_close),
                    onClick = onDismiss,
                )
            }

            when (state.step) {
                SetupStep.Choose -> ChooseStep(
                    state = state,
                    onPickNearby = model::pickNearby,
                    onPickLocalFolder = onPickLocalFolder,
                    onOpenForm = { model.goToForm(SourceKind.Smb) },
                    onOpenSingleFile = onOpenSingleFile,
                )
                SetupStep.Form -> FormStep(
                    state = state,
                    model = model,
                    onConnect = { model.connect(onEditSaved = onSaved) },
                )
                SetupStep.Folders -> FoldersStep(
                    state = state,
                    model = model,
                    onSave = { skip -> model.save(skipFolders = skip, onDone = onSaved) },
                )
                SetupStep.FolderBrowser -> FolderBrowserStep(
                    state = state,
                    model = model,
                )
            }
        }

        state.certificatePrompt?.let { prompt ->
            CertificateDialog(
                prompt = prompt,
                onTrust = { model.trustCertificateAndRetry(onSaved) },
                onDismiss = model::dismissCertificate,
            )
        }
    }
}

@Composable
private fun ChooseStep(
    state: SourceSetupUiState,
    onPickNearby: (io.github.veloxmediastudio.velox.data.model.NearbyServer) -> Unit,
    onPickLocalFolder: () -> Unit,
    onOpenForm: () -> Unit,
    onOpenSingleFile: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(stringResource(R.string.add_nearby), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            if (state.nearby.isEmpty()) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = colors.lp)
                    Text(stringResource(R.string.add_nearby_searching), color = colors.t2, style = VeloxType.small)
                }
            } else {
                Column {
                    state.nearby.forEachIndexed { idx, server ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable(role = Role.Button) { onPickNearby(server) }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Icon(Icons.Default.Dns, null, tint = colors.lp, modifier = Modifier.size(22.dp))
                            Column(Modifier.weight(1f)) {
                                Text(server.name, color = colors.tx, style = VeloxType.body)
                                Text(server.address ?: server.kind.name, color = colors.t2, style = VeloxType.micro)
                            }
                            if (server.alreadyAddedSourceId != null) {
                                Text(stringResource(R.string.add_already_added), color = colors.t2, style = VeloxType.micro)
                            } else {
                                Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                            }
                        }
                        if (idx < state.nearby.lastIndex) {
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                        }
                    }
                }
            }
        }

        Text(stringResource(R.string.add_manual), color = colors.t2, style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold))
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column {
                ChooseOptionRow(
                    icon = Icons.Default.Folder,
                    title = stringResource(R.string.first_run_local_folder),
                    subtitle = stringResource(R.string.first_run_local_folder_desc),
                    onClick = onPickLocalFolder,
                )
                Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                ChooseOptionRow(
                    icon = Icons.Default.Dns,
                    title = stringResource(R.string.first_run_network_share),
                    subtitle = stringResource(R.string.first_run_network_share_desc),
                    onClick = onOpenForm,
                )
                Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                ChooseOptionRow(
                    icon = Icons.Default.VideoFile,
                    title = stringResource(R.string.first_run_open_file),
                    subtitle = "",
                    onClick = onOpenSingleFile,
                )
            }
        }
    }
}

@Composable
private fun ChooseOptionRow(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    title: String,
    subtitle: String,
    onClick: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, tint = colors.lp, modifier = Modifier.size(22.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = colors.tx, style = VeloxType.body)
            if (subtitle.isNotEmpty()) Text(subtitle, color = colors.t2, style = VeloxType.micro)
        }
        Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
    }
}

@Composable
private fun FormStep(
    state: SourceSetupUiState,
    model: SourceSetupModel,
    onConnect: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    var showPassword by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        // SMB / WebDAV toggle
        if (!state.isEditMode) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(VeloxRadii.pill))
                    .background(colors.sf)
                    .padding(4.dp),
            ) {
                for (kind in SourceSetupRules.networkKinds) {
                    val selected = state.kind == kind
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .clip(RoundedCornerShape(VeloxRadii.pill))
                            .background(if (selected) colors.lp else Color.Transparent)
                            .clickable { model.setKind(kind) }
                            .padding(vertical = 10.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = stringResource(if (kind == SourceKind.Smb) R.string.add_smb else R.string.add_webdav),
                            color = if (selected) PlayInk else colors.tx,
                            style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                        )
                    }
                }
            }
        }

        OutlinedTextField(
            value = state.address,
            onValueChange = model::setAddress,
            label = { Text(stringResource(R.string.add_address)) },
            placeholder = {
                Text(
                    stringResource(
                        if (state.kind == SourceKind.Smb) R.string.add_address_hint_smb else R.string.add_address_hint_webdav,
                    ),
                )
            },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )

        if (state.isUnencryptedWarning) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Default.Warning, null, tint = Color(0xFFFFB340), modifier = Modifier.size(16.dp))
                Text(stringResource(R.string.add_unencrypted_warning), color = Color(0xFFFFB340), style = VeloxType.micro)
            }
        }

        OutlinedTextField(
            value = state.username,
            onValueChange = model::setUsername,
            label = { Text(stringResource(R.string.add_username)) },
            placeholder = if (state.kind == SourceKind.Smb) {
                { Text(stringResource(R.string.add_username_hint_smb)) }
            } else null,
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )

        OutlinedTextField(
            value = state.password,
            onValueChange = model::setPassword,
            label = {
                Text(stringResource(if (state.isEditMode) R.string.add_password_keep else R.string.add_password))
            },
            visualTransformation = if (showPassword) VisualTransformation.None else PasswordVisualTransformation(),
            trailingIcon = {
                IconButton(onClick = { showPassword = !showPassword }) {
                    Icon(if (showPassword) Icons.Default.VisibilityOff else Icons.Default.Visibility, null)
                }
            },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )

        Text(stringResource(R.string.add_keystore_note), color = colors.t2, style = VeloxType.micro)

        if (!state.isEditMode) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.add_check_on_open), color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                Switch(checked = state.checkOnOpen, onCheckedChange = model::setCheckOnOpen)
            }
        }

        state.problem?.let { prob ->
            Text(
                text = setupProblemText(prob),
                color = Color(0xFFFF453A),
                style = VeloxType.small,
            )
        }

        Row(
            modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (state.connecting) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(VeloxRadii.pill))
                        .background(colors.sf)
                        .clickable(onClick = model::cancelConnect)
                        .padding(vertical = 13.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(stringResource(R.string.add_cancel), color = colors.tx, style = VeloxType.button)
                }
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .clip(RoundedCornerShape(VeloxRadii.pill))
                    .background(if (state.address.isNotBlank() && !state.connecting) colors.lp else colors.on)
                    .clickable(enabled = state.address.isNotBlank() && !state.connecting, onClick = onConnect)
                    .padding(vertical = 13.dp),
                contentAlignment = Alignment.Center,
            ) {
                if (state.connecting) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = PlayInk)
                } else {
                    Text(
                        text = stringResource(if (state.isEditMode) R.string.add_save else R.string.add_connect),
                        color = PlayInk,
                        style = VeloxType.button,
                    )
                }
            }
        }
    }
}

@Composable
private fun FoldersStep(
    state: SourceSetupUiState,
    model: SourceSetupModel,
    onSave: (skipFolders: Boolean) -> Unit,
) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (!state.isRepickMode) {
            OutlinedTextField(
                value = state.sourceName,
                onValueChange = model::setSourceName,
                label = { Text(stringResource(R.string.add_source_name)) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        }

        Text(stringResource(R.string.add_pick_folders_hint), color = colors.t2, style = VeloxType.small)

        if (state.loadingSuggestions) {
            Box(Modifier.fillMaxWidth().padding(24.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = colors.lp)
            }
        } else {
            GlassCard(modifier = Modifier.fillMaxWidth()) {
                Column {
                    state.suggestions.forEachIndexed { idx, folder ->
                        val picked = state.picks.includes(folder.path)
                        val covered = state.picks.covering(folder.path) != null
                        val kind = state.folderKinds[folder.path] ?: folder.kind
                        var kindMenu by remember { mutableStateOf(false) }

                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable(enabled = !folder.locked && !covered) { model.toggleFolderPick(folder.path) }
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            if (folder.locked) {
                                Icon(Icons.Default.Lock, null, tint = colors.t3, modifier = Modifier.size(20.dp))
                            } else {
                                Checkbox(
                                    checked = picked,
                                    enabled = !covered,
                                    onCheckedChange = { model.toggleFolderPick(folder.path) },
                                )
                            }
                            Column(Modifier.weight(1f)) {
                                Text(folder.name, color = colors.tx, style = VeloxType.body)
                                if (folder.videoCount > 0L) {
                                    Text(stringResource(R.string.src_summary_videos, folder.videoCount.toInt()), color = colors.t2, style = VeloxType.micro)
                                }
                            }
                            if (picked && !covered) {
                                Box {
                                    Text(
                                        text = folderKindLabel(kind),
                                        color = colors.lp,
                                        style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(VeloxRadii.pill))
                                            .background(colors.g)
                                            .clickable { kindMenu = true }
                                            .padding(horizontal = 10.dp, vertical = 4.dp),
                                    )
                                    DropdownMenu(expanded = kindMenu, onDismissRequest = { kindMenu = false }) {
                                        for (k in FolderKind.entries) {
                                            DropdownMenuItem(
                                                text = { Text(folderKindLabel(k)) },
                                                onClick = { kindMenu = false; model.setFolderKind(folder.path, k) },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                        if (idx < state.suggestions.lastIndex) {
                            Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                        }
                    }
                    if (state.suggestions.isNotEmpty()) {
                        Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.hl))
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { model.openFolderBrowser("") }
                            .padding(horizontal = 16.dp, vertical = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(Icons.Default.Folder, null, tint = colors.lp, modifier = Modifier.size(20.dp))
                        Text(stringResource(R.string.add_browse_other_folder), color = colors.lp, style = VeloxType.body)
                    }
                }
            }
        }

        state.problem?.let { prob ->
            Text(setupProblemText(prob), color = Color(0xFFFF453A), style = VeloxType.small)
        }

        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (!state.isRepickMode) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .clip(RoundedCornerShape(VeloxRadii.pill))
                        .background(colors.sf)
                        .clickable(enabled = !state.saving) { onSave(true) }
                        .padding(vertical = 13.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(stringResource(R.string.add_skip_folders), color = colors.tx, style = VeloxType.button)
                }
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .clip(RoundedCornerShape(VeloxRadii.pill))
                    .background(colors.lp)
                    .clickable(enabled = !state.saving) { onSave(false) }
                    .padding(vertical = 13.dp),
                contentAlignment = Alignment.Center,
            ) {
                if (state.saving) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = PlayInk)
                } else {
                    Text(
                        text = stringResource(if (state.isRepickMode) R.string.add_save else R.string.add_start_scan),
                        color = PlayInk,
                        style = VeloxType.button,
                    )
                }
            }
        }
    }
}

@Composable
private fun FolderBrowserStep(
    state: SourceSetupUiState,
    model: SourceSetupModel,
) {
    val colors = LocalVeloxColors.current
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp)) {
        Text(
            text = "/${state.browserPath}",
            color = colors.t2,
            style = VeloxType.micro,
            modifier = Modifier.padding(bottom = 8.dp),
        )
        if (state.browserLoading) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = colors.lp)
            }
        } else {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                for (entry in state.browserEntries) {
                    val picked = state.picks.includes(entry.path)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { model.openFolderBrowser(entry.path) }
                            .padding(vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Checkbox(
                            checked = picked,
                            onCheckedChange = { model.toggleFolderPick(entry.path) },
                        )
                        Icon(Icons.Default.Folder, null, tint = colors.lp, modifier = Modifier.size(20.dp))
                        Text(entry.name, color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                        Icon(Icons.Default.ChevronRight, null, tint = colors.t3, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
}

@Composable
fun CertificateDialog(
    prompt: CertificatePrompt,
    onTrust: () -> Unit,
    onDismiss: () -> Unit,
) {
    val cert = prompt.certificate
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                stringResource(
                    if (prompt.changed) R.string.add_cert_changed_title else R.string.add_cert_title,
                ),
            )
        },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (prompt.changed) {
                    Text(stringResource(R.string.add_cert_changed_warning), color = Color(0xFFFF453A), style = VeloxType.small)
                }
                Text(cert.subject, style = VeloxType.body.copy(fontWeight = FontWeight.Medium))
                Text(stringResource(R.string.add_cert_valid, cert.notBefore, cert.notAfter), style = VeloxType.micro)
                Text(stringResource(R.string.add_cert_fingerprint), style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold))
                Text(
                    text = SourceSetupRules.groupedFingerprint(cert.sha256),
                    style = VeloxType.micro.copy(fontFamily = FontFamily.Monospace),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = onTrust) {
                Text(stringResource(R.string.add_cert_trust))
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.add_cancel))
            }
        },
    )
}

@Composable
private fun folderKindLabel(kind: FolderKind): String = when (kind) {
    FolderKind.Auto -> stringResource(R.string.add_kind_auto)
    FolderKind.Movie -> stringResource(R.string.add_kind_movies)
    FolderKind.Show -> stringResource(R.string.add_kind_shows)
}

@Composable
private fun setupProblemText(problem: SetupProblem): String = when (problem) {
    is SetupProblem.Unreachable -> stringResource(R.string.add_err_unreachable, problem.address)
    SetupProblem.NoLocalNetwork -> stringResource(R.string.add_err_failed)
    SetupProblem.WrongPassword -> stringResource(R.string.add_err_wrong_password)
    is SetupProblem.NotAServer -> stringResource(R.string.add_err_not_server)
    is SetupProblem.InvalidAddress -> stringResource(R.string.add_err_invalid_address)
    SetupProblem.PermissionDenied -> stringResource(R.string.add_err_permission)
    SetupProblem.FolderNotFound -> stringResource(R.string.add_err_not_found)
    SetupProblem.ShareListingDenied -> stringResource(R.string.add_err_share_listing)
    is SetupProblem.AlreadyAdded -> stringResource(R.string.add_err_already_added)
    SetupProblem.Keychain -> stringResource(R.string.add_err_keychain)
    SetupProblem.Storage -> stringResource(R.string.add_err_storage)
    SetupProblem.ConnectFailed, SetupProblem.SaveFailed -> stringResource(R.string.add_err_failed)
}
