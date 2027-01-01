package io.github.veloxmediastudio.velox.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import io.github.veloxmediastudio.velox.ui.components.Folder
import io.github.veloxmediastudio.velox.ui.components.History
import io.github.veloxmediastudio.velox.ui.components.Movie
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.veloxmediastudio.velox.R
import io.github.veloxmediastudio.velox.data.SearchModel
import io.github.veloxmediastudio.velox.data.model.FolderRef
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.SearchEpisode
import io.github.veloxmediastudio.velox.data.model.SearchFile
import io.github.veloxmediastudio.velox.data.model.SearchMedia
import io.github.veloxmediastudio.velox.data.model.SearchPerson
import io.github.veloxmediastudio.velox.data.model.SearchResults
import io.github.veloxmediastudio.velox.data.model.SearchSection
import io.github.veloxmediastudio.velox.ui.components.ArtImage
import io.github.veloxmediastudio.velox.ui.components.BackButton
import io.github.veloxmediastudio.velox.ui.components.GlassCard
import io.github.veloxmediastudio.velox.ui.format.formatFileSize
import io.github.veloxmediastudio.velox.ui.format.rememberFormatStrings
import io.github.veloxmediastudio.velox.ui.theme.LocalVeloxColors
import io.github.veloxmediastudio.velox.ui.theme.PlayInk
import io.github.veloxmediastudio.velox.ui.theme.VeloxShapes
import io.github.veloxmediastudio.velox.ui.theme.VeloxType

@Composable
fun SearchScreen(
    model: SearchModel,
    onOpenMovie: (Long) -> Unit,
    onOpenShow: (Long, focusEpisodeId: Long?) -> Unit,
    onOpenFolder: (FolderRef) -> Unit,
    onPlayFile: (SearchFile) -> Unit,
    onOpenPerson: (SearchPerson) -> Unit,
    onExpandSection: (SearchSection) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val state by model.state.collectAsStateWithLifecycle()

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.g)
            .statusBarsPadding(),
    ) {
        Text(
            text = stringResource(R.string.search_title),
            color = colors.tx,
            style = VeloxType.pageTitle,
            modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 10.dp),
        )

        OutlinedTextField(
            value = state.query,
            onValueChange = model::setQuery,
            placeholder = { Text(stringResource(R.string.search_placeholder)) },
            leadingIcon = { Icon(Icons.Default.Search, contentDescription = null) },
            trailingIcon = {
                if (state.query.isNotEmpty()) {
                    IconButton(onClick = { model.setQuery("") }) {
                        Icon(Icons.Default.Close, contentDescription = stringResource(R.string.cd_close))
                    }
                }
            },
            singleLine = true,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { model.submit() }),
            shape = VeloxShapes.pill,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        )

        // Active folder scope chip
        state.scope?.let { scope ->
            Row(
                modifier = Modifier
                    .padding(horizontal = 16.dp, vertical = 8.dp)
                    .clip(VeloxShapes.pill)
                    .background(colors.sf)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(Icons.Default.Folder, null, tint = colors.lp, modifier = Modifier.size(16.dp))
                Text(
                    text = stringResource(R.string.search_scope_in, scope.folderName.ifEmpty { scope.folder.ifEmpty { "/" } }),
                    color = colors.tx,
                    style = VeloxType.micro,
                )
                Icon(
                    Icons.Default.Close,
                    contentDescription = stringResource(R.string.cd_close),
                    tint = colors.t2,
                    modifier = Modifier.size(15.dp).clickable { model.clearScope() },
                )
            }
        }

        when {
            state.query.trim().isEmpty() -> {
                if (state.recents.isEmpty()) {
                    Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
                        Text(stringResource(R.string.search_empty_hint), color = colors.t2, style = VeloxType.body)
                    }
                } else {
                    LazyColumn(
                        contentPadding = PaddingValues(16.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        item(key = "recent-hdr", contentType = "recent-header") {
                            Row(
                                modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Text(
                                    text = stringResource(R.string.search_recent),
                                    color = colors.t2,
                                    style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
                                    modifier = Modifier.weight(1f),
                                )
                                Text(
                                    text = stringResource(R.string.search_clear_all),
                                    color = colors.lpt,
                                    style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                                    modifier = Modifier.clickable { model.clearRecents() },
                                )
                            }
                        }
                        items(state.recents, key = { it }, contentType = { "recent" }) { term ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { model.selectRecent(term) }
                                    .padding(vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Icon(Icons.Default.History, null, tint = colors.t2, modifier = Modifier.size(18.dp))
                                Text(term, color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                                Icon(
                                    Icons.Default.Close,
                                    contentDescription = stringResource(R.string.cd_close),
                                    tint = colors.t3,
                                    modifier = Modifier.size(16.dp).clickable { model.removeRecent(term) },
                                )
                            }
                        }
                    }
                }
            }
            state.loading -> {
                Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(color = colors.lp, trackColor = colors.on)
                }
            }
            state.error != null -> {
                Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text(stringResource(R.string.load_error), color = colors.tx, style = VeloxType.rowTitle)
                        Box(
                            modifier = Modifier
                                .clip(VeloxShapes.pill)
                                .background(colors.lp)
                                .clickable { model.refresh() }
                                .padding(horizontal = 20.dp, vertical = 10.dp),
                        ) {
                            Text(stringResource(R.string.retry), color = PlayInk, style = VeloxType.button)
                        }
                    }
                }
            }
            state.hasSearched && state.results.isEmpty -> {
                Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
                    Text(stringResource(R.string.search_no_results, state.query.trim()), color = colors.t2, style = VeloxType.body)
                }
            }
            else -> {
                SearchResultsList(
                    results = state.results,
                    onOpenMovie = onOpenMovie,
                    onOpenShow = onOpenShow,
                    onOpenFolder = onOpenFolder,
                    onPlayFile = onPlayFile,
                    onOpenPerson = onOpenPerson,
                    onExpandSection = onExpandSection,
                )
            }
        }
    }
}

