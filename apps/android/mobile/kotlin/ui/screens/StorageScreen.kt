package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.model.EmptyPreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.PreviewCacheClient
import io.github.veloxmediastudio.velox.data.model.StorageClient
import io.github.veloxmediastudio.velox.data.model.StorageItem
import io.github.veloxmediastudio.velox.data.model.StorageKind
import io.github.veloxmediastudio.velox.data.model.StorageRules
import io.github.veloxmediastudio.velox.data.model.StorageUsage
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.format.FormatStrings
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxColors
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

private val Destructive = Color(0xFFFF453A)
private val DatabaseBlue = Color(0xFF7FB2FF)

/** Sizes in one column line up digit for digit. */
private val Sizes = VeloxType.small.copy(fontFeatureSettings = "tnum")

/** The same colour for a kind in the bar and beside its row, as in design/ui.html. */
private fun StorageKind.color(colors: VeloxColors): Color = when (this) {
    StorageKind.App -> Color(0xFF8B8780)
    StorageKind.Database -> DatabaseBlue
    StorageKind.Images -> colors.lpf
    StorageKind.FolderListings -> Color(0xFF8FD6A5)
    StorageKind.Previews -> Color(0xFFC9A0FF)
    StorageKind.Subtitles -> Color(0xFFFF9F8A)
    StorageKind.Documents -> Color(0xFF6FD3D0)
    StorageKind.Other -> Color(0xFF6F6B64)
}

private fun StorageKind.label(): Int = when (this) {
    StorageKind.App -> R.string.settings_storage_kind_app
    StorageKind.Database -> R.string.settings_storage_kind_database
    StorageKind.Images -> R.string.settings_storage_kind_images
    StorageKind.FolderListings -> R.string.settings_storage_kind_folders
    StorageKind.Previews -> R.string.settings_storage_kind_previews
    StorageKind.Subtitles -> R.string.settings_storage_kind_subtitles
    StorageKind.Documents -> R.string.settings_storage_kind_documents
    StorageKind.Other -> R.string.settings_storage_kind_other
}

/** Everything the app keeps on this device, by kind, and what fills the database. */
@Composable
fun StorageScreen(
    storage: StorageClient,
    imageCache: ImageCacheClient,
    previewCache: PreviewCacheClient = EmptyPreviewCacheClient,
    onBack: () -> Unit,
    onClearedImages: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    var usage by remember { mutableStateOf<StorageUsage?>(null) }
    var failed by remember { mutableStateOf(false) }
    // Bumped after a clear, to measure again.
    var generation by remember { mutableIntStateOf(0) }
    var confirming by remember { mutableStateOf<StorageKind?>(null) }
    var clearing by remember { mutableStateOf<StorageKind?>(null) }

    LaunchedEffect(generation) {
        runCatching { storage.usage() }
            .onSuccess { usage = it; failed = false }
            .onFailure { failed = true }
    }
    LaunchedEffect(clearing) {
        val kind = clearing ?: return@LaunchedEffect
        runCatching {
            when (kind) {
                StorageKind.Images -> imageCache.clear().also { onClearedImages() }
                StorageKind.Previews -> previewCache.clear()
                else -> Unit
            }
        }
        clearing = null
        generation++
    }

    Column(Modifier.fillMaxSize().background(colors.g).statusBarsPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            BackButton(onClick = onBack)
            Text(stringResource(R.string.settings_storage), color = colors.tx, style = VeloxType.sectionTitle)
        }

        LazyColumn(
            modifier = Modifier.testTag("storageList"),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 80.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            val current = usage
            item(key = "total") { TotalCard(current, failed, fmt) }
            if (current != null) {
                item(key = "kinds") {
                    GlassCard(modifier = Modifier.fillMaxWidth()) {
                        Column {
                            StorageRules.shown(current).forEachIndexed { index, item ->
                                if (index > 0) Divider()
                                KindRow(
                                    item = item,
                                    fmt = fmt,
                                    busy = clearing == item.kind,
                                    onClear = if (StorageRules.clearable(item.kind) && item.bytes > 0) {
                                        { confirming = item.kind }
                                    } else {
                                        null
                                    },
                                )
                            }
                        }
                    }
                }
                item(key = "database") { DatabaseSection(current, fmt) }
            }
            item(key = "footer") {
                Text(
                    stringResource(R.string.settings_storage_footer),
                    color = colors.t2,
                    style = VeloxType.micro,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
            }
        }
    }

    confirming?.let { kind ->
        val (title, text) = if (kind == StorageKind.Images) {
            R.string.settings_clear_cache to R.string.settings_clear_cache_confirm
        } else {
            R.string.settings_preview_clear_title to R.string.settings_preview_clear_text
        }
        AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text(stringResource(title)) },
            text = { Text(stringResource(text)) },
            confirmButton = {
                TextButton(onClick = { confirming = null; clearing = kind }) {
                    Text(stringResource(R.string.settings_clear_cache), color = Destructive)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirming = null }) { Text(stringResource(R.string.add_cancel)) }
            },
        )
    }
}

