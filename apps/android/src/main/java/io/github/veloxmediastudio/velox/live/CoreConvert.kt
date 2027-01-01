package io.github.veloxmediastudio.velox.live

import io.github.veloxmediastudio.velox.data.model.AddressProblem
import io.github.veloxmediastudio.velox.data.model.Artwork
import io.github.veloxmediastudio.velox.data.model.Certificate
import io.github.veloxmediastudio.velox.data.model.ConnectionUpdate
import io.github.veloxmediastudio.velox.data.model.ContinueItem
import io.github.veloxmediastudio.velox.data.model.Credit
import io.github.veloxmediastudio.velox.data.model.DraftInfo
import io.github.veloxmediastudio.velox.data.model.Episode
import io.github.veloxmediastudio.velox.data.model.EpisodeWithProgress
import io.github.veloxmediastudio.velox.data.model.FileCategory
import io.github.veloxmediastudio.velox.data.model.FileDetail
import io.github.veloxmediastudio.velox.data.model.FileMetadata
import io.github.veloxmediastudio.velox.data.model.FileTrack
import io.github.veloxmediastudio.velox.data.model.FolderEntry
import io.github.veloxmediastudio.velox.data.model.FolderKind
import io.github.veloxmediastudio.velox.data.model.FolderOrder
import io.github.veloxmediastudio.velox.data.model.FolderSelection
import io.github.veloxmediastudio.velox.data.model.FolderSnapshot
import io.github.veloxmediastudio.velox.data.model.FolderSortField
import io.github.veloxmediastudio.velox.data.model.FolderSuggestions
import io.github.veloxmediastudio.velox.data.model.FolderSummary
import io.github.veloxmediastudio.velox.data.model.GenreCount
import io.github.veloxmediastudio.velox.data.model.HdrFormat
import io.github.veloxmediastudio.velox.data.model.ImageRef
import io.github.veloxmediastudio.velox.data.model.LibraryFile
import io.github.veloxmediastudio.velox.data.model.LibraryFolderRule
import io.github.veloxmediastudio.velox.data.model.LibraryOverview
import io.github.veloxmediastudio.velox.data.model.MediaQuality
import io.github.veloxmediastudio.velox.data.model.MediaType
import io.github.veloxmediastudio.velox.data.model.MetadataStatus
import io.github.veloxmediastudio.velox.data.model.Movie
import io.github.veloxmediastudio.velox.data.model.MovieDetail
import io.github.veloxmediastudio.velox.data.model.MovieVersion
import io.github.veloxmediastudio.velox.data.model.NextUp
import io.github.veloxmediastudio.velox.data.model.OfflineSource
import io.github.veloxmediastudio.velox.data.model.Person
import io.github.veloxmediastudio.velox.data.model.PlayAction
import io.github.veloxmediastudio.velox.data.model.PlayState
import io.github.veloxmediastudio.velox.data.model.PlaybackProgress
import io.github.veloxmediastudio.velox.data.model.QualityBadge
import io.github.veloxmediastudio.velox.data.model.RefreshProblem
import io.github.veloxmediastudio.velox.data.model.ScanFailure
import io.github.veloxmediastudio.velox.data.model.ScanPhase
import io.github.veloxmediastudio.velox.data.model.ScanProgress
import io.github.veloxmediastudio.velox.data.model.ScanState
import io.github.veloxmediastudio.velox.data.model.ScanStatus
import io.github.veloxmediastudio.velox.data.model.SearchEpisode
import io.github.veloxmediastudio.velox.data.model.SearchFile
import io.github.veloxmediastudio.velox.data.model.SearchGroup
import io.github.veloxmediastudio.velox.data.model.SearchMedia
import io.github.veloxmediastudio.velox.data.model.SearchPerson
import io.github.veloxmediastudio.velox.data.model.SearchResults
import io.github.veloxmediastudio.velox.data.model.SearchScope
import io.github.veloxmediastudio.velox.data.model.Season
import io.github.veloxmediastudio.velox.data.model.SeasonDetail
import io.github.veloxmediastudio.velox.data.model.Show
import io.github.veloxmediastudio.velox.data.model.ShowDetail
import io.github.veloxmediastudio.velox.data.model.SortDirection
import io.github.veloxmediastudio.velox.data.model.SourceDraft
import io.github.veloxmediastudio.velox.data.model.SourceItem
import io.github.veloxmediastudio.velox.data.model.SourceKind
import io.github.veloxmediastudio.velox.data.model.SourceState
import io.github.veloxmediastudio.velox.data.model.SourceStatus
import io.github.veloxmediastudio.velox.data.model.SuggestedFolder
import io.github.veloxmediastudio.velox.data.model.TrackKind
import io.github.veloxmediastudio.velox.data.model.UnrecognizedSummary
import io.github.veloxmediastudio.velox.data.model.WallCategory
import io.github.veloxmediastudio.velox.data.model.WallItem
import io.github.veloxmediastudio.velox.data.model.WallPage
import io.github.veloxmediastudio.velox.data.model.WallQuery
import io.github.veloxmediastudio.velox.data.model.WallSection
import io.github.veloxmediastudio.velox.data.model.WallSectionLabel
import io.github.veloxmediastudio.velox.data.model.WallSort
import io.github.veloxmediastudio.velox.data.model.YearCount
import uniffi.velox_ffi.*
import java.util.Locale

