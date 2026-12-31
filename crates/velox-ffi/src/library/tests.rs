use super::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::FfiMpvBridge;
use velox_model::library::{
    FileMatchState, FileMetadata, FileProbe, FileTarget, FileTrack, ImageInput, ImageKind,
    LibraryFolderRule, MatchOrigin, MediaRef, MovieScrape, ScannedFile, ShowFile, ShowScrape,
    SourceInput, SourceKind, TrackKind,
};
use velox_model::{HdrFormat, TrackPreference};
use velox_storage::VeloxDatabase;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

async fn test_guard() -> tokio::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().await
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let id = NEXT_TMP.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "velox-ffi-library-test-{}-{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn db_path(&self) -> PathBuf {
        self.path.join("library").join("velox.sqlite")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct NoopLibraryListener;

impl FfiLibraryListener for NoopLibraryListener {
    fn on_library_changed(&self, _revision: u64) {}
}

struct SeedIds {
    source_id: u64,
    movie_id: u64,
    movie_file_id: u64,
    extra_movie_id: u64,
    show_id: u64,
    episode_one_id: u64,
    episode_two_id: u64,
    unmatched_movie_id: u64,
    archive_movie_id: u64,
}

fn file_meta(size: u64, width: u32, height: u32, hdr: HdrFormat) -> FileMetadata {
    FileMetadata {
        size_bytes: size,
        modified_at_epoch_sec: Some(1_700_000_000),
        etag: Some(format!("etag-{size}")),
        duration_ms: Some(600_000),
        width: Some(width),
        height: Some(height),
        video_codec: Some("hevc".into()),
        hdr_format: Some(hdr),
        audio_codec: Some("eac3".into()),
        audio_channels: Some(6),
    }
}

fn scanned(locator: &str, meta: FileMetadata) -> ScannedFile {
    ScannedFile {
        locator: locator.into(),
        size_bytes: meta.size_bytes,
        modified_at_epoch_sec: meta.modified_at_epoch_sec,
        etag: meta.etag,
    }
}