@Composable
private fun SearchResultsList(
    results: SearchResults,
    onOpenMovie: (Long) -> Unit,
    onOpenShow: (Long, Long?) -> Unit,
    onOpenFolder: (FolderRef) -> Unit,
    onPlayFile: (SearchFile) -> Unit,
    onOpenPerson: (SearchPerson) -> Unit,
    onExpandSection: (SearchSection) -> Unit,
) {
    LazyColumn(
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 100.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        if (results.here.items.isNotEmpty()) {
            item(key = "sec-here", contentType = "section-header") {
                SearchSectionHeader(
                    title = stringResource(R.string.search_sec_here),
                    hasMore = results.here.hasMore,
                    onSeeAll = { onExpandSection(SearchSection.Here) },
                )
            }
            items(results.here.items, key = { "here-${it.id}" }, contentType = { "file" }) { file ->
                SearchFileRow(file, onOpenFolder, onPlayFile)
            }
        }

        results.best?.let { best ->
            item(key = "sec-best", contentType = "best-match") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SearchSectionHeader(stringResource(R.string.search_sec_best), hasMore = false, onSeeAll = {})
                    BestMatchCard(
                        media = best,
                        onClick = {
                            if (best.mediaType == MediaType.Movie) onOpenMovie(best.mediaId)
                            else onOpenShow(best.mediaId, null)
                        },
                    )
                }
            }
        }

        if (results.media.items.isNotEmpty()) {
            item(key = "sec-media", contentType = "media-row") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SearchSectionHeader(
                        title = stringResource(R.string.search_sec_media),
                        hasMore = results.media.hasMore,
                        onSeeAll = { onExpandSection(SearchSection.Media) },
                    )
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        items(results.media.items, key = { it.key }, contentType = { "poster" }) { media ->
                            SearchPosterItem(media) {
                                if (media.mediaType == MediaType.Movie) onOpenMovie(media.mediaId)
                                else onOpenShow(media.mediaId, null)
                            }
                        }
                    }
                }
            }
        }

        if (results.episodes.items.isNotEmpty()) {
            item(key = "sec-ep-hdr", contentType = "section-header") {
                SearchSectionHeader(
                    title = stringResource(R.string.search_sec_episodes),
                    hasMore = results.episodes.hasMore,
                    onSeeAll = { onExpandSection(SearchSection.Episodes) },
                )
            }
            items(results.episodes.items, key = { "ep-${it.id}" }, contentType = { "episode" }) { ep ->
                SearchEpisodeRow(ep) { onOpenShow(ep.showId, ep.id) }
            }
        }

        if (results.files.items.isNotEmpty()) {
            item(key = "sec-file-hdr", contentType = "section-header") {
                SearchSectionHeader(
                    title = stringResource(R.string.search_sec_files),
                    hasMore = results.files.hasMore,
                    onSeeAll = { onExpandSection(SearchSection.Files) },
                )
            }
            items(results.files.items, key = { "file-${it.id}" }, contentType = { "file" }) { file ->
                SearchFileRow(file, onOpenFolder, onPlayFile)
            }
        }

        if (results.people.items.isNotEmpty()) {
            item(key = "sec-people", contentType = "people-row") {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SearchSectionHeader(
                        title = stringResource(R.string.search_sec_people),
                        hasMore = results.people.hasMore,
                        onSeeAll = { onExpandSection(SearchSection.People) },
                    )
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        items(results.people.items, key = { "person-${it.id}" }, contentType = { "person" }) { person ->
                            SearchPersonChip(person) { onOpenPerson(person) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SearchSectionHeader(
    title: String,
    hasMore: Boolean,
    onSeeAll: () -> Unit,
) {
    val colors = LocalVeloxColors.current
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(
            text = title,
            color = colors.t2,
            style = VeloxType.small.copy(fontWeight = FontWeight.SemiBold),
            modifier = Modifier.weight(1f),
        )
        if (hasMore) {
            Text(
                text = stringResource(R.string.search_see_all),
                color = colors.lpt,
                style = VeloxType.micro.copy(fontWeight = FontWeight.SemiBold),
                modifier = Modifier.clickable(onClick = onSeeAll),
            )
        }
    }
}

@Composable
private fun BestMatchCard(media: SearchMedia, onClick: () -> Unit) {
    val colors = LocalVeloxColors.current
    GlassCard(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (media.available) Modifier else Modifier.alpha(0.45f))
            .clickable(role = Role.Button, onClick = onClick),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(12.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                modifier = Modifier.width(76.dp).aspectRatio(2f / 3f).clip(VeloxShapes.poster),
            ) {
                ArtImage(imageRef = media.poster, modifier = Modifier.fillMaxSize(), minWidthPx = 240)
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(media.title, color = colors.tx, style = VeloxType.rowTitle.copy(fontWeight = FontWeight.Bold), maxLines = 2, overflow = TextOverflow.Ellipsis)
                val meta = buildList {
                    media.year?.let { add(it.toString()) }
                    addAll(media.genres.take(2))
                }.joinToString(" · ")
                if (meta.isNotEmpty()) Text(meta, color = colors.t2, style = VeloxType.micro)
                media.matchedPerson?.let { p ->
                    Text(p, color = colors.lpt, style = VeloxType.micro)
                }
                media.progress?.takeIf { it.positionMs > 0L && !it.watched }?.let { prog ->
                    Box(
                        modifier = Modifier.fillMaxWidth().height(3.dp).clip(VeloxShapes.bar).background(colors.on),
                    ) {
                        Box(Modifier.fillMaxHeight().fillMaxWidth(prog.ratio).background(colors.lp))
                    }
                }
            }
        }
    }
}

@Composable
private fun SearchPosterItem(media: SearchMedia, onClick: () -> Unit) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier
            .width(106.dp)
            .then(if (media.available) Modifier else Modifier.alpha(0.4f))
            .clickable(role = Role.Button, onClick = onClick),
        verticalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        Box(
            modifier = Modifier.fillMaxWidth().aspectRatio(2f / 3f).clip(VeloxShapes.poster),
        ) {
            ArtImage(imageRef = media.poster, modifier = Modifier.fillMaxSize(), minWidthPx = 240)
        }
        Text(media.title, color = colors.tx, style = VeloxType.micro.copy(fontWeight = FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SearchEpisodeRow(ep: SearchEpisode, onClick: () -> Unit) {
    val colors = LocalVeloxColors.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (ep.available) Modifier else Modifier.alpha(0.4f))
            .clickable(role = Role.Button, onClick = onClick)
            .padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier.width(96.dp).aspectRatio(16f / 9f).clip(VeloxShapes.small).background(colors.sf),
        ) {
            ArtImage(imageRef = ep.still, modifier = Modifier.fillMaxSize(), minWidthPx = 240)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(ep.title, color = colors.tx, style = VeloxType.small.copy(fontWeight = FontWeight.Medium), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text("${ep.showTitle} · S${ep.seasonNumber}E${ep.episodeNumber}", color = colors.t2, style = VeloxType.micro, maxLines = 1)
        }
    }
}

@Composable
private fun SearchFileRow(
    file: SearchFile,
    onOpenFolder: (FolderRef) -> Unit,
    onPlayFile: (SearchFile) -> Unit,
) {
    val colors = LocalVeloxColors.current
    val fmt = rememberFormatStrings()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .then(if (file.available) Modifier else Modifier.alpha(0.4f))
            .clickable(role = Role.Button) {
                if (file.isDirectory) onOpenFolder(FolderRef(file.sourceId, file.path))
                else onPlayFile(file)
            }
            .padding(vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            imageVector = if (file.isDirectory) Icons.Default.Folder else Icons.Default.Movie,
            contentDescription = null,
            tint = if (file.isDirectory) colors.lp else colors.t2,
            modifier = Modifier.size(22.dp),
        )
        Column(Modifier.weight(1f)) {
            Text(file.name, color = colors.tx, style = VeloxType.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val sub = buildString {
                append(file.sourceName)
                if (!file.isDirectory && file.sizeBytes > 0L) {
                    append(" · ")
                    append(formatFileSize(file.sizeBytes, fmt))
                }
            }
            Text(sub, color = colors.t2, style = VeloxType.micro, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun SearchPersonChip(person: SearchPerson, onClick: () -> Unit) {
    val colors = LocalVeloxColors.current
    Column(
        modifier = Modifier.width(84.dp).clickable(role = Role.Button, onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            modifier = Modifier.size(60.dp).clip(CircleShape).background(colors.sf),
            contentAlignment = Alignment.Center,
        ) {
            if (person.avatar != null) {
                ArtImage(imageRef = person.avatar, modifier = Modifier.fillMaxSize(), minWidthPx = 180)
            } else {
                Text(person.name.take(1), color = colors.tx, style = VeloxType.sectionTitle)
            }
        }
        Text(person.name, color = colors.tx, style = VeloxType.micro, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(stringResource(R.string.search_works_count, person.workCount), color = colors.t2, style = VeloxType.micro, maxLines = 1)
    }
}

@Composable
fun SearchPersonScreen(
    personId: Long,
    personName: String,
    model: SearchModel,
    onBack: () -> Unit,
    onOpenMovie: (Long) -> Unit,
    onOpenShow: (Long) -> Unit,
) {
    val colors = LocalVeloxColors.current
    var works by remember { mutableStateOf<List<SearchMedia>?>(null) }
    LaunchedEffect(personId) { works = runCatching { model.loadPersonWorks(personId) }.getOrDefault(emptyList()) }

    Column(Modifier.fillMaxSize().background(colors.g).statusBarsPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            BackButton(onClick = onBack)
            Text(personName, color = colors.tx, style = VeloxType.sectionTitle, modifier = Modifier.weight(1f))
        }
        val itemsList = works
        if (itemsList == null) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = colors.lp)
            }
        } else {
            LazyVerticalGrid(
                columns = GridCells.Fixed(3),
                contentPadding = PaddingValues(16.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                items(itemsList, key = { it.key }, contentType = { "poster" }) { media ->
                    SearchPosterItem(media) {
                        if (media.mediaType == MediaType.Movie) onOpenMovie(media.mediaId)
                        else onOpenShow(media.mediaId)
                    }
                }
            }
        }
    }
}

@Composable
fun SearchGroupScreen(
    section: SearchSection,
    model: SearchModel,
    onBack: () -> Unit,
    onOpenMovie: (Long) -> Unit,
    onOpenShow: (Long, Long?) -> Unit,
    onOpenFolder: (FolderRef) -> Unit,
    onPlayFile: (SearchFile) -> Unit,
    onOpenPerson: (SearchPerson) -> Unit,
) {
    val colors = LocalVeloxColors.current
    var results by remember { mutableStateOf<SearchResults?>(null) }
    LaunchedEffect(section) { results = runCatching { model.loadExpanded(limit = 200) }.getOrDefault(SearchResults()) }

    val titleRes = when (section) {
        SearchSection.Here -> R.string.search_sec_here
        SearchSection.Media -> R.string.search_sec_media
        SearchSection.Episodes -> R.string.search_sec_episodes
        SearchSection.Files -> R.string.search_sec_files
        SearchSection.People -> R.string.search_sec_people
    }

    Column(Modifier.fillMaxSize().background(colors.g).statusBarsPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            BackButton(onClick = onBack)
            Text(stringResource(titleRes), color = colors.tx, style = VeloxType.sectionTitle, modifier = Modifier.weight(1f))
        }
        val r = results
        if (r == null) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { CircularProgressIndicator(color = colors.lp) }
        } else {
            LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when (section) {
                    SearchSection.Here -> items(r.here.items, key = { it.id }, contentType = { "file" }) { SearchFileRow(it, onOpenFolder, onPlayFile) }
                    SearchSection.Files -> items(r.files.items, key = { it.id }, contentType = { "file" }) { SearchFileRow(it, onOpenFolder, onPlayFile) }
                    SearchSection.Episodes -> items(r.episodes.items, key = { it.id }, contentType = { "episode" }) { ep ->
                        SearchEpisodeRow(ep) { onOpenShow(ep.showId, ep.id) }
                    }
                    SearchSection.Media -> items(r.media.items, key = { it.key }, contentType = { "best-match" }) { m ->
                        BestMatchCard(m) {
                            if (m.mediaType == MediaType.Movie) onOpenMovie(m.mediaId)
                            else onOpenShow(m.mediaId, null)
                        }
                    }
                    SearchSection.People -> items(r.people.items, key = { it.id }, contentType = { "person-row" }) { p ->
                        Row(
                            modifier = Modifier.fillMaxWidth().clickable { onOpenPerson(p) }.padding(vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Icon(Icons.Default.Person, null, tint = colors.lp)
                            Text(p.name, color = colors.tx, style = VeloxType.body, modifier = Modifier.weight(1f))
                            Text(stringResource(R.string.search_works_count, p.workCount), color = colors.t2, style = VeloxType.micro)
                        }
                    }
                }
            }
        }
    }
}