fun FfiArtRef?.toImageRef(): ImageRef? = this?.let { ImageRef.Core(it.imageId.toLong()) }

fun FfiQualityBadge.toModel(): QualityBadge = when (this) {
    FfiQualityBadge.Uhd8k -> QualityBadge.Uhd8k
    FfiQualityBadge.Uhd4k -> QualityBadge.Uhd4k
    FfiQualityBadge.Qhd1440 -> QualityBadge.Qhd1440
    FfiQualityBadge.Hd1080 -> QualityBadge.Hd1080
    FfiQualityBadge.Hd720 -> QualityBadge.Hd720
    FfiQualityBadge.Sd -> QualityBadge.Sd
    FfiQualityBadge.DolbyVision -> QualityBadge.DolbyVision
    FfiQualityBadge.Hdr10Plus -> QualityBadge.Hdr10Plus
    FfiQualityBadge.Hdr10 -> QualityBadge.Hdr10
    FfiQualityBadge.Hlg -> QualityBadge.Hlg
    FfiQualityBadge.DolbyAtmos -> QualityBadge.DolbyAtmos
    FfiQualityBadge.DtsX -> QualityBadge.DtsX
    FfiQualityBadge.TrueHd -> QualityBadge.TrueHd
    FfiQualityBadge.DtsHd -> QualityBadge.DtsHd
    FfiQualityBadge.Surround71 -> QualityBadge.Surround71
    FfiQualityBadge.Surround61 -> QualityBadge.Surround61
    FfiQualityBadge.Surround51 -> QualityBadge.Surround51
    is FfiQualityBadge.FrameRate -> QualityBadge.FrameRate(fps.toInt())
}

fun FfiSourceKind.toModel(): SourceKind = when (this) {
    FfiSourceKind.LOCAL -> SourceKind.Local
    FfiSourceKind.SMB -> SourceKind.Smb
    FfiSourceKind.WEBDAV -> SourceKind.Webdav
    FfiSourceKind.JELLYFIN -> SourceKind.Jellyfin
    FfiSourceKind.EMBY -> SourceKind.Emby
    FfiSourceKind.PLEX -> SourceKind.Plex
}

fun SourceKind.toFfi(): FfiSourceKind = when (this) {
    SourceKind.Local -> FfiSourceKind.LOCAL
    SourceKind.Smb -> FfiSourceKind.SMB
    SourceKind.Webdav -> FfiSourceKind.WEBDAV
    SourceKind.Jellyfin -> FfiSourceKind.JELLYFIN
    SourceKind.Emby -> FfiSourceKind.EMBY
    SourceKind.Plex -> FfiSourceKind.PLEX
}

fun FfiCertificate.toModel(): Certificate = Certificate(
    sha256 = sha256,
    subject = subject,
    notBefore = notBefore,
    notAfter = notAfter,
)

fun FfiSourceState.toModel(): SourceState = when (this) {
    is FfiSourceState.Unknown -> SourceState.Unknown
    is FfiSourceState.Connecting -> SourceState.Connecting
    is FfiSourceState.Online -> SourceState.Online
    is FfiSourceState.Offline -> SourceState.Offline
    is FfiSourceState.WrongPassword -> SourceState.WrongPassword
    is FfiSourceState.CertificateUntrusted -> SourceState.CertificateUntrusted(certificate.toModel())
    is FfiSourceState.CertificateChanged -> SourceState.CertificateChanged(expected, presented.toModel())
    is FfiSourceState.KeychainUnavailable -> SourceState.KeychainUnavailable
    is FfiSourceState.NotFound -> SourceState.NotFound
}

