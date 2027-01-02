package io.github.veloxmediastudio.velox.sample

import io.github.veloxmediastudio.velox.core.NearbyDiscoveryClient
import io.github.veloxmediastudio.velox.data.model.ConnectionUpdate
import io.github.veloxmediastudio.velox.data.model.ContinueItem
import io.github.veloxmediastudio.velox.data.model.DatabaseTable
import io.github.veloxmediastudio.velox.data.model.DatabaseUsage
import io.github.veloxmediastudio.velox.data.model.DraftConnection
import io.github.veloxmediastudio.velox.data.model.DraftInfo
import io.github.veloxmediastudio.velox.data.model.Episode
import io.github.veloxmediastudio.velox.data.model.FileCategory
import io.github.veloxmediastudio.velox.data.model.FileDetail
import io.github.veloxmediastudio.velox.data.model.FolderEntry
import io.github.veloxmediastudio.velox.data.model.FolderKind
import io.github.veloxmediastudio.velox.data.model.FolderOrder
import io.github.veloxmediastudio.velox.data.model.FolderSelection
import io.github.veloxmediastudio.velox.data.model.FolderSnapshot
import io.github.veloxmediastudio.velox.data.model.FolderSortField
import io.github.veloxmediastudio.velox.data.model.FolderSuggestions
import io.github.veloxmediastudio.velox.data.model.FolderSummary
import io.github.veloxmediastudio.velox.data.model.GenreCount
import io.github.veloxmediastudio.velox.data.model.ImageCacheClient
import io.github.veloxmediastudio.velox.data.model.ImageRef
import io.github.veloxmediastudio.velox.data.model.LibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.LibraryFolderRule
import io.github.veloxmediastudio.velox.data.model.LibraryOverview
import io.github.veloxmediastudio.velox.data.model.LibraryUpdate
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.NearbyServer
import io.github.veloxmediastudio.velox.data.model.OfflineSource
import io.github.veloxmediastudio.velox.data.model.PinnedFolder
import io.github.veloxmediastudio.velox.data.model.PlayAction
import io.github.veloxmediastudio.velox.data.model.PlayState
import io.github.veloxmediastudio.velox.data.model.PlaybackProgress
import io.github.veloxmediastudio.velox.data.model.ScanState
import io.github.veloxmediastudio.velox.data.model.ScanStatus
import io.github.veloxmediastudio.velox.data.model.SearchClient
import io.github.veloxmediastudio.velox.data.model.SearchEpisode
import io.github.veloxmediastudio.velox.data.model.SearchFile
import io.github.veloxmediastudio.velox.data.model.SearchGroup
import io.github.veloxmediastudio.velox.data.model.SearchMedia
import io.github.veloxmediastudio.velox.data.model.SearchPerson
import io.github.veloxmediastudio.velox.data.model.SearchQuery
import io.github.veloxmediastudio.velox.data.model.SearchResults
import io.github.veloxmediastudio.velox.data.model.Show
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.SourceDraft
import io.github.veloxmediastudio.velox.data.model.SourceError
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
import io.github.veloxmediastudio.velox.data.model.SuggestedFolder
import io.github.veloxmediastudio.velox.data.model.WallCategory
import io.github.veloxmediastudio.velox.data.model.WallItem
import io.github.veloxmediastudio.velox.data.model.WallPage
import io.github.veloxmediastudio.velox.data.model.WallQuery
import io.github.veloxmediastudio.velox.data.model.WallSection
import io.github.veloxmediastudio.velox.data.model.WallSectioning
import io.github.veloxmediastudio.velox.data.model.WallSort
import io.github.veloxmediastudio.velox.data.model.WatchedChange
import io.github.veloxmediastudio.velox.data.model.YearCount
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOf

/** Debug-only sample clients mirroring iOS sample fixtures for UI testing & previews. */
class SampleLibraryBrowseClient(private val scenario: String? = null) : LibraryBrowseClient {
    private val now = System.currentTimeMillis() / 1000L
    private val allItems: List<WallItem> = listOf(
        WallItem(MediaType.Movie, 0L, "暮色灯塔", "Lantern Harbor", 2024, "A lighthouse keeper waits through the mist.", 8.6, listOf("剧情", "悬疑"), now - 3600, false, now - 1800, true, "M", ImageRef.Asset("art_lantern"), 38),
        WallItem(MediaType.Show, 0L, "白雾岛", "White Fog Island", 2025, "An island cut off by winter tides.", 8.9, listOf("悬疑", "科幻"), now - 7200, false, now - 7200, true, "B", ImageRef.Asset("art_fog"), 45, 3, 5),
        WallItem(MediaType.Movie, 2L, "盐湖之舟", "Boat of Salt", 2023, "A journey across dry flats.", 7.8, listOf("纪录片"), now - 86400 * 3, true, now - 86400, true, "Y", ImageRef.Asset("art_salt")),
        WallItem(MediaType.Movie, 3L, "鲸落深海", "Whale Fall", 2022, "Life in the abyss.", 8.4, listOf("动画", "奇幻"), now - 86400 * 10, false, null, true, "J", ImageRef.Asset("art_whale")),
        WallItem(MediaType.Show, 4L, "风筝车站", "Kite Station", 2024, "Stories at the last train stop.", 8.1, listOf("动画", "剧情"), now - 86400 * 15, false, null, true, "F", ImageRef.Asset("art_kite"), null, 1, 12),
        WallItem(MediaType.Movie, 5L, "冬雪渡口", "Winter Ferry", 2021, "Crossing the frozen river.", 7.5, listOf("剧情"), now - 86400 * 40, false, null, true, "D", ImageRef.Asset("art_ferry")),
        WallItem(MediaType.Movie, 6L, "火山口回声", "Crater Echo", 2020, "Astronomers at high altitude.", 8.2, listOf("科幻"), now - 86400 * 50, true, now - 86400 * 20, true, "H", ImageRef.Asset("art_crater")),
        WallItem(MediaType.Movie, 7L, "钟楼齿轮", "Clockwork Tower", 2019, "Inside an ancient clock.", 7.9, listOf("悬疑"), now - 86400 * 60, false, null, false, "Z", ImageRef.Asset("art_clock")),
        WallItem(MediaType.Movie, 8L, "隧道微光", "Tunnel Light", 2025, "Engineers under the mountain.", 8.0, listOf("剧情"), now - 86400 * 2, false, null, true, "S", ImageRef.Asset("art_tunnel")),
        WallItem(MediaType.Movie, 9L, "古井花园", "Well Garden", 2023, "A summer courtyard.", 7.6, listOf("剧情"), now - 86400 * 45, false, null, true, "G", ImageRef.Asset("art_garden")),
    )

    private val updatesFlow = MutableSharedFlow<LibraryUpdate>(extraBufferCapacity = 8)

    override suspend fun overview(): LibraryOverview {
        if (scenario == "empty" || scenario == "firstrun") {
            return LibraryOverview(hasSources = false)
        }
        val anim = allItems.count { it.genres.any { g -> g == "动画" || g.equals("Animation", true) } }
        val movies = allItems.count { it.mediaType == MediaType.Movie && it.genres.none { g -> g == "动画" } }
        val shows = allItems.count { it.mediaType == MediaType.Show && it.genres.none { g -> g == "动画" } }
        val years = allItems.mapNotNull { it.year }.groupingBy { it }.eachCount()
            .entries.sortedByDescending { it.key }.map { YearCount(it.key, it.value) }
        val genres = allItems.flatMap { it.genres }.groupingBy { it }.eachCount()
            .entries.sortedByDescending { it.value }.map { GenreCount(it.key, it.value) }
        val offline = if (scenario == "offline") listOf(OfflineSource(2L, "客厅 NAS", 1)) else emptyList()
        return LibraryOverview(
            hasSources = true,
            allCount = allItems.size,
            movieCount = movies,
            showCount = shows,
            animationCount = anim,
            years = years,
            genres = genres,
            offlineSources = offline,
        )
    }