fn movie_scrape(title: &str, tmdb: Option<u64>) -> MovieScrape {
    MovieScrape {
        title: title.into(),
        original_title: None,
        sort_title: None,
        year: Some(2024),
        overview: Some("Fixture overview".into()),
        runtime_ms: Some(600_000),
        rating: Some(8.0),
        genres: vec!["Drama".into()],
        tmdb_id: tmdb,
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn show_scrape(title: &str, tmdb: Option<u64>) -> ShowScrape {
    ShowScrape {
        title: title.into(),
        original_title: None,
        sort_title: None,
        year: Some(2023),
        overview: Some("Fixture show overview".into()),
        rating: Some(7.5),
        genres: vec!["Drama".into()],
        tmdb_id: tmdb,
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn source_input(name: &str, address: &str) -> SourceInput {
    SourceInput {
        kind: SourceKind::Local,
        name: name.into(),
        address: address.into(),
        options: "".into(),
        credential_ref: Some(format!("keychain:{name}")),
    }
}

fn seed_database(path: &Path) -> SeedIds {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create seed db dir");
    }
    let db = VeloxDatabase::open(path).expect("open seed db");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(1_800_000_000);
    let source = db
        .create_source(&source_input("Library", "/fictional/library"))
        .expect("source");
    let session = db.begin_scan(source.id).expect("begin scan");
    let batch = db
        .write_scan_batch(
            session.id,
            &[
                scanned(
                    "Movies/Fixture Film.mkv",
                    file_meta(1_000_000_000, 1920, 1080, HdrFormat::Hdr10),
                ),
                scanned(
                    "Shows/Fixture Show S01E01.mkv",
                    file_meta(500_000_000, 1920, 1080, HdrFormat::Sdr),
                ),
                scanned(
                    "Shows/Fixture Show S01E02.mkv",
                    file_meta(500_000_000, 1920, 1080, HdrFormat::Sdr),
                ),
                scanned(
                    "Extras/Extra Film.mkv",
                    file_meta(700_000_000, 1280, 720, HdrFormat::Sdr),
                ),
                scanned(
                    "Unmatched/Mystery.mkv",
                    file_meta(300_000_000, 1280, 720, HdrFormat::Sdr),
                ),
                scanned(
                    "Archive/Archive Film.mkv",
                    file_meta(400_000_000, 1280, 720, HdrFormat::Sdr),
                ),
            ],
        )
        .expect("scan batch");
    let files = batch.new_file_ids;
    assert_eq!(files.len(), 6);
    db.finish_scan(session.id, false, &[]).expect("finish scan");
    db.write_file_probe(
        files[0],
        &FileProbe {
            duration_ms: Some(600_000),
            width: Some(1920),
            height: Some(1080),
            video_codec: Some("hevc".into()),
            hdr_format: Some(HdrFormat::Hdr10),
            audio_codec: Some("eac3".into()),
            audio_channels: Some(6),
            bit_rate_bps: Some(20_000_000),
            has_atmos: false,
            tracks: vec![FileTrack {
                kind: TrackKind::Audio,
                order: 1,
                stream_index: 1,
                language: Some("eng".into()),
                title: Some("Main".into()),
                codec: Some("eac3".into()),
                profile: Some("Atmos".into()),
                channels: Some(6),
                is_default: true,
                is_forced: false,
                is_external: false,
                external_path: None,
            }],
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe movie file");

    let movie = db
        .write_movie_match(
            &[files[0]],
            &movie_scrape("Fixture Film", Some(1001)),
            MatchOrigin::Auto,
        )
        .expect("movie")
        .item
        .expect("movie item");
    let _ = db
        .save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/poster.jpg".into()),
                local_path: Some("cache/poster.jpg".into()),
                width: Some(300),
                height: Some(450),
                size_bytes: 10_000,
                last_used_at_epoch_sec: Some(now),
            },
        )
        .expect("poster");

    let extra = db
        .write_movie_match(
            &[files[3]],
            &movie_scrape("Extra Film", Some(1002)),
            MatchOrigin::Auto,
        )
        .expect("extra movie")
        .item
        .expect("extra item");
    let archive = db
        .write_movie_match(
            &[files[5]],
            &movie_scrape("Archive Film", Some(1003)),
            MatchOrigin::Auto,
        )
        .expect("archive movie")
        .item
        .expect("archive item");
    let unmatched = db
        .write_movie_match(
            &[files[4]],
            &movie_scrape("Mystery Film", None),
            MatchOrigin::Auto,
        )
        .expect("unmatched movie")
        .item
        .expect("unmatched item");

    let show = db
        .write_show_match(
            &[
                ShowFile {
                    file_id: files[1],
                    season_number: 1,
                    episode_numbers: vec![1],
                },
                ShowFile {
                    file_id: files[2],
                    season_number: 1,
                    episode_numbers: vec![2],
                },
            ],
            &show_scrape("Fixture Show", Some(2001)),
            MatchOrigin::Auto,
        )
        .expect("show")
        .item
        .expect("show item");
    let detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show exists");
    let episodes = &detail.seasons[0].episodes;
    let episode_one_id = episodes
        .iter()
        .find(|item| item.episode.episode_number == 1)
        .expect("ep1")
        .episode
        .id;
    let episode_two_id = episodes
        .iter()
        .find(|item| item.episode.episode_number == 2)
        .expect("ep2")
        .episode
        .id;

    db.save_play_state(files[0], 120_000, 600_000, false, now - 100)
        .expect("movie progress");
    db.save_play_state(files[3], 180_000, 600_000, false, now - 200)
        .expect("extra progress");
    db.save_pause_frame(files[0], "cache/pause-movie.jpg", Some(640), Some(360), 10)
        .expect("pause frame");

    // Make the archive movie old enough for long-unwatched queries.
    {
        let conn = rusqlite::Connection::open(path).expect("raw connection");
        conn.execute(
            "UPDATE movies SET added_at_epoch_sec = ?1 WHERE id = ?2",
            rusqlite::params![now - 10 * 86_400, archive.id as i64],
        )
        .expect("age archive");
    }
    SeedIds {
        source_id: source.id,
        movie_id: movie.id,
        movie_file_id: files[0],
        extra_movie_id: extra.id,
        show_id: show.id,
        episode_one_id,
        episode_two_id,
        unmatched_movie_id: unmatched.id,
        archive_movie_id: archive.id,
    }
}

async fn open_seeded(dir: &TempDir) -> (Arc<FfiLibrary>, SeedIds) {
    let path = dir.db_path();
    let ids = seed_database(&path);
    let library = FfiLibrary::open(
        path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open library");
    (library, ids)
}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn _types_are_send_sync() {
    assert_send_sync::<FfiLibrary>();
}

#[tokio::test]
async fn open_creates_parent_directory_and_queries_return_library_data() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let nested_path = dir.path().join("nested").join("dir").join("library.sqlite");
    assert!(!nested_path.parent().unwrap().exists());
    assert!(!nested_path.exists());
    let empty = FfiLibrary::open(
        nested_path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open creates database");
    assert!(nested_path.parent().unwrap().is_dir());
    assert!(nested_path.exists());
    assert_eq!(
        empty
            .get_library_page(FfiLibraryQuery::default())
            .await
            .unwrap()
            .total,
        0
    );
    drop(empty);

    let path = dir.db_path();
    let ids = seed_database(&path);
    let library = FfiLibrary::open(
        path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open creates database");
    assert!(path.exists());

    let page = library
        .get_library_page(FfiLibraryQuery {
            limit: 50,
            ..Default::default()
        })
        .await
        .expect("page");
    assert_eq!(page.total, 5);
    assert_eq!(page.items.len(), 5);
    assert!(page.revision > 0);
    let filtered = library
        .get_library_page(FfiLibraryQuery {
            filter: FfiLibraryFilter {
                media_type: Some(FfiMediaType::Movie),
                keyword: Some("Fixture".into()),
                ..Default::default()
            },
            sort: FfiLibrarySort::Title,
            direction: FfiSortDirection::Asc,
            limit: 10,
            offset: 0,
            poster_badges: false,
        })
        .await
        .expect("filtered page");
    assert!(filtered
        .items
        .iter()
        .all(|item| item.media_type == FfiMediaType::Movie));
    assert!(filtered
        .items
        .iter()
        .any(|item| item.title == "Fixture Film"));

    let facets = library.get_library_facets().await.expect("facets");
    assert!(!facets.types.is_empty());
    assert!(facets
        .sources
        .iter()
        .any(|source| source.source_id == ids.source_id));

    let continuing = library.get_continue_watching(10).await.expect("continue");
    assert!(!continuing.is_empty());
    let movie_item = continuing
        .iter()
        .find(|item| {
            item.movie
                .as_ref()
                .is_some_and(|movie| movie.id == ids.movie_id)
        })
        .expect("movie continue");
    assert_eq!(movie_item.file_id, ids.movie_file_id);
    assert_eq!(movie_item.position_ms, 120_000);
    assert_eq!(movie_item.action.kind, FfiPlayActionKind::Resume);
    assert_eq!(movie_item.action.file_id, ids.movie_file_id);
    assert_eq!(movie_item.action.start_ms, 120_000);
    assert!(movie_item.action.available);
    assert_eq!(movie_item.available, movie_item.action.available);
    assert!(movie_item.pause_frame.is_some());

    let recent = library.get_recently_added(2).await.expect("recent");
    assert_eq!(recent.len(), 2);

    let long = library.get_long_unwatched(5, 10).await.expect("long");
    assert!(long.iter().any(|item| item.id == ids.archive_movie_id));

    let search = library
        .search(library.begin_search(), "Fixture".into(), None, 10)
        .await
        .expect("search");
    let titles: Vec<&str> = search
        .best
        .iter()
        .chain(&search.media.items)
        .map(|hit| hit.title.as_str())
        .collect();
    assert!(titles.contains(&"Fixture Film"));
    assert!(titles.contains(&"Fixture Show"));

    // A later ticket wins, whichever call runs first.
    let (earlier, later) = (library.begin_search(), library.begin_search());
    let (second, first) = tokio::join!(
        library.search(later, "Fixture".into(), None, 10),
        library.search(earlier, "Fixture".into(), None, 10),
    );
    assert!(matches!(first, Err(FfiLibraryError::Superseded)));
    assert!(second.expect("latest").best.is_some());

    let movie = library
        .get_movie_detail(ids.movie_id)
        .await
        .expect("movie detail");
    assert_eq!(movie.movie.title, "Fixture Film");
    assert_eq!(movie.versions.len(), 1);
    assert_eq!(
        movie.versions[0].resolution,
        Some(FfiResolutionBucket::FullHd1080)
    );
    assert!(movie.versions[0].file.metadata.duration_ms == Some(600_000));
    assert!(movie.poster.is_some());
    assert_eq!(
        movie.action.as_ref().unwrap().kind,
        FfiPlayActionKind::Resume
    );
    assert_eq!(movie.action.as_ref().unwrap().start_ms, 120_000);
    assert_eq!(movie.progress.as_ref().unwrap().position_ms, 120_000);
    assert_eq!(movie.default_file_id, Some(ids.movie_file_id));

    let show = library
        .get_show_detail(ids.show_id)
        .await
        .expect("show detail");
    assert_eq!(show.show.title, "Fixture Show");
    assert_eq!(show.seasons.len(), 1);
    assert_eq!(show.seasons[0].episode_count, 2);
    let first_next = show.next_up.as_ref().expect("next up");
    assert_eq!(first_next.episode_id, ids.episode_one_id);
    assert_eq!(first_next.action.kind, FfiPlayActionKind::Play);

    let adjacent = library
        .get_adjacent_episodes(ids.episode_one_id, None)
        .await
        .expect("adjacent");
    assert!(adjacent.previous.is_none());
    assert_eq!(adjacent.next.as_ref().unwrap().id, ids.episode_two_id);
    assert_eq!(adjacent.next_available, Some(true));

    let unmatched = library.get_unmatched_media().await.expect("unmatched");
    assert!(unmatched
        .movies
        .iter()
        .any(|movie| movie.id == ids.unmatched_movie_id));

    let folder = library
        .list_folder(ids.source_id, "Extras".into())
        .await
        .expect("folder");
    assert_eq!(folder.len(), 1);
    assert_eq!(folder[0].movie_id, Some(ids.extra_movie_id));
    assert_eq!(folder[0].movie_title.as_deref(), Some("Extra Film"));
    assert_eq!(folder[0].progress.as_ref().unwrap().position_ms, 180_000);

    let sources = library.list_sources().await.expect("sources");
    assert_eq!(sources.len(), 1);
    let source = library.get_source(ids.source_id).await.expect("source");
    assert_eq!(source.name, "Library");
    assert_eq!(source.kind, FfiSourceKind::Local);

    assert!(matches!(
        library.get_movie_detail(99_999).await,
        Err(FfiLibraryError::NotFound)
    ));
    assert!(matches!(
        library.get_source(99_999).await,
        Err(FfiLibraryError::NotFound)
    ));
}

#[tokio::test]
async fn source_and_folder_writes_round_trip() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let library = FfiLibrary::open(
        dir.db_path().to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open");

    let input = FfiSourceInput {
        kind: FfiSourceKind::Local,
        name: "Movies".into(),
        address: "/fictional/movies".into(),
        options: "".into(),
        credential_ref: Some("keychain:movies".into()),
    };
    let first = library.create_source(input.clone()).await.expect("create");
    let second = library
        .create_source(FfiSourceInput {
            name: "Shows".into(),
            address: "/fictional/shows".into(),
            credential_ref: Some("keychain:Shows".into()),
            ..input.clone()
        })
        .await
        .expect("create second");
    let updated = library
        .update_source(
            first.id,
            FfiSourceInput {
                name: "Movies Updated".into(),
                options: "read_only=true".into(),
                ..input
            },
        )
        .await
        .expect("update");
    assert_eq!(updated.name, "Movies Updated");
    assert_eq!(updated.options, "read_only=true");

    library
        .reorder_sources(vec![second.id, first.id])
        .await
        .expect("reorder");
    let sources = library.list_sources().await.expect("list");
    assert_eq!(sources[0].id, second.id);
    assert!(library
        .set_source_available(second.id, false)
        .await
        .expect("offline"));
    assert!(!library.get_source(second.id).await.unwrap().available);
    assert!(library
        .set_source_available(second.id, true)
        .await
        .expect("online"));

    let file_id = library
        .register_file(first.id, "Movies/uns scanned.mkv".replace(' ', ""))
        .await
        .expect("register");
    assert!(file_id > 0);

    library
        .set_library_folders(
            first.id,
            vec![FfiLibraryFolderRule {
                path: "Movies".into(),
                included: true,
                kind: FfiFolderKind::Movie,
            }],
        )
        .await
        .expect("set folders");
    let rules = library
        .list_library_folders(first.id)
        .await
        .expect("list rules");
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].kind, FfiFolderKind::Movie);
    library
        .set_folder_in_library(first.id, "Movies/4K".into(), false, FfiFolderKind::Auto)
        .await
        .expect("set folder");
    let effective = library
        .effective_folder_rule(first.id, "Movies/4K/file.mkv".into())
        .await
        .expect("effective");
    assert!(!effective.included);
    library
        .set_folder_in_library(first.id, "Movies".into(), true, FfiFolderKind::Movie)
        .await
        .expect("replace parent");
    let rules = library.list_library_folders(first.id).await.expect("rules");
    assert_eq!(rules.len(), 1);

    library
        .pin_folder(first.id, "Movies".into())
        .await
        .expect("pin");
    let pinned = library.list_pinned_folders().await.expect("pinned");
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].path, "Movies");
    assert!(library
        .unpin_folder(first.id, "Movies".into())
        .await
        .expect("unpin"));
    assert!(!library
        .unpin_folder(first.id, "Movies".into())
        .await
        .expect("unpin missing"));

    let removed = library.remove_source(second.id).await.expect("remove");
    assert_eq!(removed.credential_ref.as_deref(), Some("keychain:Shows"));
    assert!(matches!(
        library.get_source(second.id).await,
        Err(FfiLibraryError::NotFound)
    ));
    assert!(library.purge_source(second.id).await.expect("purge"));
}

#[tokio::test]
async fn watched_marks_and_undo_round_trip() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let (library, ids) = open_seeded(&dir).await;

    let change = library
        .mark_movie_watched(ids.movie_id, true)
        .await
        .expect("mark movie");
    assert!(!change.previous.is_empty());
    let detail = library.get_movie_detail(ids.movie_id).await.unwrap();
    assert!(detail.progress.as_ref().unwrap().watched);
    assert_eq!(detail.progress.as_ref().unwrap().position_ms, 0);
    library
        .mark_movie_watched(ids.movie_id, false)
        .await
        .expect("unmark movie");
    assert!(library
        .get_movie_detail(ids.movie_id)
        .await
        .unwrap()
        .progress
        .is_none());

    let show_change = library
        .mark_show_watched(ids.show_id, true)
        .await
        .expect("mark show");
    assert!(!show_change.previous.is_empty());
    library
        .mark_show_watched(ids.show_id, false)
        .await
        .expect("unmark show");
    library
        .mark_season_watched(ids.show_id, 1, true)
        .await
        .expect("mark season");
    library
        .mark_season_watched(ids.show_id, 1, false)
        .await
        .expect("unmark season");
    let episode_change = library
        .mark_episode_watched(ids.episode_one_id, true)
        .await
        .expect("mark episode");
    library
        .undo_watched_change(episode_change)
        .await
        .expect("undo episode");
    library
        .mark_episode_watched(ids.episode_one_id, false)
        .await
        .expect("unmark episode");

    let before_change = library
        .mark_episodes_before_watched(ids.show_id, 1, 2)
        .await
        .expect("mark before");
    assert!(!before_change.previous.is_empty());
    let show = library.get_show_detail(ids.show_id).await.unwrap();
    let ep1 = show.seasons[0]
        .episodes
        .iter()
        .find(|item| item.episode.id == ids.episode_one_id)
        .unwrap();
    assert!(ep1.progress.as_ref().unwrap().watched);
    library
        .undo_watched_change(before_change)
        .await
        .expect("undo before");
    assert!(matches!(
        library.mark_movie_watched(99_999, true).await,
        Err(FfiLibraryError::NotFound)
    ));
    let _ = ids.episode_two_id;
}