fun FfiScanStatus.toModel(): ScanStatus = when (this) {
    FfiScanStatus.COMPLETED -> ScanStatus.Completed
    FfiScanStatus.INTERRUPTED -> ScanStatus.Interrupted
    FfiScanStatus.FAILED -> ScanStatus.Failed
}

fun FfiSourceInfo.toModel(): SourceItem = SourceItem(
    id = id.toLong(),
    kind = kind.toModel(),
    name = name,
    displayAddress = displayAddress,
    username = username,
    state = state.toModel(),
    lastConnectedAtEpochSec = lastConnectedAtEpochSec,
    lastScanAtEpochSec = lastScanAtEpochSec,
    lastScanResult = lastScanResult?.toModel(),
    libraryItemCount = libraryItemCount.toLong(),
    checkOnOpen = checkOnOpen,
)

fun FfiSourceStatus.toModel(): SourceStatus = SourceStatus(
    sourceId = sourceId.toLong(),
    state = state.toModel(),
    lastConnectedAtEpochSec = lastConnectedAtEpochSec,
)

fun FfiAddressProblem.toModel(): AddressProblem = when (this) {
    FfiAddressProblem.EMPTY -> AddressProblem.Empty
    FfiAddressProblem.INVALID_SYNTAX -> AddressProblem.InvalidSyntax
    FfiAddressProblem.INVALID_SCHEME -> AddressProblem.InvalidScheme
    FfiAddressProblem.MISSING_HOST -> AddressProblem.MissingHost
    FfiAddressProblem.INVALID_PORT -> AddressProblem.InvalidPort
    FfiAddressProblem.INVALID_PATH -> AddressProblem.InvalidPath
    FfiAddressProblem.UNSUPPORTED_KIND -> AddressProblem.UnsupportedKind
    FfiAddressProblem.INVALID_CREDENTIALS -> AddressProblem.InvalidCredentials
}

fun FolderSortField.toFfi(): FfiFolderSortField = when (this) {
    FolderSortField.Name -> FfiFolderSortField.NAME
    FolderSortField.Modified -> FfiFolderSortField.MODIFIED
    FolderSortField.Size -> FfiFolderSortField.SIZE
    FolderSortField.Duration -> FfiFolderSortField.DURATION
}

fun FolderOrder.toFfi(): FfiFolderOrder = FfiFolderOrder(field = field.toFfi(), descending = descending)

fun FfiFileCategory.toModel(): FileCategory = when (this) {
    FfiFileCategory.VIDEO -> FileCategory.Video
    FfiFileCategory.PHOTO -> FileCategory.Photo
    FfiFileCategory.SUBTITLE -> FileCategory.Subtitle
    FfiFileCategory.OTHER -> FileCategory.Other
}

fun FfiFolderKind.toModel(): FolderKind = when (this) {
    FfiFolderKind.AUTO -> FolderKind.Auto
    FfiFolderKind.MOVIE -> FolderKind.Movie
    FfiFolderKind.SHOW -> FolderKind.Show
}

fun FolderKind.toFfi(): FfiFolderKind = when (this) {
    FolderKind.Auto -> FfiFolderKind.AUTO
    FolderKind.Movie -> FfiFolderKind.MOVIE
    FolderKind.Show -> FfiFolderKind.SHOW
}

fun FfiPlayState.toModel(): PlayState = PlayState(
    fileId = fileId.toLong(),
    positionMs = positionMs.toLong(),
    durationMs = durationMs.toLong(),
    watched = watched,
    lastPlayedAtEpochSec = lastPlayedAtEpochSec,
    updatedAtEpochSec = updatedAtEpochSec,
)

fun FfiFolderEntry.toModel(): FolderEntry = FolderEntry(
    name = name,
    path = path,
    isFolder = isFolder,
    category = category?.toModel(),
    sizeBytes = sizeBytes?.toLong(),
    modifiedAtEpochSec = modifiedAtEpochSec,
    hidden = hidden,
    inLibrary = inLibrary,
    folderKind = folderKind?.toModel(),
    pinned = pinned,
    fileId = fileId?.toLong(),
    title = title,
    movieId = movieId?.toLong(),
    episodeId = episodeId?.toLong(),
    progress = progress?.toModel(),
    watched = watched,
    durationMs = durationMs?.toLong(),
    badges = badges.map { it.toModel() },
)

