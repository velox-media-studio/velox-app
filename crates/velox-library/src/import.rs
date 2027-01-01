//! Imports the libraries of a media server, in place of scanning folders.

use crate::LibraryError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;
use velox_mediaserver::{
    CollectionKind, HdrKind, ItemQuery, Library, MediaItem, MediaKind, MediaSort, QueryDetail,
    TrackKind as ServerTrackKind,
};
use velox_model::library::{
    CreditInput, EpisodeScrape, FileProbe, FileTrack, ImageKind, MovieScrape, ShowScrape, TrackKind,
};
use velox_model::quality::AudioKind;
use velox_model::HdrFormat;
use velox_protocol::ProtocolError;
use velox_scan::ScanOutcome;
use velox_sources::media_server::{
    image_path, library_folder, library_versions, video_path, MediaServerFileSystem, ServerImage,
};
use velox_storage::{
    ServerEntry, ServerFile, ServerImageRef, ServerPageReport, ServerPlayed, VeloxDatabase,
};

const PAGE_SIZE: u32 = 200;
/// Lists of ids alone are cheap for the server.
const IDS_PAGE_SIZE: u32 = 1000;
const MIN_PAGE_SIZE: u32 = 25;
/// How far before the last import an incremental one asks again. A day, so
/// that a difference between the two clocks loses nothing.
const OVERLAP_SEC: i64 = 24 * 3600;
const MAX_ACTORS: usize = 30;
const MAX_EPISODES_IN_FILE: u32 = 20;

#[derive(Debug)]
pub(crate) struct ImportSummary {
    pub outcome: ScanOutcome,
    pub files_seen: u64,
    pub files_marked_missing: u64,
    pub movies: u64,
    pub shows: u64,
    pub episodes: u64,
}

/// Why an import stopped early.
enum Stop {
    Cancelled,
    Server(ProtocolError),
    Library(LibraryError),
}

impl From<LibraryError> for Stop {
    fn from(error: LibraryError) -> Self {
        Stop::Library(error)
    }
}

struct Import<'a> {
    db: &'a Arc<VeloxDatabase>,
    server: &'a MediaServerFileSystem,
    source_id: u64,
    cancel: &'a CancellationToken,
    publish: &'a (dyn Fn(u64, u64, u64) + Send + Sync),
    summary: ImportSummary,
    listed: u64,
    expected: u64,
    /// Series waiting for their first episode, which says where they belong.
    held: HashMap<String, ServerEntry>,
    /// What the pages of this pass could not bring up to date.
    report: ServerPageReport,
    /// The last library was not listed to the end.
    incomplete: bool,
}

/// What one complete pass over a library has seen.
#[derive(Default)]
struct Seen {
    locators: HashSet<String>,
    items: HashSet<String>,
    /// Listed items that were not imported; their files are still there.
    unimported: HashSet<String>,
    playable: u64,
    skipped: bool,
}

pub(crate) async fn import(
    db: &Arc<VeloxDatabase>,
    server: &MediaServerFileSystem,
    source_id: u64,
    scope: &str,
    full: bool,
    cancel: &CancellationToken,
    publish: &(dyn Fn(u64, u64, u64) + Send + Sync),
) -> Result<ImportSummary, LibraryError> {
    let started = now_epoch_sec();
    let mut import = Import {
        db,
        server,
        source_id,
        cancel,
        publish,
        summary: ImportSummary {
            outcome: ScanOutcome::Completed,
            files_seen: 0,
            files_marked_missing: 0,
            movies: 0,
            shows: 0,
            episodes: 0,
        },
        listed: 0,
        expected: 0,
        held: HashMap::new(),
        report: ServerPageReport::default(),
        incomplete: false,
    };
    match import.run(scope, full).await {
        Ok(()) => {
            let (scope, files) = (scope.to_string(), import.summary.files_seen);
            blocking(db, move |db| {
                db.record_server_import(source_id, &scope, started, files)
            })
            .await?;
        }
        Err(Stop::Cancelled) => import.summary.outcome = ScanOutcome::Cancelled,
        Err(Stop::Server(error)) => {
            // The error text can hold the address; log its kind only.
            let offline = matches!(
                error,
                ProtocolError::Unreachable(_) | ProtocolError::Timeout(_)
            );
            tracing::warn!(source_id, offline, "server import stopped");
            import.summary.outcome = if offline {
                ScanOutcome::Offline
            } else {
                ScanOutcome::Failed
            };
        }
        Err(Stop::Library(error)) => return Err(error),
    }
    Ok(import.summary)
}