    private val samplePosterBadges: Map<Long, List<io.github.veloxmediastudio.velox.data.model.QualityBadge>> = mapOf(
        0L to listOf(
            io.github.veloxmediastudio.velox.data.model.QualityBadge.Uhd4k,
            io.github.veloxmediastudio.velox.data.model.QualityBadge.DolbyVision,
        ),
        2L to listOf(
            io.github.veloxmediastudio.velox.data.model.QualityBadge.Uhd4k,
            io.github.veloxmediastudio.velox.data.model.QualityBadge.Hdr10,
        ),
        3L to listOf(io.github.veloxmediastudio.velox.data.model.QualityBadge.Uhd4k),
        8L to listOf(io.github.veloxmediastudio.velox.data.model.QualityBadge.Hdr10Plus),
    )

    override suspend fun page(query: WallQuery, offset: Int, limit: Int): WallPage {
        val filtered = filterAndSort(query)
        val slice = filtered.drop(offset).take(limit).map { item ->
            if (query.posterBadges) item.copy(badges = samplePosterBadges[item.id].orEmpty())
            else item.copy(badges = emptyList())
        }
        return WallPage(items = slice, total = filtered.size, revision = 1L)
    }

    override suspend fun sections(query: WallQuery): List<WallSection> =
        WallSectioning.sections(filterAndSort(query), query.sort)

    override suspend fun continueWatching(limit: Int): List<ContinueItem> {
        if (scenario == "empty" || scenario == "firstrun") return emptyList()
        return listOf(
            ContinueItem(
                movie = Movie(0L, "暮色灯塔", "Lantern Harbor", year = 2024, runtimeMs = 7_680_000L, genres = listOf("剧情", "悬疑")),
                fileId = 101L,
                available = true,
                positionMs = 2_918_000L,
                durationMs = 7_680_000L,
                lastActivityAtEpochSec = now - 3600,
                poster = ImageRef.Asset("art_lantern"),
                backdrop = ImageRef.Asset("art_lantern"),
                logo = ImageRef.Asset("logo_lantern"),
                action = PlayAction(PlayAction.Kind.Resume, 101L, 2_918_000L, true),
            ),
            ContinueItem(
                show = Show(0L, "白雾岛", "White Fog Island", year = 2025, genres = listOf("悬疑", "科幻")),
                episode = Episode(103L, 0L, 1L, 1, 3, "潮声", runtimeMs = 3_120_000L),
                fileId = 203L,
                available = true,
                positionMs = 1_400_000L,
                durationMs = 3_120_000L,
                lastActivityAtEpochSec = now - 90_000,
                poster = ImageRef.Asset("art_fog"),
                backdrop = ImageRef.Asset("art_fog"),
                still = ImageRef.Asset("art_sea"),
                action = PlayAction(PlayAction.Kind.Resume, 203L, 1_400_000L, true),
            ),
        ).take(limit)
    }

    override fun updates(): Flow<LibraryUpdate> = updatesFlow

    override suspend fun retryOffline() {
        updatesFlow.tryEmit(LibraryUpdate.Sources)
    }

    private fun filterAndSort(query: WallQuery): List<WallItem> {
        val thirtyDaysAgo = now - 30L * 86_400L
        var list = allItems.filter { item ->
            val isAnim = item.genres.any { it == "动画" || it.equals("Animation", true) }
            val catOk = when (query.category) {
                WallCategory.All -> true
                WallCategory.Movie -> item.mediaType == MediaType.Movie && !isAnim
                WallCategory.Show -> item.mediaType == MediaType.Show && !isAnim
                WallCategory.Animation -> isAnim
            }
            val unwatchedOk = !query.unwatched || !item.watched
            val longUnwatchedOk = !query.longUnwatched || (!item.watched && item.lastPlayedAtEpochSec == null && item.addedAtEpochSec <= thirtyDaysAgo)
            val yearOk = query.year == null || item.year == query.year
            val genreOk = query.genre == null || item.genres.contains(query.genre)
            catOk && unwatchedOk && longUnwatchedOk && yearOk && genreOk
        }
        list = when (query.sort) {
            WallSort.AddedAt -> list.sortedBy { it.addedAtEpochSec }
            WallSort.Title -> list.sortedBy { it.title }
            WallSort.Year -> list.sortedBy { it.year ?: 0 }
            WallSort.Rating -> list.sortedBy { it.rating ?: 0.0 }
        }
        if (query.direction == SortDirection.Descending) list = list.reversed()
        return list
    }
}