fun FfiRefreshProblem.toModel(): RefreshProblem = when (this) {
    FfiRefreshProblem.WRONG_PASSWORD -> RefreshProblem.WrongPassword
    FfiRefreshProblem.CERTIFICATE_UNTRUSTED -> RefreshProblem.CertificateUntrusted
    FfiRefreshProblem.CERTIFICATE_CHANGED -> RefreshProblem.CertificateChanged
    FfiRefreshProblem.OFFLINE -> RefreshProblem.Offline
    FfiRefreshProblem.TEMPORARILY_UNAVAILABLE -> RefreshProblem.TemporarilyUnavailable
    FfiRefreshProblem.PERMISSION_DENIED -> RefreshProblem.PermissionDenied
    FfiRefreshProblem.NOT_FOUND -> RefreshProblem.NotFound
    FfiRefreshProblem.OTHER -> RefreshProblem.Other
}

fun FfiFolderSnapshot.toModel(): FolderSnapshot = FolderSnapshot(
    path = path,
    entries = entries.map { it.toModel() },
    complete = complete,
    hiddenOtherCount = hiddenOtherCount.toLong(),
    readAtEpochSec = readAtEpochSec,
    readElapsedMs = readElapsedMs.toLong(),
    stale = stale,
    truncated = truncated,
    refreshProblem = refreshProblem?.toModel(),
)

fun FfiFolderSummary.toModel(): FolderSummary = FolderSummary(
    path = path,
    folderCount = folderCount.toLong(),
    videoCount = videoCount.toLong(),
    photoCount = photoCount.toLong(),
    subtitleCount = subtitleCount.toLong(),
    otherCount = otherCount.toLong(),
    locked = locked,
    lockedAccount = lockedAccount,
    over2000 = over2000,
    unreadable = unreadable,
)

fun FfiMetadataStatus.toModel(): MetadataStatus = when (this) {
    FfiMetadataStatus.OK -> MetadataStatus.Ok
    FfiMetadataStatus.OFFLINE -> MetadataStatus.Offline
    FfiMetadataStatus.NOT_CONFIGURED -> MetadataStatus.NotConfigured
    FfiMetadataStatus.KEY_REJECTED -> MetadataStatus.KeyRejected
}

fun FfiScanFailure.toModel(): ScanFailure = when (this) {
    FfiScanFailure.OFFLINE -> ScanFailure.Offline
    FfiScanFailure.WRONG_PASSWORD -> ScanFailure.WrongPassword
    FfiScanFailure.CERTIFICATE -> ScanFailure.Certificate
    FfiScanFailure.KEYCHAIN_UNAVAILABLE -> ScanFailure.KeychainUnavailable
    FfiScanFailure.NOT_FOUND -> ScanFailure.NotFound
    FfiScanFailure.SOURCE_REMOVED -> ScanFailure.SourceRemoved
    FfiScanFailure.STORAGE -> ScanFailure.Storage
    FfiScanFailure.OTHER -> ScanFailure.Other
}

fun FfiScanPhase.toModel(): ScanPhase = when (this) {
    is FfiScanPhase.Queued -> ScanPhase.Queued
    is FfiScanPhase.Listing -> ScanPhase.Listing
    is FfiScanPhase.Identifying -> ScanPhase.Identifying(
        recognized = recognized.toLong(),
        filesDone = filesDone.toLong(),
        filesTotal = filesTotal.toLong(),
        listingDone = listingDone,
    )
    is FfiScanPhase.Completed -> ScanPhase.Completed(
        added = added.toLong(),
        unmatched = unmatched.toLong(),
        metadata = metadata.toModel(),
    )
    is FfiScanPhase.Failed -> ScanPhase.Failed(reason.toModel())
    is FfiScanPhase.Cancelled -> ScanPhase.Cancelled
}

fun FfiScanState.toModel(): ScanState = ScanState(
    sourceId = sourceId.toLong(),
    path = path,
    phase = phase.toModel(),
)

fun SourceDraft.toFfi(): FfiSourceDraft = FfiSourceDraft(
    kind = kind.toFfi(),
    address = address,
    username = username,
    password = password,
    domain = domain,
    trustedCertificate = trustedCertificate,
)