@Composable
private fun TotalCard(usage: StorageUsage?, failed: Boolean, fmt: FormatStrings) {
    val colors = LocalVeloxColors.current
    GlassCard(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.settings_storage_total), color = colors.dm, style = VeloxType.small)
            Text(
                text = when {
                    usage != null -> formatFileSize(usage.totalBytes, fmt)
                    failed -> stringResource(R.string.settings_storage_db_unreadable)
                    else -> stringResource(R.string.settings_storage_measuring)
                },
                color = colors.tx,
                style = VeloxType.sectionTitle,
                modifier = Modifier.testTag("storageTotal"),
            )
            Row(
                Modifier.fillMaxWidth().height(10.dp).clip(RoundedCornerShape(5.dp)).background(colors.rs),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                val total = usage?.totalBytes ?: 0L
                if (usage != null && total > 0) {
                    for (item in usage.items) {
                        if (item.bytes <= 0) continue
                        // A sliver for anything at all, so small kinds still show.
                        val share = (item.bytes.toFloat() / total).coerceAtLeast(0.006f)
                        Box(Modifier.weight(share).fillMaxSize().background(item.kind.color(colors)))
                    }
                }
            }
        }
    }
}

@Composable
private fun KindRow(item: StorageItem, fmt: FormatStrings, busy: Boolean, onClear: (() -> Unit)?) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 13.dp).testTag("storage-${item.kind.name}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(13.dp),
    ) {
        Box(Modifier.size(10.dp).clip(CircleShape).background(item.kind.color(colors)))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(item.kind.label()), color = colors.tx, style = VeloxType.body)
            val files = item.files.toInt()
            Text(
                when {
                    files == 0 -> stringResource(R.string.settings_storage_empty)
                    files == 1 -> stringResource(R.string.settings_storage_files_one, files)
                    else -> stringResource(R.string.settings_storage_files, files)
                },
                color = colors.dm,
                style = VeloxType.micro,
            )
        }
        // The clear action sits under the size, so every size stays on the same right edge.
        Column(horizontalAlignment = Alignment.End) {
            Text(formatFileSize(item.bytes, fmt), color = colors.dm, style = Sizes)
            if (onClear != null) {
                Text(
                    text = stringResource(R.string.settings_clear_cache),
                    color = if (busy) colors.t3 else colors.lpt,
                    style = VeloxType.micro,
                    modifier = Modifier
                        .testTag("storageClear-${item.kind.name}")
                        .clickable(enabled = !busy, onClick = onClear)
                        .padding(top = 2.dp),
                )
            }
        }
    }
}

@Composable
private fun DatabaseSection(usage: StorageUsage, fmt: FormatStrings) {
    val colors = LocalVeloxColors.current
    val db = usage.database
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        GroupTitle(stringResource(R.string.settings_storage_kind_database))
        GlassCard(modifier = Modifier.fillMaxWidth()) {
            Column {
                ValueRow(stringResource(R.string.settings_storage_db_data), formatFileSize((db.fileBytes - db.freeBytes).coerceAtLeast(0), fmt))
                Divider()
                ValueRow(
                    stringResource(R.string.settings_storage_db_free),
                    formatFileSize(db.freeBytes, fmt),
                    detail = stringResource(R.string.settings_storage_db_free_detail),
                )
                Divider()
                ValueRow(stringResource(R.string.settings_storage_db_wal), formatFileSize(db.walBytes, fmt))
                if (db.otherBytes > 0) {
                    Divider()
                    ValueRow(stringResource(R.string.settings_storage_db_shared), formatFileSize(db.otherBytes, fmt))
                }
            }
        }
        if (db.unreadable) {
            Text(stringResource(R.string.settings_storage_db_unreadable), color = colors.t2, style = VeloxType.micro)
        }
        val (named, rest) = StorageRules.tables(db)
        if (named.isNotEmpty()) {
            GroupTitle(stringResource(R.string.settings_storage_db_tables), Modifier.padding(top = 18.dp))
            GlassCard(modifier = Modifier.fillMaxWidth()) {
                Column {
                    named.forEachIndexed { index, table ->
                        if (index > 0) Divider()
                        TableRow(table.name, formatFileSize(table.bytes, fmt), share = table.bytes.toFloat() / named.first().bytes.coerceAtLeast(1))
                    }
                    if (rest != null) {
                        Divider()
                        ValueRow(stringResource(R.string.settings_storage_db_more_tables, rest.first), formatFileSize(rest.second, fmt))
                    }
                }
            }
        }
    }
}

@Composable
private fun ValueRow(title: String, value: String, detail: String? = null) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                title,
                color = colors.tx,
                style = VeloxType.body,
            )
            if (detail != null) Text(detail, color = colors.dm, style = VeloxType.micro)
        }
        Text(value, color = colors.dm, style = Sizes)
    }
}

/** A table name with a bar for its size against the largest table. */
@Composable
private fun TableRow(name: String, value: String, share: Float) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(13.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(name, color = colors.tx, style = VeloxType.small.copy(fontFamily = FontFamily.Monospace))
            Box(Modifier.padding(top = 7.dp).fillMaxWidth().height(4.dp).clip(RoundedCornerShape(2.dp)).background(colors.rs)) {
                Box(Modifier.fillMaxWidth(share.coerceIn(0.02f, 1f)).fillMaxHeight().background(DatabaseBlue))
            }
        }
        Text(value, color = colors.dm, style = Sizes)
    }
}

@Composable
private fun GroupTitle(text: String, modifier: Modifier = Modifier) {
    Text(
        text,
        color = LocalVeloxColors.current.tx,
        style = VeloxType.body.copy(fontWeight = FontWeight.SemiBold),
        modifier = modifier.padding(horizontal = 4.dp),
    )
}

@Composable
private fun Divider() {
    Box(Modifier.fillMaxWidth().height(0.5.dp).background(LocalVeloxColors.current.hl))
}