class SampleSourcesClient(scenario: String? = null) : SourcesClient {
    private val now = System.currentTimeMillis() / 1000L
    private val sources = mutableListOf(
        SourceItem(1L, SourceKind.Local, "Velox", "app-documents", state = SourceState.Online, lastConnectedAtEpochSec = now, lastScanAtEpochSec = now - 600, lastScanResult = ScanStatus.Completed, libraryItemCount = 2, checkOnOpen = true),
        SourceItem(2L, SourceKind.Smb, "客厅 NAS", "smb://nas.local/media", username = "family", state = SourceState.Online, lastConnectedAtEpochSec = now - 120, lastScanAtEpochSec = now - 3600, lastScanResult = ScanStatus.Completed, libraryItemCount = 8, checkOnOpen = true),
        SourceItem(3L, SourceKind.Webdav, "书房网盘", "https://dav.home.arpa/movies", username = "reader", state = if (scenario == "offline") SourceState.Offline else SourceState.Online, lastConnectedAtEpochSec = now - 86400, lastScanAtEpochSec = now - 86400, lastScanResult = ScanStatus.Completed, libraryItemCount = 4, checkOnOpen = false),
    )
    private val pinned = mutableListOf(
        PinnedFolder(2L, "客厅 NAS", "Movies", "Movies", available = true),
        PinnedFolder(2L, "客厅 NAS", "TV Shows", "TV Shows", available = true),
    )
    private val folderRules = mutableMapOf<Long, MutableList<LibraryFolderRule>>(
        2L to mutableListOf(
            LibraryFolderRule("Movies", true, FolderKind.Movie),
            LibraryFolderRule("TV Shows", true, FolderKind.Show),
        ),
    )
    private val sourceChangesFlow = MutableSharedFlow<SourceStatus>(extraBufferCapacity = 8)
    private val libraryChangesFlow = MutableSharedFlow<Long>(extraBufferCapacity = 8)

    override suspend fun listSources(): List<SourceItem> = sources.toList()
    override suspend fun listPinnedFolders(): List<PinnedFolder> = pinned.toList()

    override fun openFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> = flow {
        val entries = when (path) {
            "" -> listOf(
                FolderEntry("Movies", "Movies", isFolder = true, inLibrary = true, folderKind = FolderKind.Movie, pinned = pinned.any { it.sourceId == sourceId && it.path == "Movies" }),
                FolderEntry("TV Shows", "TV Shows", isFolder = true, inLibrary = true, folderKind = FolderKind.Show, pinned = pinned.any { it.sourceId == sourceId && it.path == "TV Shows" }),
                FolderEntry("Documentaries", "Documentaries", isFolder = true, inLibrary = false, folderKind = FolderKind.Auto),
            )
            "Movies" -> listOf(
                FolderEntry("Lantern.Harbor.2024.2160p.DV.mkv", "Movies/Lantern.Harbor.2024.2160p.DV.mkv", isFolder = false, category = FileCategory.Video, sizeBytes = 42_600_000_000L, modifiedAtEpochSec = now - 3600, fileId = 101L, title = "暮色灯塔", movieId = 0L, durationMs = 7_680_000L, progress = PlayState(101L, 2_918_000L, 7_680_000L, false), thumbnail = ImageRef.Asset("art_lantern")),
                FolderEntry("Boat.of.Salt.2023.1080p.mkv", "Movies/Boat.of.Salt.2023.1080p.mkv", isFolder = false, category = FileCategory.Video, sizeBytes = 12_400_000_000L, modifiedAtEpochSec = now - 86400 * 3, fileId = 102L, title = "盐湖之舟", movieId = 2L, durationMs = 6_200_000L, watched = true, thumbnail = ImageRef.Asset("art_salt")),
            )
            else -> listOf(
                FolderEntry("White.Fog.Island.S01E01.mkv", "$path/White.Fog.Island.S01E01.mkv", isFolder = false, category = FileCategory.Video, sizeBytes = 4_800_000_000L, modifiedAtEpochSec = now - 7200, fileId = 201L, title = "白雾岛 S01E01", episodeId = 101L, durationMs = 3_120_000L, watched = true, thumbnail = ImageRef.Asset("art_fog")),
                FolderEntry("White.Fog.Island.S01E02.mkv", "$path/White.Fog.Island.S01E02.mkv", isFolder = false, category = FileCategory.Video, sizeBytes = 5_100_000_000L, modifiedAtEpochSec = now - 5400, fileId = 202L, title = "白雾岛 S01E02", episodeId = 102L, durationMs = 3_050_000L, thumbnail = ImageRef.Asset("art_sea")),
            )
        }
        val sorted = entries.sortedWith(
            compareByDescending<FolderEntry> { it.isFolder }.thenComparator { a, b ->
                val cmp = when (order.field) {
                    FolderSortField.Name -> a.name.compareTo(b.name, ignoreCase = true)
                    FolderSortField.Modified -> (a.modifiedAtEpochSec ?: 0L).compareTo(b.modifiedAtEpochSec ?: 0L)
                    FolderSortField.Size -> (a.sizeBytes ?: 0L).compareTo(b.sizeBytes ?: 0L)
                    FolderSortField.Duration -> (a.durationMs ?: 0L).compareTo(b.durationMs ?: 0L)
                }
                if (order.descending) -cmp else cmp
            },
        )
        emit(FolderSnapshot(path = path, entries = sorted, complete = true, hiddenOtherCount = if (showAll) 0L else 2L, readAtEpochSec = now))
    }