fun FfiDraftInfo.toModel(kind: SourceKind): DraftInfo = DraftInfo(
    kind = kind,
    suggestedName = suggestedName ?: canonicalAddress,
    displayAddress = canonicalAddress,
)

fun ConnectionUpdate.toFfi(): FfiConnectionUpdate = FfiConnectionUpdate(
    address = address,
    username = username,
    password = if (keepPassword) null else password,
    clearPassword = !keepPassword && password == null,
    domain = domain,
    trustedCertificate = trustedCertificate,
)

fun FolderSelection.toFfi(): FfiFolderSelection = FfiFolderSelection(path = path, kind = kind.toFfi())

fun FfiLibraryFolderRule.toModel(): LibraryFolderRule = LibraryFolderRule(
    path = path,
    included = included,
    kind = kind.toModel(),
)

fun LibraryFolderRule.toFfi(): FfiLibraryFolderRule = FfiLibraryFolderRule(
    path = path,
    included = included,
    kind = kind.toFfi(),
)

fun FfiFolderSuggestions.toModel(): FolderSuggestions = FolderSuggestions(
    folders = items.map {
        SuggestedFolder(
            path = it.path,
            name = it.name,
            videoCount = it.videoCount.toLong(),
            over2000 = false,
            locked = it.locked,
            kind = it.kind?.toModel() ?: FolderKind.Auto,
        )
    },
    complete = complete,
)

// MARK: - Library & Browse

fun FfiMediaType.toModel(): MediaType = when (this) {
    FfiMediaType.MOVIE -> MediaType.Movie
    FfiMediaType.SHOW -> MediaType.Show
}

fun FfiHdrFormat.toModel(): HdrFormat = when (this) {
    FfiHdrFormat.SDR -> HdrFormat.Sdr
    FfiHdrFormat.HDR10 -> HdrFormat.Hdr10
    FfiHdrFormat.HDR10_PLUS -> HdrFormat.Hdr10Plus
    FfiHdrFormat.HLG -> HdrFormat.Hlg
    FfiHdrFormat.DOLBY_VISION -> HdrFormat.DolbyVision
}

fun FfiTrackKind.toModel(): TrackKind = when (this) {
    FfiTrackKind.VIDEO -> TrackKind.Video
    FfiTrackKind.AUDIO -> TrackKind.Audio
    FfiTrackKind.SUBTITLE -> TrackKind.Subtitle
}

fun FfiFileTrack.toModel(): FileTrack = FileTrack(
    kind = kind.toModel(),
    codec = codec,
    language = language,
    title = title,
    channels = channels?.toInt(),
    profile = profile,
    isDefault = isDefault,
    isForced = isForced,
    isExternal = isExternal,
)

fun FfiFileMetadata.toModel(): FileMetadata = FileMetadata(
    sizeBytes = sizeBytes.toLong(),
    durationMs = durationMs?.toLong(),
    width = width?.toInt(),
    height = height?.toInt(),
    videoCodec = videoCodec,
    hdrFormat = hdrFormat?.toModel(),
    audioCodec = audioCodec,
    audioChannels = audioChannels?.toInt(),
)

fun FfiLibraryFile.toModel(): LibraryFile = LibraryFile(
    id = id.toLong(),
    sourceId = sourceId.toLong(),
    locator = locator,
    metadata = metadata.toModel(),
)

fun FfiItemProgress.toModel(): PlaybackProgress = PlaybackProgress(
    positionMs = positionMs.toLong(),
    durationMs = durationMs.toLong(),
    watched = watched,
    fileId = fileId.toLong(),
    updatedAtEpochSec = lastPlayedAtEpochSec,
)

fun FfiSearchProgress.toModel(watched: Boolean, fileId: Long? = null): PlaybackProgress = PlaybackProgress(
    positionMs = positionMs.toLong(),
    durationMs = durationMs.toLong(),
    watched = watched,
    fileId = fileId,
)

fun FfiPlayAction.toModel(): PlayAction = PlayAction(
    kind = when (kind) {
        FfiPlayActionKind.PLAY -> PlayAction.Kind.Play
        FfiPlayActionKind.RESUME -> PlayAction.Kind.Resume
        FfiPlayActionKind.REPLAY -> PlayAction.Kind.Replay
    },
    fileId = fileId.toLong(),
    startMs = startMs.toLong(),
    available = available,
)