async fn blocking<T: Send + 'static>(
    db: &Arc<VeloxDatabase>,
    run: impl FnOnce(&VeloxDatabase) -> Result<T, velox_storage::StorageError> + Send + 'static,
) -> Result<T, LibraryError> {
    let db = Arc::clone(db);
    tokio::task::spawn_blocking(move || run(&db))
        .await
        .map_err(|error| LibraryError::TaskFailed(error.to_string()))?
        .map_err(LibraryError::Storage)
}

impl Import<'_> {
    async fn run(&mut self, scope: &str, full: bool) -> Result<(), Stop> {
        let libraries = tokio::select! {
            _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
            page = self.server.request(|server| async move { server.list_libraries().await }) => {
                page.map_err(Stop::Server)?.libraries
            }
        };
        for library in libraries {
            if kinds_of(library.collection_type).is_empty() {
                continue;
            }
            let folder = library_folder(&[&library.id]);
            let in_scope =
                scope.is_empty() || scope == folder || scope.starts_with(&format!("{folder}/"));
            let (source_id, path) = (self.source_id, folder.clone());
            let rule = blocking(self.db, move |db| {
                db.effective_folder_rule(source_id, &path)
            })
            .await?;
            if in_scope && rule.included {
                self.library(&library, &folder, full).await?;
            }
        }
        Ok(())
    }

    async fn library(&mut self, library: &Library, folder: &str, full: bool) -> Result<(), Stop> {
        let key = format!("server_import.{}.{folder}", self.source_id);
        let read = key.clone();
        let last = blocking(self.db, move |db| db.get_setting(&read)).await?;
        let mut since = last
            .and_then(|text| text.parse::<i64>().ok())
            .filter(|_| !full)
            .map(|at| at - OVERLAP_SEC);
        loop {
            let started = now_epoch_sec();
            let counts = (
                self.summary.movies,
                self.summary.shows,
                self.summary.episodes,
                self.summary.files_seen,
                self.listed,
                self.expected,
            );
            self.held.clear();
            self.report = ServerPageReport::default();
            let mut seen = Seen::default();
            // Episodes before seasons: a season is described once it has them.
            for kind in kinds_of(library.collection_type) {
                let detail = match kind {
                    MediaKind::Movie | MediaKind::Series => QueryDetail::Library,
                    _ => QueryDetail::LibraryNoPeople,
                };
                self.list(library, *kind, since, detail, &mut seen).await?;
            }
            // Series without a new episode only update what is there.
            let rest: Vec<ServerEntry> = self.held.drain().map(|(_, show)| show).collect();
            self.write(rest).await?;
            if since.is_some() && self.report != ServerPageReport::default() {
                // Only a full listing has the episodes this one left behind.
                (
                    self.summary.movies,
                    self.summary.shows,
                    self.summary.episodes,
                    self.summary.files_seen,
                    self.listed,
                    self.expected,
                ) = counts;
                since = None;
                continue;
            }
            if self.report.skipped_episodes > 0 {
                tracing::warn!(
                    source_id = self.source_id,
                    episodes = self.report.skipped_episodes,
                    "episodes without a series were not imported"
                );
            }
            self.finish(library, folder, since, seen).await?;
            if !self.incomplete {
                blocking(self.db, move |db| {
                    db.set_setting(&key, &started.to_string())
                })
                .await?;
            }
            return Ok(());
        }
    }

    /// Marks what is gone, once a library was listed to the end.
    async fn finish(
        &mut self,
        library: &Library,
        folder: &str,
        since: Option<i64>,
        seen: Seen,
    ) -> Result<(), Stop> {
        let mut present = Seen::default();
        if since.is_some() {
            for kind in kinds_of(library.collection_type) {
                if matches!(kind, MediaKind::Movie | MediaKind::Episode) {
                    self.list(library, *kind, None, QueryDetail::IdsOnly, &mut present)
                        .await?;
                }
            }
        }
        self.incomplete = seen.skipped || present.skipped;
        // A server that suddenly lists nothing is not believed.
        let listed = if since.is_some() {
            present.items.len() as u64
        } else {
            seen.playable
        };
        if !self.incomplete && listed > 0 {
            let (source_id, folder) = (self.source_id, folder.to_string());
            let incremental = since.is_some();
            let encoded = |ids: &HashSet<String>| -> HashSet<String> {
                ids.iter().map(|id| library_folder(&[id])).collect()
            };
            let present = encoded(&present.items);
            let changed = encoded(&seen.items);
            let unimported = encoded(&seen.unimported);
            let locators = seen.locators;
            self.summary.files_marked_missing += blocking(self.db, move |db| {
                db.mark_server_files_missing(source_id, &folder, &|locator| {
                    let item = item_of(locator);
                    let kept = locators.contains(locator) || unimported.contains(item);
                    if !incremental {
                        return kept;
                    }
                    present.contains(item) && (!changed.contains(item) || kept)
                })
            })
            .await?;
        }
        Ok(())
    }

    /// Lists every item of one kind in a library, page by page.
    async fn list(
        &mut self,
        library: &Library,
        kind: MediaKind,
        since: Option<i64>,
        detail: QueryDetail,
        seen: &mut Seen,
    ) -> Result<(), Stop> {
        let mut start = 0u32;
        let mut limit = if detail == QueryDetail::IdsOnly {
            IDS_PAGE_SIZE
        } else {
            PAGE_SIZE
        };
        // The total the first page announced, and what has been listed.
        let mut total = None;
        let mut ids = HashSet::new();
        let mut last: Option<String> = None;
        loop {
            let query = ItemQuery {
                parent_id: Some(library.id.clone()),
                start_index: start,
                limit: Some(limit),
                kinds: vec![kind],
                recursive: true,
                sort_by: Some(MediaSort::DateCreated),
                min_date_saved_epoch_sec: since,
                detail,
                ..ItemQuery::default()
            };
            let query = &query;
            let page = tokio::select! {
                _ = self.cancel.cancelled() => return Err(Stop::Cancelled),
                page = self.server.request(|server| async move { server.list_items(query).await }) => page,
            };
            let page = match page {
                Ok(page) => page,
                Err(ProtocolError::Timeout(_)) if limit > MIN_PAGE_SIZE => {
                    limit = (limit / 2).max(MIN_PAGE_SIZE);
                    continue;
                }
                Err(error) => return Err(Stop::Server(error)),
            };
            let got = page.items.len() as u32 + page.skipped;
            seen.skipped |= page.skipped > 0;
            if last.is_none() {
                total = page.total;
                if detail != QueryDetail::IdsOnly {
                    self.expected += u64::from(total.unwrap_or(0));
                }
            }
            seen.skipped |= page.total != total;
            let mut items = page.items;
            // Pages overlap by one item. If it is not where it was, something
            // before it left the list, and an item slipped past unseen even
            // when as many were added.
            if let Some(last) = &last {
                if items.first().is_some_and(|item| &item.id == last) {
                    items.remove(0);
                } else {
                    seen.skipped = true;
                }
            }
            if let Some(item) = items.last() {
                last = Some(item.id.clone());
            }
            ids.extend(items.iter().map(|item| item.id.clone()));
            if detail == QueryDetail::IdsOnly {
                seen.items.extend(items.into_iter().map(|item| item.id));
            } else {
                self.listed += items.len() as u64;
                self.apply(library, items, seen).await?;
                (self.publish)(
                    self.listed,
                    self.expected.max(self.listed),
                    self.summary.movies + self.summary.shows,
                );
            }
            let end = start + got;
            let ended = match page.total {
                Some(total) => end >= total,
                None => got < limit,
            };
            if got <= 1 || ended {
                seen.skipped |= total.is_some_and(|total| ids.len() != total as usize);
                return Ok(());
            }
            start = end - 1;
        }
    }

    async fn apply(
        &mut self,
        library: &Library,
        items: Vec<MediaItem>,
        seen: &mut Seen,
    ) -> Result<(), Stop> {
        let mut entries = Vec::new();
        for item in items {
            seen.items.insert(item.id.clone());
            let Some(entry) = entry_of(&library.id, &item) else {
                seen.unimported.insert(item.id.clone());
                continue;
            };
            let files: &[ServerFile] = match &entry {
                ServerEntry::Movie { files, .. } => {
                    self.summary.movies += 1;
                    files
                }
                ServerEntry::Episode {
                    series_id, files, ..
                } => {
                    if let Some(show) = self.held.remove(series_id) {
                        self.summary.shows += 1;
                        entries.push(show);
                    }
                    self.summary.episodes += 1;
                    files
                }
                ServerEntry::Show { item_id, .. } => {
                    self.held.insert(item_id.clone(), entry);
                    continue;
                }
                ServerEntry::Season { .. } => &[],
            };
            self.summary.files_seen += files.len() as u64;
            seen.playable += files.len() as u64;
            seen.locators
                .extend(files.iter().map(|file| file.locator.clone()));
            // A disc is not imported, but may have been played from the folder.
            if let Some((folder, _)) = files.first().and_then(|f| f.locator.rsplit_once('/')) {
                seen.locators.extend(
                    item.versions
                        .iter()
                        .filter(|version| version.disc)
                        .map(|version| video_path(folder, &item.id, version)),
                );
            }
            entries.push(entry);
        }
        self.write(entries).await
    }

    async fn write(&mut self, entries: Vec<ServerEntry>) -> Result<(), Stop> {
        let source_id = self.source_id;
        let report = blocking(self.db, move |db| {
            db.apply_server_page(source_id, &entries)
        })
        .await?;
        self.report.skipped_episodes += report.skipped_episodes;
        self.report.moved_shows += report.moved_shows;
        Ok(())
    }
}