    override fun summarize(sourceId: Long, paths: List<String>): Flow<FolderSummary> = flow {
        for (p in paths) {
            emit(FolderSummary(path = p, folderCount = 1L, videoCount = if (p == "Movies") 12L else 8L))
        }
    }

    override suspend fun check(sourceId: Long): SourceStatus = SourceStatus(sourceId, SourceState.Online, now)
    override suspend fun reconnect(sourceId: Long): SourceStatus {
        val idx = sources.indexOfFirst { it.id == sourceId }
        if (idx >= 0) sources[idx] = sources[idx].copy(state = SourceState.Online, lastConnectedAtEpochSec = now)
        val status = SourceStatus(sourceId, SourceState.Online, now)
        sourceChangesFlow.tryEmit(status)
        return status
    }

    override suspend fun rename(sourceId: Long, name: String) {
        val idx = sources.indexOfFirst { it.id == sourceId }
        if (idx >= 0) sources[idx] = sources[idx].copy(name = name)
        libraryChangesFlow.tryEmit(now)
    }

    override suspend fun updateConnection(sourceId: Long, update: ConnectionUpdate) {
        val idx = sources.indexOfFirst { it.id == sourceId }
        if (idx >= 0) sources[idx] = sources[idx].copy(displayAddress = update.address, username = update.username)
        libraryChangesFlow.tryEmit(now)
    }

    override suspend fun trustCertificate(sourceId: Long, sha256: String) {}
    override suspend fun setCheckOnOpen(sourceId: Long, checkOnOpen: Boolean) {
        val idx = sources.indexOfFirst { it.id == sourceId }
        if (idx >= 0) sources[idx] = sources[idx].copy(checkOnOpen = checkOnOpen)
    }

    override suspend fun remove(sourceId: Long) {
        sources.removeAll { it.id == sourceId }
        pinned.removeAll { it.sourceId == sourceId }
        libraryChangesFlow.tryEmit(now)
    }

    override suspend fun startScan(sourceId: Long, path: String?) {}
    override suspend fun cancelScan(sourceId: Long) {}
    override fun scanStates(): List<ScanState> = emptyList()

    override suspend fun pinFolder(sourceId: Long, path: String) {
        val src = sources.firstOrNull { it.id == sourceId }
        if (pinned.none { it.sourceId == sourceId && it.path == path }) {
            pinned.add(PinnedFolder(sourceId, src?.name ?: "", path, path.substringAfterLast('/').ifEmpty { src?.name ?: "" }))
        }
    }

    override suspend fun unpinFolder(sourceId: Long, path: String) {
        pinned.removeAll { it.sourceId == sourceId && it.path == path }
    }

    override suspend fun listLibraryFolders(sourceId: Long): List<LibraryFolderRule> = folderRules[sourceId].orEmpty()

    override suspend fun setLibraryFolders(sourceId: Long, rules: List<LibraryFolderRule>) {
        folderRules[sourceId] = rules.toMutableList()
    }