fun FfiMovie.toModel(): Movie = Movie(
    id = id.toLong(),
    title = title,
    originalTitle = originalTitle,
    sortTitle = sortTitle,
    year = year?.toInt(),
    overview = overview,
    runtimeMs = runtimeMs?.toLong(),
    rating = rating,
    genres = genres,
)

fun FfiShow.toModel(): Show = Show(
    id = id.toLong(),
    title = title,
    originalTitle = originalTitle,
    sortTitle = sortTitle,
    year = year?.toInt(),
    overview = overview,
    rating = rating,
    genres = genres,
)

fun FfiSeason.toModel(): Season = Season(
    id = id.toLong(),
    showId = showId.toLong(),
    seasonNumber = seasonNumber.toInt(),
    title = title,
    overview = overview,
)

fun FfiEpisode.toModel(): Episode = Episode(
    id = id.toLong(),
    showId = showId.toLong(),
    seasonId = seasonId.toLong(),
    seasonNumber = seasonNumber.toInt(),
    episodeNumber = episodeNumber.toInt(),
    title = title,
    originalTitle = originalTitle,
    overview = overview,
    runtimeMs = runtimeMs?.toLong(),
    rating = rating,
)

fun FfiCredit.toModel(): Credit = Credit(
    person = Person(id = person.id.toLong(), name = person.name),
    role = role,
    department = department,
    character = character,
    order = order.toInt(),
)

private fun formatTrackSummary(track: FfiFileTrack): String {
    val lang = track.language?.takeIf { it.isNotBlank() }?.let { code ->
        val loc = Locale.forLanguageTag(code)
        loc.getDisplayLanguage(Locale.getDefault()).ifBlank { code.uppercase(Locale.ROOT) }
    }
    val parts = buildList {
        if (lang != null) add(lang)
        val title = track.title?.takeIf { it.isNotBlank() && !it.equals(lang, ignoreCase = true) }
        if (title != null) add(title)
        val codec = track.codec?.takeIf { it.isNotBlank() }?.uppercase(Locale.ROOT)
        if (codec != null && track.kind == FfiTrackKind.AUDIO) add(codec)
    }
    return parts.joinToString(" · ").ifBlank { track.title ?: track.language ?: "" }
}

fun FfiMovieVersion.toModel(): MovieVersion {
    val audio = tracks.filter { it.kind == FfiTrackKind.AUDIO }.map(::formatTrackSummary).filter { it.isNotBlank() }
    val subs = tracks.filter { it.kind == FfiTrackKind.SUBTITLE }.map(::formatTrackSummary).filter { it.isNotBlank() }
    val mbps = bitRateBps?.toDouble()?.div(1_000_000.0) ?: 0.0
    return MovieVersion(
        file = file.toModel(),
        sourceName = sourceName,
        sourceAvailable = sourceAvailable,
        available = available,
        manualLink = manualLink,
        resumePositionMs = resumePositionMs?.toLong(),
        qualities = listOf(MediaQuality(id = "original", bitrateMbps = mbps, labelKey = "original", directPlay = true)),
        audioTracks = audio,
        subtitleTracks = subs,
        badges = badges.map { it.toModel() },
    )
}

fun FfiMovieDetail.toModel(): MovieDetail {
    val mappedVersions = versions.map { it.toModel() }
    val defaultVersion = mappedVersions.firstOrNull { it.file.id == defaultFileId?.toLong() } ?: mappedVersions.firstOrNull()
    return MovieDetail(
        movie = movie.toModel(),
        versions = mappedVersions,
        people = people.map { it.toModel() },
        progress = progress?.toModel(),
        artwork = Artwork(
            posterKey = poster?.toImageRef()?.toKey(),
            backdropKey = backdrop?.toImageRef()?.toKey(),
            logoKey = logo?.toImageRef()?.toKey(),
        ),
        audioTracks = defaultVersion?.audioTracks.orEmpty(),
        subtitleTracks = defaultVersion?.subtitleTracks.orEmpty(),
    )
}

fun FfiNextUp.toModel(): NextUp = NextUp(
    seasonId = seasonId.toLong(),
    episodeId = episodeId.toLong(),
    seasonNumber = seasonNumber.toInt(),
    episodeNumber = episodeNumber.toInt(),
    fileId = action.fileId.toLong(),
    startMs = action.startMs.toLong(),
    inProgress = action.kind == FfiPlayActionKind.RESUME,
    available = action.available,
)