/// What a library of this type holds. Home videos and the rest stay in the
/// file source only.
fn kinds_of(collection: CollectionKind) -> &'static [MediaKind] {
    match collection {
        CollectionKind::Movies => &[MediaKind::Movie],
        CollectionKind::TvShows => &[MediaKind::Series, MediaKind::Episode, MediaKind::Season],
        CollectionKind::Unknown => &[
            MediaKind::Movie,
            MediaKind::Series,
            MediaKind::Episode,
            MediaKind::Season,
        ],
        _ => &[],
    }
}

/// The encoded item id a video path was made from.
fn item_of(locator: &str) -> &str {
    let file = locator.rsplit('/').next().unwrap_or(locator);
    file.split('.').next().unwrap_or(file)
}

fn entry_of(library_id: &str, item: &MediaItem) -> Option<ServerEntry> {
    match item.kind {
        MediaKind::Movie => {
            let files = files_of(&library_folder(&[library_id]), item);
            let images = images_of(&files.first()?.locator, item, ImageKind::Poster);
            Some(ServerEntry::Movie {
                item_id: item.id.clone(),
                scrape: MovieScrape {
                    title: item.name.clone(),
                    original_title: item.original_title.clone(),
                    sort_title: None,
                    year: year_of(item),
                    overview: item.overview.clone(),
                    runtime_ms: Some(item.duration_ms).filter(|ms| *ms > 0),
                    rating: item.rating,
                    genres: item.genres.clone(),
                    tmdb_id: item.tmdb_id,
                    imdb_id: item.imdb_id.clone(),
                    people: people_of(item),
                    images: Vec::new(),
                },
                images,
                files,
            })
        }
        MediaKind::Series => {
            let path = library_folder(&[library_id, &item.id]);
            Some(ServerEntry::Show {
                item_id: item.id.clone(),
                folder: path.clone(),
                scrape: ShowScrape {
                    title: item.name.clone(),
                    original_title: item.original_title.clone(),
                    sort_title: None,
                    year: year_of(item),
                    overview: item.overview.clone(),
                    rating: item.rating,
                    genres: item.genres.clone(),
                    tmdb_id: item.tmdb_id,
                    imdb_id: item.imdb_id.clone(),
                    people: people_of(item),
                    images: Vec::new(),
                },
                images: images_of(&path, item, ImageKind::Poster),
            })
        }
        MediaKind::Season => {
            let series_id = item.series_id.clone()?;
            let path = library_folder(&[library_id, &series_id, &item.id]);
            Some(ServerEntry::Season {
                item_id: item.id.clone(),
                season_number: item.index_number?,
                title: Some(item.name.clone()),
                overview: item.overview.clone(),
                images: images_of(&path, item, ImageKind::Poster),
                series_id,
            })
        }
        MediaKind::Episode => {
            if item.is_virtual {
                return None;
            }
            let series_id = item.series_id.clone()?;
            let first = item.index_number?;
            let last = item
                .index_number_end
                .unwrap_or(first)
                .clamp(first, first.saturating_add(MAX_EPISODES_IN_FILE));
            let folder = match &item.season_id {
                Some(season) => library_folder(&[library_id, &series_id, season]),
                None => library_folder(&[library_id, &series_id]),
            };
            let files = files_of(&folder, item);
            let images = images_of(&files.first()?.locator, item, ImageKind::Still);
            Some(ServerEntry::Episode {
                item_id: item.id.clone(),
                season_number: item.parent_index_number?,
                episode_numbers: (first..=last).collect(),
                scrape: EpisodeScrape {
                    episode_number: first,
                    title: item.name.clone(),
                    original_title: item.original_title.clone(),
                    overview: item.overview.clone(),
                    runtime_ms: Some(item.duration_ms).filter(|ms| *ms > 0),
                    rating: item.rating,
                    tmdb_id: item.tmdb_id,
                    people: people_of(item),
                    images: Vec::new(),
                },
                images,
                files,
                series_id,
            })
        }
        _ => None,
    }
}