    override suspend fun setFolderInLibrary(sourceId: Long, path: String, included: Boolean, kind: FolderKind) {
        val list = folderRules.getOrPut(sourceId) { mutableListOf() }
        list.removeAll { it.path == path }
        list.add(LibraryFolderRule(path, included, kind))
    }

    override suspend fun markFilesWatched(sourceId: Long, paths: List<String>, watched: Boolean): WatchedChange =
        WatchedChange("sample-${paths.size}", paths.size)

    override suspend fun undoWatchedChange(change: WatchedChange) {}
    override suspend fun fileDetail(fileId: Long): FileDetail? = null
    override fun sourceChanges(): Flow<SourceStatus> = sourceChangesFlow
    override fun scanChanges(): Flow<ScanState> = emptyFlow()
    override fun libraryChanges(): Flow<Long> = libraryChangesFlow
}

class SampleSetupClient(private val sourcesClient: SampleSourcesClient) : SourceSetupClient {
    override suspend fun connect(draft: SourceDraft): DraftConnection {
        if (draft.address.isBlank()) throw SourceError.InvalidAddress(io.github.veloxmediastudio.velox.data.model.AddressProblem.Empty)
        return object : DraftConnection {
            override val info: DraftInfo = DraftInfo(draft.kind, draft.address.substringAfter("://").substringBefore('/'), draft.address)
            override fun openFolder(path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> =
                sourcesClient.openFolder(2L, path, order, showAll)
            override fun summarize(paths: List<String>): Flow<FolderSummary> =
                sourcesClient.summarize(2L, paths)
            override suspend fun suggestFolders(): FolderSuggestions = FolderSuggestions(
                folders = listOf(
                    SuggestedFolder("Movies", "Movies", videoCount = 12L, kind = FolderKind.Movie),
                    SuggestedFolder("TV Shows", "TV Shows", videoCount = 8L, kind = FolderKind.Show),
                ),
                complete = true,
            )
            override suspend fun save(name: String, checkOnOpen: Boolean, selections: List<FolderSelection>): SourceItem =
                SourceItem(System.currentTimeMillis(), draft.kind, name, draft.address, draft.username, SourceState.Online, checkOnOpen = checkOnOpen)
        }
    }

    override suspend fun suggestFolders(sourceId: Long): FolderSuggestions = FolderSuggestions(
        folders = listOf(
            SuggestedFolder("Movies", "Movies", videoCount = 12L, kind = FolderKind.Movie),
            SuggestedFolder("TV Shows", "TV Shows", videoCount = 8L, kind = FolderKind.Show),
        ),
        complete = true,
    )

    override fun openSavedFolder(sourceId: Long, path: String, order: FolderOrder, showAll: Boolean): Flow<FolderSnapshot> =
        sourcesClient.openFolder(sourceId, path, order, showAll)

    override fun summarizeSaved(sourceId: Long, paths: List<String>): Flow<FolderSummary> =
        sourcesClient.summarize(sourceId, paths)
}

class SampleNearbyDiscoveryClient : NearbyDiscoveryClient {
    override fun discover(): Flow<List<NearbyServer>> = flowOf(
        listOf(
            NearbyServer("smb:nas", "LivingRoom-NAS", SourceKind.Smb, "192.168.1.20", 445),
            NearbyServer("davs:studio", "Studio-WebDAV", SourceKind.Webdav, "192.168.1.25", 5006, path = "media", secure = true),
        ),
    )
}

class SampleSearchClient : SearchClient {
    private val media = listOf(
        SearchMedia(MediaType.Movie, 0L, "暮色灯塔", "Lantern Harbor", 2024, listOf("剧情", "悬疑"), ImageRef.Asset("art_lantern"), PlaybackProgress(2_918_000L, 7_680_000L, false, 101L)),
        SearchMedia(MediaType.Show, 0L, "白雾岛", "White Fog Island", 2025, listOf("悬疑", "科幻"), ImageRef.Asset("art_fog")),
        SearchMedia(MediaType.Movie, 2L, "盐湖之舟", "Boat of Salt", 2023, listOf("纪录片"), ImageRef.Asset("art_salt"), watched = true),
        SearchMedia(MediaType.Movie, 3L, "鲸落深海", "Whale Fall", 2022, listOf("动画", "奇幻"), ImageRef.Asset("art_whale")),
    )
    private val episodes = listOf(
        SearchEpisode(103L, 0L, "白雾岛", 1, 3, "潮声", ImageRef.Asset("art_sea"), 203L, PlaybackProgress(1_400_000L, 3_120_000L, false, 203L)),
    )
    private val files = listOf(
        SearchFile(2L, "客厅 NAS", "Movies/Lantern.Harbor.2024.2160p.DV.mkv", 101L, false, 42_600_000_000L, SearchFile.Owner.Movie(0L, "暮色灯塔")),
        SearchFile(2L, "客厅 NAS", "Movies", null, true, 0L),
    )
    private val people = listOf(
        SearchPerson(1L, "林屿", null, 2),
        SearchPerson(2L, "周明", null, 1),
    )