fun FfiEpisodeWithProgress.toModel(): EpisodeWithProgress {
    val libFile = if (fileId != null && sourceId != null && locator != null) {
        LibraryFile(
            id = fileId!!.toLong(),
            sourceId = sourceId!!.toLong(),
            locator = locator!!,
            metadata = FileMetadata(
                sizeBytes = sizeBytes?.toLong() ?: 0L,
                durationMs = durationMs?.toLong(),
                hdrFormat = hdrFormat?.toModel(),
            ),
        )
    } else null
    return EpisodeWithProgress(
        episode = episode.toModel(),
        progress = progress?.toModel(),
        available = available,
        fileId = fileId?.toLong(),
        stillKey = still?.toImageRef()?.toKey(),
        file = libFile,
        sourceName = sourceName,
        badges = badges.map { it.toModel() },
    )
}

fun FfiShowDetail.toModel(): ShowDetail = ShowDetail(
    show = show.toModel(),
    seasons = seasons.map { s ->
        SeasonDetail(
            season = s.season.toModel(),
            episodes = s.episodes.map { it.toModel() },
        )
    },
    people = people.map { it.toModel() },
    artwork = Artwork(
        posterKey = poster?.toImageRef()?.toKey(),
        backdropKey = backdrop?.toImageRef()?.toKey(),
        logoKey = logo?.toImageRef()?.toKey(),
    ),
    nextUp = nextUp?.toModel(),
    badges = badges.map { it.toModel() },
)

fun FfiFileDetail.toModel(): FileDetail = FileDetail(
    file = file.toModel(),
    sourceName = sourceName,
    tracks = tracks.map { it.toModel() },
)

fun WallQuery.toFfiFilter(): FfiLibraryFilter = FfiLibraryFilter(
    mediaType = null,
    sourceId = null,
    watched = if (unwatched) false else null,
    genre = genre,
    yearMin = year?.toUShort(),
    yearMax = year?.toUShort(),
    resolution = if (uhd4K) FfiResolutionBucket.UHD4K else null,
    hdrFormat = null,
    keyword = null,
    category = when (category) {
        WallCategory.All -> null
        WallCategory.Movie -> FfiLibraryCategory.MOVIE
        WallCategory.Show -> FfiLibraryCategory.SHOW
        WallCategory.Animation -> FfiLibraryCategory.ANIMATION
    },
    longUnwatchedDays = if (longUnwatched) 30u else null,
    anyHdr = hdr,
)

fun WallSort.toFfi(): FfiLibrarySort = when (this) {
    WallSort.AddedAt -> FfiLibrarySort.ADDED_AT
    WallSort.Title -> FfiLibrarySort.TITLE
    WallSort.Year -> FfiLibrarySort.YEAR
    WallSort.Rating -> FfiLibrarySort.RATING
}

fun SortDirection.toFfi(): FfiSortDirection = when (this) {
    SortDirection.Ascending -> FfiSortDirection.ASC
    SortDirection.Descending -> FfiSortDirection.DESC
}

fun FfiLibraryItem.toModel(): WallItem = WallItem(
    mediaType = mediaType.toModel(),
    id = id.toLong(),
    title = title,
    originalTitle = originalTitle,
    year = year?.toInt(),
    overview = overview,
    rating = rating,
    genres = genres,
    addedAtEpochSec = addedAtEpochSec,
    watched = watched,
    lastPlayedAtEpochSec = lastPlayedAtEpochSec,
    available = available,
    indexLetter = indexLetter,
    poster = poster.toImageRef(),
    progressPercent = progressPercent?.toInt(),
    seasonCount = seasonCount?.toInt(),
    unwatchedEpisodes = unwatchedEpisodes?.toInt(),
    badges = badges.map { it.toModel() },
)

fun FfiLibraryPage.toModel(): WallPage = WallPage(
    items = items.map { it.toModel() },
    total = total.toInt(),
    revision = revision.toLong(),
)

fun FfiLibrarySection.toModel(): WallSection = WallSection(
    label = when (val l = label) {
        is FfiSectionLabel.Letter -> WallSectionLabel.Letter(l.letter)
        is FfiSectionLabel.Year -> WallSectionLabel.Year(l.year?.toInt())
        is FfiSectionLabel.Month -> WallSectionLabel.Month(l.year, l.month.toInt())
        is FfiSectionLabel.Rating -> WallSectionLabel.Rating(l.rating)
    },
    startIndex = startIndex.toInt(),
)