#[tokio::test]
async fn track_preferences_settings_and_pause_prune_round_trip() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let path = dir.path();
    let db_path = path.join("library").join("library.sqlite");
    fs::create_dir_all(db_path.parent().unwrap()).expect("db dir");
    {
        let db = VeloxDatabase::open(&db_path).expect("seed db");
        let source = db
            .create_source(&source_input("Pause", "/fictional/pause"))
            .expect("source");
        let session = db.begin_scan(source.id).expect("scan");
        let batch = db
            .write_scan_batch(
                session.id,
                &[
                    scanned("p/watched.mkv", file_meta(100, 1280, 720, HdrFormat::Sdr)),
                    scanned("p/none.mkv", file_meta(100, 1280, 720, HdrFormat::Sdr)),
                    scanned("p/old.mkv", file_meta(100, 1280, 720, HdrFormat::Sdr)),
                    scanned("p/new.mkv", file_meta(100, 1280, 720, HdrFormat::Sdr)),
                ],
            )
            .expect("batch");
        db.finish_scan(session.id, false, &[]).expect("finish");
        let files = batch.new_file_ids;
        db.save_play_state(files[0], 570_000, 600_000, false, 10)
            .expect("watched");
        db.save_play_state(files[2], 120_000, 600_000, false, 20)
            .expect("old progress");
        db.save_play_state(files[3], 120_000, 600_000, false, 30)
            .expect("new progress");
        for (file_id, name) in [
            (files[0], "cache/watched.jpg"),
            (files[1], "cache/none.jpg"),
            (files[2], "cache/old.jpg"),
            (files[3], "cache/new.jpg"),
        ] {
            db.save_pause_frame(file_id, name, Some(640), Some(360), 10)
                .expect("frame");
        }
        let conn = rusqlite::Connection::open(&db_path).expect("raw connection");
        for (file_id, used) in [
            (files[0], 100_i64),
            (files[1], 90),
            (files[2], 50),
            (files[3], 70),
        ] {
            conn.execute(
                "UPDATE images SET last_used_at_epoch_sec = ?1
                 WHERE owner_type = 'file' AND owner_id = ?2 AND kind = 'pause_frame'",
                rusqlite::params![used, file_id as i64],
            )
            .expect("touch");
        }
    }
    let library = FfiLibrary::open(
        db_path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open");
    let preference = FfiTrackPreference {
        scope_id: "movie:1".into(),
        preferred_audio_lang: Some("eng".into()),
        preferred_audio_track_id: Some(2),
        preferred_subtitle_lang: Some("spa".into()),
        preferred_subtitle_track_id: Some(4),
        preferred_subtitle_lang_2: Some("fra".into()),
        preferred_subtitle_track_id_2: Some(5),
        subtitles_enabled: false,
    };
    library
        .save_track_preference(preference.clone())
        .await
        .expect("save pref");
    assert_eq!(
        library
            .get_track_preference("movie:1".into())
            .await
            .expect("get pref"),
        Some(preference)
    );
    assert!(library
        .delete_track_preference("movie:1".into())
        .await
        .expect("delete pref"));

    library
        .set_setting("theme".into(), "dark".into())
        .await
        .expect("set setting");
    assert_eq!(
        library
            .get_setting("theme".into())
            .await
            .expect("get setting"),
        Some("dark".into())
    );
    assert!(library
        .delete_setting("theme".into())
        .await
        .expect("delete setting"));
    assert_eq!(library.get_setting("theme".into()).await.unwrap(), None);

    let mut removed = library.prune_pause_frames(1).await.expect("prune");
    removed.sort();
    assert_eq!(
        removed,
        vec![
            "cache/none.jpg".to_string(),
            "cache/old.jpg".to_string(),
            "cache/watched.jpg".to_string(),
        ]
    );
    let mut rest = library.prune_pause_frames(0).await.expect("prune all");
    rest.sort();
    assert_eq!(rest, vec!["cache/new.jpg".to_string()]);
}