fn year_of(item: &MediaItem) -> Option<u16> {
    item.production_year.or_else(|| {
        item.premiere_date
            .as_deref()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse().ok())
    })
}

fn people_of(item: &MediaItem) -> Vec<CreditInput> {
    let mut actors = 0;
    item.people
        .iter()
        .enumerate()
        .filter_map(|(order, person)| {
            let (role, department) = match person.kind.as_str() {
                "Actor" | "GuestStar" => {
                    actors += 1;
                    if actors > MAX_ACTORS {
                        return None;
                    }
                    ("cast", None)
                }
                "Director" => ("crew", Some("Directing")),
                "Writer" => ("crew", Some("Writing")),
                _ => return None,
            };
            Some(CreditInput {
                name: person.name.clone(),
                tmdb_id: None,
                role: role.to_string(),
                department: department.map(str::to_string),
                character: person.role.clone().filter(|_| role == "cast"),
                order: order as i64,
            })
        })
        .collect()
}

/// `path` is any path of the item; `primary` is what its main image is here.
fn images_of(path: &str, item: &MediaItem, primary: ImageKind) -> Vec<ServerImageRef> {
    let mut images = Vec::new();
    if let Some(tag) = &item.primary_image_tag {
        images.push(ServerImageRef {
            kind: primary,
            path: image_path(path, ServerImage::Primary),
            tag: tag.clone(),
        });
    }
    if let Some(tag) = item.backdrop_image_tags.first() {
        images.push(ServerImageRef {
            kind: ImageKind::Backdrop,
            path: image_path(path, ServerImage::Backdrop),
            tag: tag.clone(),
        });
    }
    images
}