fun FfiContinueWatchingItem.toModel(): ContinueItem = ContinueItem(
    movie = movie?.toModel(),
    show = show?.toModel(),
    episode = episode?.toModel(),
    file = file?.toModel(),
    fileId = fileId.toLong(),
    available = available,
    positionMs = positionMs.toLong(),
    durationMs = durationMs.toLong(),
    lastActivityAtEpochSec = lastActivityAtEpochSec,
    poster = poster.toImageRef(),
    backdrop = backdrop.toImageRef(),
    logo = logo.toImageRef(),
    still = still.toImageRef(),
    pauseFrame = pauseFrame.toImageRef(),
    action = action.toModel(),
    previousSeasonNumber = previousSeasonNumber?.toInt(),
    previousEpisodeNumber = previousEpisodeNumber?.toInt(),
)

fun FfiLibraryOverview.toModel(scan: ScanProgress?): LibraryOverview = LibraryOverview(
    hasSources = hasSources,
    allCount = allCount.toInt(),
    movieCount = movieCount.toInt(),
    showCount = showCount.toInt(),
    animationCount = animationCount.toInt(),
    years = years.map { YearCount(it.year.toInt(), it.count.toInt()) },
    genres = genres.map { GenreCount(it.genre, it.count.toInt()) },
    offlineSources = offlineSources.map { OfflineSource(it.sourceId.toLong(), it.name, it.affectedCount.toInt()) },
    scan = scan,
    unrecognized = unrecognized?.let {
        UnrecognizedSummary(
            sourceId = it.sourceId.toLong(),
            sourceName = it.sourceName,
            folder = it.folder,
            videoCount = it.videoCount.toInt(),
        )
    },
)

// MARK: - Search

fun SearchScope.toFfi(): FfiSearchScope = FfiSearchScope(
    sourceId = sourceId.toULong(),
    folder = folder,
)

fun FfiSearchMedia.toModel(): SearchMedia = SearchMedia(
    mediaType = mediaType.toModel(),
    mediaId = id.toLong(),
    title = title,
    originalTitle = originalTitle,
    year = year?.toInt(),
    genres = genres,
    poster = poster.toImageRef(),
    progress = progress?.toModel(watched = watched),
    nextUp = nextUp?.toModel(),
    watched = watched,
    available = available,
    matchedPerson = matchedPerson,
)

fun FfiSearchEpisode.toModel(): SearchEpisode = SearchEpisode(
    id = episodeId.toLong(),
    showId = showId.toLong(),
    showTitle = showTitle,
    seasonNumber = seasonNumber.toInt(),
    episodeNumber = episodeNumber.toInt(),
    title = title,
    still = still.toImageRef(),
    fileId = fileId.toLong(),
    progress = progress?.toModel(watched = watched, fileId = fileId.toLong()),
    watched = watched,
    available = available,
)

fun FfiSearchFile.toModel(): SearchFile = SearchFile(
    sourceId = sourceId.toLong(),
    sourceName = sourceName,
    path = path,
    fileId = fileId?.toLong(),
    isDirectory = isDir,
    sizeBytes = sizeBytes.toLong(),
    owner = owner?.let { o ->
        when (o) {
            is FfiSearchFileOwner.Movie -> SearchFile.Owner.Movie(id = o.movieId.toLong(), title = o.title)
            is FfiSearchFileOwner.Episode -> SearchFile.Owner.Episode(
                id = o.episodeId.toLong(),
                showId = o.showId.toLong(),
                showTitle = o.showTitle,
                seasonNumber = o.seasonNumber.toInt(),
                episodeNumber = o.episodeNumber.toInt(),
                title = o.title,
            )
        }
    },
    available = available,
)

fun FfiSearchPerson.toModel(): SearchPerson = SearchPerson(
    id = id.toLong(),
    name = name,
    avatar = avatar.toImageRef(),
    workCount = workCount.toInt(),
)

fun FfiSearchResults.toModel(): SearchResults = SearchResults(
    here = SearchGroup(here.items.map { it.toModel() }, here.hasMore),
    best = best?.toModel(),
    media = SearchGroup(media.items.map { it.toModel() }, media.hasMore),
    episodes = SearchGroup(episodes.items.map { it.toModel() }, episodes.hasMore),
    files = SearchGroup(files.items.map { it.toModel() }, files.hasMore),
    people = SearchGroup(people.items.map { it.toModel() }, people.hasMore),
)