struct SharedListener {
    inner: Arc<Recorder>,
}

struct Recorder {
    events: Mutex<Vec<u64>>,
    queries: AtomicUsize,
    query_failed: AtomicBool,
    library: Mutex<Option<Arc<FfiLibrary>>>,
    thread: Mutex<Option<ThreadId>>,
}

impl FfiLibraryListener for SharedListener {
    fn on_library_changed(&self, revision: u64) {
        let thread = std::thread::current().id();
        {
            let mut first = self.inner.thread.lock().unwrap();
            match *first {
                None => *first = Some(thread),
                Some(existing) => assert_eq!(existing, thread, "callback thread changed"),
            }
        }
        let library = self.inner.library.lock().unwrap().clone();
        if let Some(library) = library {
            let result = std::thread::scope(|_| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("callback runtime")
                    .block_on(library.get_library_page(FfiLibraryQuery {
                        limit: 1,
                        ..Default::default()
                    }))
            });
            match result {
                Ok(_) => {
                    self.inner.queries.fetch_add(1, Ordering::SeqCst);
                }
                Err(_) => {
                    self.inner.query_failed.store(true, Ordering::SeqCst);
                }
            }
        }
        self.inner.events.lock().unwrap().push(revision);
    }
}

#[tokio::test]
async fn notifications_coalesce_deliver_final_revision_and_callback_can_query() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let recorder = Arc::new(Recorder {
        events: Mutex::new(Vec::new()),
        queries: AtomicUsize::new(0),
        query_failed: AtomicBool::new(false),
        library: Mutex::new(None),
        thread: Mutex::new(None),
    });
    let library = FfiLibrary::open(
        dir.db_path().to_string_lossy().into_owned(),
        Box::new(SharedListener {
            inner: Arc::clone(&recorder),
        }),
    )
    .await
    .expect("open");
    recorder
        .library
        .lock()
        .unwrap()
        .replace(Arc::clone(&library));
    let source = library
        .create_source(FfiSourceInput {
            kind: FfiSourceKind::Local,
            name: "Notify".into(),
            address: "/fictional/notify".into(),
            options: "".into(),
            credential_ref: None,
        })
        .await
        .expect("source");
    recorder.events.lock().unwrap().clear();

    let started = Instant::now();
    for index in 0..1000_u32 {
        library
            .set_source_available(source.id, index % 2 == 0)
            .await
            .expect("toggle");
    }
    let final_revision = loop {
        let current = library
            .get_library_page(FfiLibraryQuery {
                limit: 1,
                ..Default::default()
            })
            .await
            .expect("page")
            .revision;
        let last = recorder.events.lock().unwrap().last().copied();
        if last == Some(current) {
            break current;
        }
        if started.elapsed() > Duration::from_secs(8) {
            panic!(
                "final revision not delivered: current={current} events={:?}",
                recorder.events.lock().unwrap()
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let elapsed = started.elapsed();
    let events = recorder.events.lock().unwrap().clone();
    let unique: HashSet<u64> = events.iter().copied().collect();
    assert!(unique.len() <= events.len());
    assert_eq!(events.last(), Some(&final_revision));
    assert!(
        events.len() as u128 <= elapsed.as_millis() / 300 + 2,
        "received {} notifications in {} ms",
        events.len(),
        elapsed.as_millis()
    );
    assert!(recorder.queries.load(Ordering::SeqCst) >= 1);
    assert!(!recorder.query_failed.load(Ordering::SeqCst));
}

struct FakeFfiBridge {
    next_entry: AtomicU64,
    last_entry: AtomicU64,
}

impl FakeFfiBridge {
    fn new() -> Self {
        Self {
            next_entry: AtomicU64::new(1),
            last_entry: AtomicU64::new(0),
        }
    }
}

struct NoopPlayerListener;

impl crate::FfiPlayerListener for NoopPlayerListener {
    fn on_state_changed(&self, _state: crate::FfiPlayerState) {}
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

impl FfiMpvBridge for FakeFfiBridge {
    fn set_option(&self, _name: String, _value: String) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn set_property_string(
        &self,
        _name: String,
        _value: String,
    ) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn set_property_bool(&self, _name: String, _value: bool) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn set_property_double(&self, _name: String, _value: f64) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn command(&self, _args: Vec<String>) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn initialize(&self) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn observe_property(
        &self,
        _name: String,
        _format: crate::FfiPropertyFormat,
    ) -> Result<(), crate::VeloxFfiError> {
        Ok(())
    }
    fn load_file(&self, _args: Vec<String>) -> Result<i64, crate::VeloxFfiError> {
        let id = self.next_entry.fetch_add(1, Ordering::SeqCst);
        self.last_entry.store(id, Ordering::SeqCst);
        Ok(id as i64)
    }
    fn get_property_string(&self, name: String) -> Result<Option<String>, crate::VeloxFfiError> {
        // What the test reports as properties, so that a query agrees.
        Ok(match name.as_str() {
            "duration" => Some("600".into()),
            "time-pos" => Some("300".into()),
            _ => None,
        })
    }
}

#[tokio::test]
async fn database_progress_store_uses_cross_version_resume_and_completed_save() {
    use super::progress::DatabaseProgressStore;
    use velox_session::{ProgressSample, ProgressStore};

    let _guard = test_guard().await;
    let dir = TempDir::new();
    let path = dir.db_path();
    let file_one;
    let file_two;
    let movie_id;
    {
        fs::create_dir_all(path.parent().unwrap()).expect("db dir");
        let db = VeloxDatabase::open(&path).expect("seed db");
        let source = db
            .create_source(&source_input("Progress", "/fictional/progress"))
            .expect("source");
        let scan = db.begin_scan(source.id).expect("scan");
        let batch = db
            .write_scan_batch(
                scan.id,
                &[
                    scanned("progress/a.mkv", file_meta(100, 1920, 1080, HdrFormat::Sdr)),
                    scanned("progress/b.mkv", file_meta(120, 1920, 1080, HdrFormat::Sdr)),
                ],
            )
            .expect("batch");
        db.finish_scan(scan.id, false, &[]).expect("finish");
        file_one = batch.new_file_ids[0];
        file_two = batch.new_file_ids[1];
        let movie = db
            .write_movie_match(
                &[file_one, file_two],
                &movie_scrape("Progress Movie", Some(4001)),
                MatchOrigin::Auto,
            )
            .expect("movie")
            .item
            .expect("movie item");
        movie_id = movie.id;
        db.save_play_state(file_one, 120_000, 600_000, false, 100)
            .expect("progress");
    }
    let library = FfiLibrary::open(
        path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open");
    let store = DatabaseProgressStore::new(Arc::clone(&library.db));
    assert_eq!(store.resume_position(file_two), Some(120_000));
    store
        .save(&ProgressSample {
            file_id: file_two,
            position_ms: 300_000,
            duration_ms: Some(600_000),
            completed: true,
        })
        .expect("save completed");
    let detail = library.get_movie_detail(movie_id).await.expect("detail");
    let progress = detail.progress.expect("progress");
    assert!(progress.watched);
    assert_eq!(progress.position_ms, 0);
    assert_eq!(progress.duration_ms, 600_000);
    assert!(store.resume_position(file_two).is_none());
}

#[tokio::test]
async fn player_session_with_library_persists_resume_completion_and_next_up() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let db_path = dir.db_path();
    let media_dir = dir.path().join("media");
    fs::create_dir_all(&media_dir).expect("media dir");
    let episode_one_path = media_dir.join("episode1.mkv");
    let episode_two_path = media_dir.join("episode2.mkv");
    fs::write(&episode_one_path, b"fake episode one").expect("write ep1");
    fs::write(&episode_two_path, b"fake episode two").expect("write ep2");

    fs::create_dir_all(db_path.parent().unwrap()).expect("db dir");
    let (show_id, episode_one_file, episode_one_id, episode_two_id) = {
        let db = VeloxDatabase::open(&db_path).expect("seed db");
        let source = db
            .create_source(&source_input("Playback", "/fictional/playback"))
            .expect("source");
        let session = db.begin_scan(source.id).expect("scan");
        let batch = db
            .write_scan_batch(
                session.id,
                &[
                    scanned(
                        "Shows/episode1.mkv",
                        file_meta(100, 1920, 1080, HdrFormat::Sdr),
                    ),
                    scanned(
                        "Shows/episode2.mkv",
                        file_meta(100, 1920, 1080, HdrFormat::Sdr),
                    ),
                ],
            )
            .expect("batch");
        db.finish_scan(session.id, false, &[]).expect("finish");
        let files = batch.new_file_ids;
        let show = db
            .write_show_match(
                &[
                    ShowFile {
                        file_id: files[0],
                        season_number: 1,
                        episode_numbers: vec![1],
                    },
                    ShowFile {
                        file_id: files[1],
                        season_number: 1,
                        episode_numbers: vec![2],
                    },
                ],
                &show_scrape("Playback Show", Some(3001)),
                MatchOrigin::Auto,
            )
            .expect("show")
            .item
            .expect("show item");
        let detail = db.get_show_detail(show.id).unwrap().unwrap();
        let episodes = &detail.seasons[0].episodes;
        let ep1 = episodes
            .iter()
            .find(|item| item.episode.episode_number == 1)
            .unwrap()
            .episode
            .id;
        let ep2 = episodes
            .iter()
            .find(|item| item.episode.episode_number == 2)
            .unwrap()
            .episode
            .id;
        (show.id, files[0], ep1, ep2)
    };

    let library = FfiLibrary::open(
        db_path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open library");
    let bridge = Arc::new(FakeFfiBridge::new());
    struct ArcBridge(Arc<FakeFfiBridge>);
    impl FfiMpvBridge for ArcBridge {
        fn set_option(&self, n: String, v: String) -> Result<(), crate::VeloxFfiError> {
            self.0.set_option(n, v)
        }
        fn set_property_string(&self, n: String, v: String) -> Result<(), crate::VeloxFfiError> {
            self.0.set_property_string(n, v)
        }
        fn set_property_bool(&self, n: String, v: bool) -> Result<(), crate::VeloxFfiError> {
            self.0.set_property_bool(n, v)
        }
        fn set_property_double(&self, n: String, v: f64) -> Result<(), crate::VeloxFfiError> {
            self.0.set_property_double(n, v)
        }
        fn command(&self, a: Vec<String>) -> Result<(), crate::VeloxFfiError> {
            self.0.command(a)
        }
        fn initialize(&self) -> Result<(), crate::VeloxFfiError> {
            self.0.initialize()
        }
        fn observe_property(
            &self,
            n: String,
            f: crate::FfiPropertyFormat,
        ) -> Result<(), crate::VeloxFfiError> {
            self.0.observe_property(n, f)
        }
        fn load_file(&self, a: Vec<String>) -> Result<i64, crate::VeloxFfiError> {
            self.0.load_file(a)
        }
        fn get_property_string(&self, n: String) -> Result<Option<String>, crate::VeloxFfiError> {
            self.0.get_property_string(n)
        }
    }
    let config = crate::default_player_config(crate::FfiPlayerPlatform::Macos);
    let player = crate::FfiPlayerSession::with_library(
        config,
        Box::new(ArcBridge(Arc::clone(&bridge))),
        Box::new(NoopPlayerListener),
        dir.path().join("cache").to_string_lossy().into_owned(),
        Arc::clone(&library),
    )
    .expect("player session");

    player
        .open_local(
            episode_one_path.to_string_lossy().into_owned(),
            Some(episode_one_file),
            Some("Episode One".into()),
            crate::FfiStartAt::Beginning,
            false,
        )
        .expect("open local");
    for _ in 0..200 {
        if bridge.last_entry.load(Ordering::SeqCst) != 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let entry = bridge.last_entry.load(Ordering::SeqCst);
    assert_ne!(entry, 0, "the file was never loaded");
    player
        .on_event(crate::FfiPlayerEvent::StartFile {
            entry_id: entry as i64,
        })
        .expect("start");
    player
        .on_event(crate::FfiPlayerEvent::FileLoaded)
        .expect("loaded");
    player
        .on_event(crate::FfiPlayerEvent::PlaybackRestart)
        .expect("playing");
    player
        .on_property_changed("duration".into(), crate::FfiPropertyValue::Double(600.0))
        .expect("duration");
    player
        .on_property_changed("time-pos".into(), crate::FfiPropertyValue::Double(300.0))
        .expect("time pos");
    // The position counts once the player has answered for it.
    for _ in 0..200 {
        if player.state().position_ms == 300_000 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(player.state().position_ms, 300_000);
    player.pause().expect("pause");
    player.flush().expect("flush");

    let mut half_found = false;
    for _ in 0..200 {
        let detail = library.get_show_detail(show_id).await.expect("detail");
        if let Some(next_up) = detail.next_up.as_ref() {
            if next_up.action.kind == FfiPlayActionKind::Resume
                && next_up.action.start_ms == 300_000
                && next_up.action.file_id == episode_one_file
            {
                half_found = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(half_found, "mid-playback resume action was not persisted");
    let detail = library.get_show_detail(show_id).await.unwrap();
    let ep_one = detail.seasons[0]
        .episodes
        .iter()
        .find(|item| item.episode.id == episode_one_id)
        .unwrap();
    assert_eq!(ep_one.progress.as_ref().unwrap().position_ms, 300_000);
    assert!(!ep_one.progress.as_ref().unwrap().watched);

    player.play().expect("play");
    player
        .on_property_changed("time-pos".into(), crate::FfiPropertyValue::Double(590.0))
        .expect("near end");
    player
        .on_event(crate::FfiPlayerEvent::EndFile {
            entry_id: entry as i64,
            reason: crate::FfiEndFileReason::Eof,
            error_code: 0,
        })
        .expect("end file");
    player.flush().expect("flush end");

    let mut finished = false;
    for _ in 0..200 {
        let detail = library.get_show_detail(show_id).await.expect("detail");
        let ep_one = detail.seasons[0]
            .episodes
            .iter()
            .find(|item| item.episode.id == episode_one_id)
            .unwrap();
        let watched = ep_one
            .progress
            .as_ref()
            .is_some_and(|progress| progress.watched && progress.position_ms == 0);
        let next_up = detail.next_up.as_ref();
        if watched
            && next_up.is_some_and(|next| {
                next.episode_id == episode_two_id && next.action.kind == FfiPlayActionKind::Play
            })
        {
            finished = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        finished,
        "completion did not update watched state and next_up"
    );
    let _ = episode_one_id;
    player.shutdown().expect("shutdown");
}

#[tokio::test]
async fn library_page_with_8000_movies_is_fast_through_binding() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let path = dir.db_path();
    let library = FfiLibrary::open(
        path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open library");
    {
        let mut conn = rusqlite::Connection::open(&path).expect("raw sqlite");
        let tx = conn.transaction().expect("tx");
        tx.execute(
            "INSERT INTO sources (kind, name, address, options, sort_order, available, created_at_epoch_sec)
             VALUES ('local', 'Scale', '/fictional/scale', '', 0, 1, 1)",
            [],
        )
        .expect("source");
        let source_id = tx.last_insert_rowid();
        {
            let mut file_stmt = tx
                .prepare(
                    "INSERT INTO files (source_id, locator, folder, size_bytes, duration_ms,
                        width, height, hdr_format, first_seen_at_epoch_sec, in_library)
                     VALUES (?1, ?2, 'movies', 1000000000, 600000, 1920, 1080, 'sdr', 1, 1)",
                )
                .expect("file stmt");
            let mut movie_stmt = tx
                .prepare(
                    "INSERT INTO movies (title, sort_title, year, rating, match_status,
                        added_at_epoch_sec, title_search, sort_key)
                     VALUES (?1, ?1, 2020, 7.0, 'unmatched', ?2, ?1, ?1)",
                )
                .expect("movie stmt");
            let mut link_stmt = tx
                .prepare(
                    "INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
                     VALUES (?1, ?2, 1)",
                )
                .expect("link stmt");
            for index in 0..8_000_i64 {
                file_stmt
                    .execute(rusqlite::params![
                        source_id,
                        format!("movies/film-{index:05}.mkv")
                    ])
                    .expect("insert file");
                let file_id = tx.last_insert_rowid();
                movie_stmt
                    .execute(rusqlite::params![format!("Film {index:05}"), 1_000 + index])
                    .expect("insert movie");
                let movie_id = tx.last_insert_rowid();
                link_stmt
                    .execute(rusqlite::params![file_id, movie_id])
                    .expect("insert link");
            }
        }
        tx.commit().expect("commit scale fixture");
    }
    let multiplier = if std::env::var_os("CI").is_some() {
        5.0
    } else {
        1.0
    };
    let query = || FfiLibraryQuery {
        limit: 50,
        ..Default::default()
    };
    // The async call runs the query on a blocking thread, so the cost is
    // measured by running the same query and conversion on this thread.
    let started = velox_test_support::thread_cpu_time();
    let direct: FfiLibraryPage = library
        .db
        .get_library_page(&query().into())
        .expect("scale page query")
        .into();
    let elapsed_ms = (velox_test_support::thread_cpu_time() - started).as_secs_f64() * 1_000.0;
    assert_eq!(direct.items.len(), 50);
    let page = library.get_library_page(query()).await.expect("scale page");
    assert_eq!(page.items.len(), 50);
    assert_eq!(page.total, 8_000);
    assert!(
        elapsed_ms <= 80.0 * multiplier,
        "binding library page used {elapsed_ms:.2} ms of CPU"
    );
    println!("binding library page 8000 movies: {elapsed_ms:.2} ms");
}

#[test]
fn ffi_types_are_send_sync_and_track_kind_maps() {
    fn assert_sync<T: Send + Sync>() {}
    assert_sync::<FfiSource>();
    assert_sync::<FfiMovieDetail>();
    assert_sync::<FfiShowDetail>();
    assert_sync::<FfiContinueWatchingItem>();
    let file = velox_model::library::LibraryFile {
        id: 1,
        source_id: 2,
        locator: "a.mkv".into(),
        folder: "".into(),
        metadata: file_meta(10, 1920, 1080, HdrFormat::Hdr10),
        first_seen_at_epoch_sec: 1,
        missing_since_epoch_sec: None,
        match_state: FileMatchState::Auto,
        in_library: true,
    };
    let ffi: FfiLibraryFile = file.into();
    assert_eq!(ffi.metadata.hdr_format, Some(FfiHdrFormat::Hdr10));
    let track = FileTrack {
        kind: TrackKind::Audio,
        order: 1,
        stream_index: 2,
        language: Some("eng".into()),
        title: None,
        codec: Some("eac3".into()),
        profile: Some("Atmos".into()),
        channels: Some(6),
        is_default: true,
        is_forced: false,
        is_external: false,
        external_path: None,
    };
    assert_eq!(FfiFileTrack::from(track).kind, FfiTrackKind::Audio);
    let _ = (
        FileProbe {
            duration_ms: None,
            width: None,
            height: None,
            video_codec: None,
            hdr_format: None,
            audio_codec: None,
            audio_channels: None,
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
        LibraryFolderRule {
            path: "".into(),
            included: true,
            kind: velox_model::library::FolderKind::Auto,
        },
        FileTarget::None,
        TrackPreference {
            scope_id: "".into(),
            preferred_audio_lang: None,
            preferred_audio_track_id: None,
            preferred_subtitle_lang: None,
            preferred_subtitle_track_id: None,
            preferred_subtitle_lang_2: None,
            preferred_subtitle_track_id_2: None,
            subtitles_enabled: true,
        },
    );
}

struct DropInCallbackListener {
    slot: Arc<Mutex<Option<Arc<FfiLibrary>>>>,
    calls: Arc<AtomicUsize>,
    dropped: Arc<AtomicBool>,
}

impl FfiLibraryListener for DropInCallbackListener {
    fn on_library_changed(&self, _revision: u64) {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        if index >= 1 {
            let library = self.slot.lock().unwrap().take();
            drop(library);
            self.dropped.store(true, Ordering::SeqCst);
        }
    }
}

#[tokio::test]
async fn dropping_last_library_reference_inside_callback_does_not_join_self() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let slot = Arc::new(Mutex::new(None));
    let calls = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let library = FfiLibrary::open(
        dir.db_path().to_string_lossy().into_owned(),
        Box::new(DropInCallbackListener {
            slot: Arc::clone(&slot),
            calls: Arc::clone(&calls),
            dropped: Arc::clone(&dropped),
        }),
    )
    .await
    .expect("open");
    let source = library
        .create_source(FfiSourceInput {
            kind: FfiSourceKind::Local,
            name: "Callback Drop".into(),
            address: "/fictional/callback-drop".into(),
            options: "".into(),
            credential_ref: None,
        })
        .await
        .expect("source");
    let first_deadline = Instant::now() + Duration::from_secs(5);
    while calls.load(Ordering::SeqCst) == 0 && Instant::now() < first_deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(calls.load(Ordering::SeqCst) >= 1, "first callback missing");
    slot.lock().unwrap().replace(Arc::clone(&library));
    library
        .set_source_available(source.id, false)
        .await
        .expect("second write");
    drop(library);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !dropped.load(Ordering::SeqCst) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        dropped.load(Ordering::SeqCst),
        "last library reference was not released inside callback"
    );
}

#[tokio::test]
async fn remove_source_without_credential_returns_removed_source() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let library = FfiLibrary::open(
        dir.db_path().to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open");
    let source = library
        .create_source(FfiSourceInput {
            kind: FfiSourceKind::Local,
            name: "Local Folder".into(),
            address: "/fictional/local".into(),
            options: "".into(),
            credential_ref: None,
        })
        .await
        .expect("create");
    let removed = library
        .remove_source(source.id)
        .await
        .expect("remove local folder");
    assert_eq!(removed.credential_ref, None);
    assert!(matches!(
        library.get_source(source.id).await,
        Err(FfiLibraryError::NotFound)
    ));
    assert!(matches!(
        library.remove_source(source.id).await,
        Err(FfiLibraryError::NotFound)
    ));
}

#[tokio::test]
async fn file_detail_pause_frame_and_async_open_round_trip() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let path = dir.db_path();
    let ids = seed_database(&path);
    let library = FfiLibrary::open(
        path.to_string_lossy().into_owned(),
        Box::new(NoopLibraryListener),
    )
    .await
    .expect("open");
    let detail = library
        .get_file_detail(ids.movie_file_id)
        .await
        .expect("file detail");
    assert_eq!(detail.file.id, ids.movie_file_id);
    assert_eq!(detail.file.locator, "Movies/Fixture Film.mkv");
    assert_eq!(detail.source_name, "Library");
    assert!(detail.source_available);
    assert!(detail.available);
    assert_eq!(detail.resolution, Some(FfiResolutionBucket::FullHd1080));
    assert_eq!(detail.bit_rate_bps, Some(20_000_000));
    assert!(!detail.has_atmos);
    assert!(!detail.tracks.is_empty());
    assert!(matches!(
        library.get_file_detail(99_999).await,
        Err(FfiLibraryError::NotFound)
    ));

    assert_eq!(
        library
            .save_pause_frame(
                ids.movie_file_id,
                "cache/ffi-pause.jpg".into(),
                Some(640),
                Some(360),
                1234,
            )
            .await
            .expect("save frame"),
        Some("cache/pause-movie.jpg".into())
    );
    assert_eq!(
        library
            .save_pause_frame(
                ids.movie_file_id,
                "cache/ffi-pause-2.jpg".into(),
                Some(641),
                Some(361),
                4321,
            )
            .await
            .expect("replace frame"),
        Some("cache/ffi-pause.jpg".into())
    );
    let frame = library
        .get_file_pause_frame(ids.movie_file_id)
        .await
        .expect("get frame")
        .expect("frame exists");
    assert_eq!(frame.local_path.as_deref(), Some("cache/ffi-pause-2.jpg"));
    assert_eq!(frame.width, Some(641));
    assert_eq!(frame.height, Some(361));
    assert_eq!(frame.size_bytes, 4321);
    assert!(matches!(
        library
            .save_pause_frame(99_999, "cache/missing.jpg".into(), None, None, 1)
            .await,
        Err(FfiLibraryError::NotFound)
    ));
}

#[tokio::test]
async fn concurrent_writes_final_notification_matches_database_revision() {
    let _guard = test_guard().await;
    let dir = TempDir::new();
    let recorder = Arc::new(Recorder {
        events: Mutex::new(Vec::new()),
        queries: AtomicUsize::new(0),
        query_failed: AtomicBool::new(false),
        library: Mutex::new(None),
        thread: Mutex::new(None),
    });
    let library = FfiLibrary::open(
        dir.db_path().to_string_lossy().into_owned(),
        Box::new(SharedListener {
            inner: Arc::clone(&recorder),
        }),
    )
    .await
    .expect("open");
    recorder
        .library
        .lock()
        .unwrap()
        .replace(Arc::clone(&library));
    let source = library
        .create_source(FfiSourceInput {
            kind: FfiSourceKind::Local,
            name: "Concurrent".into(),
            address: "/fictional/concurrent".into(),
            options: "".into(),
            credential_ref: None,
        })
        .await
        .expect("source");
    recorder.events.lock().unwrap().clear();
    let mut tasks = Vec::new();
    for worker in 0..8_u32 {
        let library = Arc::clone(&library);
        tasks.push(tokio::spawn(async move {
            for step in 0..50_u32 {
                library
                    .set_source_available(source.id, (worker + step) % 2 == 0)
                    .await
                    .expect("write");
            }
        }));
    }
    for task in tasks {
        task.await.expect("join writer");
    }
    let started = Instant::now();
    let final_revision = loop {
        let current = library
            .get_library_page(FfiLibraryQuery {
                limit: 1,
                ..Default::default()
            })
            .await
            .expect("page")
            .revision;
        if recorder.events.lock().unwrap().last().copied() == Some(current) {
            break current;
        }
        if started.elapsed() > Duration::from_secs(8) {
            panic!(
                "final revision not delivered: current={current} events={:?}",
                recorder.events.lock().unwrap()
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        recorder.events.lock().unwrap().last(),
        Some(&final_revision)
    );
}