    override suspend fun search(query: SearchQuery): SearchResults {
        val q = query.text.trim().lowercase()
        if (q.isEmpty()) return SearchResults()
        val matchedMedia = media.filter { it.title.lowercase().contains(q) || (it.originalTitle?.lowercase()?.contains(q) == true) }
        val matchedEps = episodes.filter { it.title.lowercase().contains(q) || it.showTitle.lowercase().contains(q) }
        val matchedFiles = files.filter { it.name.lowercase().contains(q) || it.path.lowercase().contains(q) }
        val matchedPeople = people.filter { it.name.lowercase().contains(q) }
        val best = matchedMedia.firstOrNull()
        val restMedia = if (best != null) matchedMedia.drop(1) else matchedMedia
        return SearchResults(
            here = if (query.scope != null) SearchGroup(matchedFiles.filter { it.sourceId == query.scope.sourceId }) else SearchGroup(),
            best = best,
            media = SearchGroup(restMedia.take(query.limit), restMedia.size > query.limit),
            episodes = SearchGroup(matchedEps.take(query.limit), matchedEps.size > query.limit),
            files = SearchGroup(matchedFiles.take(query.limit), matchedFiles.size > query.limit),
            people = SearchGroup(matchedPeople.take(query.limit), matchedPeople.size > query.limit),
        )
    }

    override suspend fun personWorks(id: Long): List<SearchMedia> = media.take(2)
}

class SampleImageCacheClient : ImageCacheClient {
    private var bytes = 1_240_000_000L
    override suspend fun size(): Long = bytes
    override suspend fun clear() { bytes = 0L }
}

class SamplePreviewCacheClient : io.github.veloxmediastudio.velox.data.model.PreviewCacheClient {
    private var bytes = 48_600_000L
    override suspend fun size(): Long = bytes
    override suspend fun clear() { bytes = 0L }
}

/** A library of a few thousand titles, for the storage page screenshots. */
class SampleStorageClient : StorageClient {
    override suspend fun usage(): StorageUsage {
        val sizes = mapOf(
            StorageKind.App to (98_400_000L to 41L),
            StorageKind.Database to (61_300_000L to 3L),
            StorageKind.Images to (1_240_000_000L to 8_912L),
            StorageKind.FolderListings to (3_800_000L to 212L),
            StorageKind.Previews to (48_600_000L to 1_304L),
            StorageKind.Subtitles to (2_100_000L to 37L),
            StorageKind.Documents to (0L to 0L),
            StorageKind.Other to (14_200_000L to 96L),
        )
        val items = sizes.map { (kind, value) ->
            StorageItem(kind, value.first, value.second)
        }
        val tables = listOf(
            "library_files" to 18_900_000L, "search_terms" to 12_400_000L, "images" to 9_800_000L,
            "episodes" to 6_100_000L, "folder_entries" to 4_300_000L, "movies" to 2_600_000L,
            "media_info" to 1_900_000L, "shows" to 900_000L, "progress" to 400_000L,
            "sources" to 40_000L, "sync_records" to 30_000L,
        ).map { DatabaseTable(it.first, it.second) }
        return StorageUsage(
            items = items,
            totalBytes = items.sumOf { it.bytes },
            database = DatabaseUsage(
                fileBytes = 58_900_000L,
                walBytes = 2_300_000L,
                otherBytes = 100_000L,
                freeBytes = 1_500_000L,
                tables = tables,
                unreadable = false,
            ),
        )
    }
}