fn files_of(folder: &str, item: &MediaItem) -> Vec<ServerFile> {
    let data = &item.user_data;
    let played = ServerPlayed {
        position_ms: data.playback_position_ms,
        watched: data.played,
        last_played_at_epoch_sec: data.last_played_at_epoch_sec,
    };
    library_versions(folder, item)
        .into_iter()
        .enumerate()
        .map(|(index, version)| ServerFile {
            probe: probe_of(version.version, &version.subtitles),
            size_bytes: version.version.size_bytes.unwrap_or(0),
            locator: version.path,
            display_name: version.name,
            source_name: version.version.file_name.clone().unwrap_or_default(),
            // The server keeps one position per item; one file takes it.
            played: (index == 0).then_some(played),
        })
        .collect()
}

fn probe_of(version: &velox_mediaserver::MediaVersion, subtitles: &[(i32, String)]) -> FileProbe {
    let of = |kind: ServerTrackKind| {
        version
            .tracks
            .iter()
            .filter(move |track| track.kind == kind)
    };
    let video = of(ServerTrackKind::Video).next();
    let audio = of(ServerTrackKind::Audio)
        .find(|track| track.is_default)
        .or_else(|| of(ServerTrackKind::Audio).next());
    let best = of(ServerTrackKind::Audio)
        .filter(|track| {
            !track
                .title
                .as_deref()
                .is_some_and(|title| title.to_ascii_lowercase().contains("commentary"))
        })
        .filter_map(|track| {
            let kind = if track.atmos {
                Some(AudioKind::Atmos)
            } else {
                AudioKind::classify(track.codec.as_deref(), track.profile.as_deref())
            };
            kind.map(|kind| (kind, track.channels))
        })
        .max_by_key(|(kind, _)| *kind);
    let mut tracks = Vec::new();
    let mut counts = [0u32; 3];
    for track in &version.tracks {
        let (kind, slot) = match track.kind {
            ServerTrackKind::Video => (TrackKind::Video, 0),
            ServerTrackKind::Audio => (TrackKind::Audio, 1),
            ServerTrackKind::Subtitle => (TrackKind::Subtitle, 2),
            #[allow(unreachable_patterns)]
            _ => continue,
        };
        let external_path = subtitles
            .iter()
            .find(|(index, _)| *index == track.index && track.is_external)
            .map(|(_, path)| path.clone());
        // An external track without a path cannot be opened.
        if track.is_external && external_path.is_none() {
            continue;
        }
        let Ok(stream_index) = u32::try_from(track.index) else {
            continue;
        };
        tracks.push(FileTrack {
            kind,
            order: counts[slot],
            stream_index,
            language: track.language.clone(),
            title: track.title.clone(),
            codec: track.codec.clone(),
            profile: track.profile.clone(),
            channels: track.channels,
            is_default: track.is_default,
            is_forced: track.is_forced,
            is_external: track.is_external,
            external_path,
        });
        counts[slot] += 1;
    }
    FileProbe {
        duration_ms: Some(version.duration_ms).filter(|ms| *ms > 0),
        width: video.and_then(|track| track.width),
        height: video.and_then(|track| track.height),
        video_codec: video.and_then(|track| track.codec.clone()),
        hdr_format: video.map(|track| match track.hdr {
            None => HdrFormat::Sdr,
            Some(HdrKind::Hdr10) => HdrFormat::Hdr10,
            Some(HdrKind::Hdr10Plus) => HdrFormat::Hdr10Plus,
            Some(HdrKind::Hlg) => HdrFormat::Hlg,
            Some(HdrKind::DolbyVision) => HdrFormat::DolbyVision,
        }),
        audio_codec: audio.and_then(|track| track.codec.clone()),
        audio_channels: audio.and_then(|track| track.channels),
        bit_rate_bps: version.bitrate_bps.map(u64::from),
        has_atmos: of(ServerTrackKind::Audio).any(|track| track.atmos),
        frame_rate_milli: video.and_then(|track| track.frame_rate_milli),
        has_hdr10_plus: video.is_some_and(|track| track.hdr10_plus),
        best_audio: best.map(|(kind, _)| kind),
        best_audio_channels: best
            .map(|(_, channels)| channels)
            .unwrap_or_else(|| audio.and_then(|track| track.channels)),
        tracks,
    }
}

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}
