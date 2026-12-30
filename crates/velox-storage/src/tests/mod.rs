mod library_fix;
mod random;
mod random_model;
mod rework;
mod round2;
mod round3;
mod scan_rules;

use crate::util::{normalize_search, title_search_text};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use velox_model::library::*;
use velox_model::{HdrFormat, TrackPreference};

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
static TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial_test_guard() -> std::sync::MutexGuard<'static, ()> {
    TEST_SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn unique_db_path() -> PathBuf {
    let n = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "velox_storage_test_{}_{}.sqlite",
        std::process::id(),
        n
    ))
}

fn remove_db_files(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(format!("{}-wal", path.display()));
    let _ = fs::remove_file(format!("{}-shm", path.display()));
}

struct TestDb {
    path: PathBuf,
    db: Option<VeloxDatabase>,
}

impl TestDb {
    fn new() -> Self {
        let path = unique_db_path();
        remove_db_files(&path);
        let db = VeloxDatabase::open(&path).expect("open test database");
        Self { path, db: Some(db) }
    }

    fn inner(&self) -> &VeloxDatabase {
        self.db.as_ref().expect("database present")
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        self.db.take();
        remove_db_files(&self.path);
    }
}

fn source_input(name: &str, kind: SourceKind) -> SourceInput {
    let address = match kind {
        SourceKind::Local => format!("/fictional/{name}"),
        SourceKind::Smb => format!("smb://example.invalid/{name}"),
        SourceKind::Webdav => format!("https://webdav.example.invalid/{name}"),
        SourceKind::Jellyfin => format!("https://jellyfin.example.invalid/{name}"),
        SourceKind::Emby => format!("https://emby.example.invalid/{name}"),
        SourceKind::Plex => format!("https://plex.example.invalid/{name}"),
    };
    SourceInput {
        kind,
        name: name.to_string(),
        address,
        options: "read_only=true".to_string(),
        credential_ref: Some(format!("keychain:{name}")),
    }
}

fn file_meta(size: u64) -> FileMetadata {
    FileMetadata {
        size_bytes: size,
        modified_at_epoch_sec: Some(1_700_000_000),
        etag: Some(format!("etag-{size}")),
        duration_ms: Some(600_000),
        width: Some(1920),
        height: Some(1080),
        video_codec: Some("h264".to_string()),
        hdr_format: Some(HdrFormat::Sdr),
        audio_codec: Some("aac".to_string()),
        audio_channels: Some(2),
    }
}

fn file_meta_video(size: u64, width: u32, height: u32, hdr_format: HdrFormat) -> FileMetadata {
    FileMetadata {
        size_bytes: size,
        modified_at_epoch_sec: Some(1_700_000_000),
        etag: Some(format!("etag-{size}-{height}")),
        duration_ms: Some(600_000),
        width: Some(width),
        height: Some(height),
        video_codec: Some("hevc".to_string()),
        hdr_format: Some(hdr_format),
        audio_codec: Some("eac3".to_string()),
        audio_channels: Some(6),
    }
}

fn scanned(locator: &str, meta: FileMetadata) -> ScannedFile {
    ScannedFile {
        locator: locator.to_string(),
        size_bytes: meta.size_bytes,
        modified_at_epoch_sec: meta.modified_at_epoch_sec,
        etag: meta.etag,
    }
}

fn probe_meta(width: u32, height: u32, hdr_format: HdrFormat) -> FileProbe {
    FileProbe {
        duration_ms: Some(600_000),
        width: Some(width),
        height: Some(height),
        video_codec: Some("hevc".to_string()),
        hdr_format: Some(hdr_format),
        audio_codec: Some("eac3".to_string()),
        audio_channels: Some(6),
        bit_rate_bps: None,
        has_atmos: false,
        tracks: Vec::new(),
    }
}

fn create_source(db: &VeloxDatabase, name: &str) -> Source {
    db.create_source(&source_input(name, SourceKind::Local))
        .expect("create source")
}

fn scan_files(db: &VeloxDatabase, source_id: u64, files: &[ScannedFile]) -> ScanBatchResult {
    let session = db.begin_scan(source_id).expect("begin scan");
    let batch = db.write_scan_batch(session.id, files).expect("write batch");
    let finish = db.finish_scan(session.id, false, &[]).expect("finish scan");
    assert_eq!(finish.status, ScanStatus::Completed);
    batch
}

fn movie_scrape(title: &str, tmdb_id: Option<u64>) -> MovieScrape {
    MovieScrape {
        title: title.to_string(),
        original_title: None,
        sort_title: None,
        year: Some(2021),
        overview: Some("A fictional summary.".to_string()),
        runtime_ms: Some(600_000),
        rating: Some(7.5),
        genres: vec!["Drama".to_string(), "Science Fiction".to_string()],
        tmdb_id,
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn show_scrape(title: &str, tmdb_id: Option<u64>) -> ShowScrape {
    ShowScrape {
        title: title.to_string(),
        original_title: None,
        sort_title: None,
        year: Some(2020),
        overview: Some("A fictional series.".to_string()),
        rating: Some(8.1),
        genres: vec!["Drama".to_string()],
        tmdb_id,
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn episode_scrape(number: u32, title: &str, tmdb_id: Option<u64>) -> EpisodeScrape {
    EpisodeScrape {
        episode_number: number,
        title: title.to_string(),
        original_title: None,
        overview: None,
        runtime_ms: Some(2_400_000),
        rating: Some(7.8),
        tmdb_id,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn add_movie(
    db: &VeloxDatabase,
    source_id: u64,
    locator: &str,
    title: &str,
    tmdb: Option<u64>,
) -> (u64, Movie) {
    let batch = scan_files(db, source_id, &[scanned(locator, file_meta(1000))]);
    let file_id = batch.new_file_ids[0];
    let movie = db
        .test_write_movie_scrape(&[file_id], &movie_scrape(title, tmdb))
        .expect("write movie scrape");
    (file_id, movie)
}

fn add_episode(
    db: &VeloxDatabase,
    show_id: u64,
    season: u32,
    number: u32,
    title: &str,
    file_ids: &[u64],
) -> Episode {
    test_write_episode_scrape(
        db,
        show_id,
        season,
        &episode_scrape(number, title, Some(1000 + number as u64)),
        file_ids,
    )
    .expect("write episode")
}

fn set_added_at(db: &VeloxDatabase, table: &str, id: u64, added_at: i64) {
    let conn = db.write_conn().expect("write conn");
    if table == "shows" {
        conn.execute(
            "UPDATE shows SET added_at_epoch_sec = ?1,
                latest_episode_added_at_epoch_sec = ?1 WHERE id = ?2",
            params![added_at, id as i64],
        )
        .expect("update show added_at");
    } else {
        let sql = format!("UPDATE {table} SET added_at_epoch_sec = ?1, last_played_at_epoch_sec = NULL WHERE id = ?2");
        let _ = sql;
        conn.execute(
            &format!("UPDATE {table} SET added_at_epoch_sec = ?1 WHERE id = ?2"),
            params![added_at, id as i64],
        )
        .expect("update added_at");
    }
}

fn test_write_episode_scrape(
    db: &VeloxDatabase,
    show_id: u64,
    season_number: u32,
    scrape: &EpisodeScrape,
    file_ids: &[u64],
) -> Result<Episode, StorageError> {
    let episode = db.write_episode_scrape(show_id, season_number, scrape)?;
    if !file_ids.is_empty() {
        db.link_files(
            file_ids,
            &FileTarget::Episodes(vec![episode.id]),
            MatchOrigin::Auto,
        )?;
    }
    Ok(episode)
}

impl VeloxDatabase {
    fn set_movie_progress(
        &self,
        movie_id: u64,
        position_ms: u64,
        duration_ms: u64,
        updated_at_epoch_sec: i64,
    ) -> Result<(), StorageError> {
        let files: Vec<u64> = {
            let conn = self.read_conn()?;
            let mut stmt = conn
                .prepare("SELECT file_id FROM movie_files WHERE movie_id = ?1 ORDER BY file_id")?;
            let rows = stmt.query_map(params![movie_id as i64], |row| row.get::<_, i64>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row? as u64);
            }
            ids
        };
        for file_id in files {
            self.save_play_state(
                file_id,
                position_ms,
                duration_ms,
                false,
                updated_at_epoch_sec,
            )?;
        }
        Ok(())
    }

    fn set_episode_progress(
        &self,
        episode_id: u64,
        position_ms: u64,
        duration_ms: u64,
        updated_at_epoch_sec: i64,
    ) -> Result<(), StorageError> {
        let files: Vec<u64> = {
            let conn = self.read_conn()?;
            let mut stmt = conn.prepare(
                "SELECT file_id FROM episode_files WHERE episode_id = ?1 ORDER BY file_id",
            )?;
            let rows = stmt.query_map(params![episode_id as i64], |row| row.get::<_, i64>(0))?;
            let mut ids = Vec::new();
            for row in rows {
                ids.push(row? as u64);
            }
            ids
        };
        for file_id in files {
            self.save_play_state(
                file_id,
                position_ms,
                duration_ms,
                false,
                updated_at_epoch_sec,
            )?;
        }
        Ok(())
    }

    fn set_file_progress(
        &self,
        file_id: u64,
        position_ms: u64,
        duration_ms: u64,
        updated_at_epoch_sec: i64,
    ) -> Result<(), StorageError> {
        self.save_play_state(
            file_id,
            position_ms,
            duration_ms,
            false,
            updated_at_epoch_sec,
        )?;
        Ok(())
    }

    fn manual_match_movie(
        &self,
        file_id: u64,
        movie_id: u64,
    ) -> Result<MatchOutcome<()>, StorageError> {
        self.link_files(
            &[file_id],
            &FileTarget::Movie(movie_id),
            MatchOrigin::Manual,
        )
    }

    fn manual_match_episode(
        &self,
        file_id: u64,
        episode_id: u64,
    ) -> Result<MatchOutcome<()>, StorageError> {
        self.link_files(
            &[file_id],
            &FileTarget::Episodes(vec![episode_id]),
            MatchOrigin::Manual,
        )
    }

    fn delete_source(&self, source_id: u64) -> Result<bool, StorageError> {
        self.remove_source(source_id).map(|value| value.is_some())
    }
}

fn show_watched(db: &VeloxDatabase, show_id: u64) -> i64 {
    let sql = format!(
        "WITH {} SELECT watched FROM show_state WHERE show_id = ?1",
        crate::visibility::show_state_cte(Some(show_id))
    );
    db.read_conn()
        .expect("read")
        .query_row(&sql, params![show_id as i64], |row| row.get(0))
        .unwrap_or(0)
}

#[test]
fn migration_upgrades_legacy_database_without_losing_data() {
    let _serial = serial_test_guard();
    let path = unique_db_path();
    remove_db_files(&path);
    {
        let conn = Connection::open(&path).expect("raw open");
        conn.execute_batch(
            "
            CREATE TABLE playback_progress (
                media_id TEXT PRIMARY KEY,
                position_ms INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL,
                watched INTEGER NOT NULL DEFAULT 0,
                updated_at_epoch_sec INTEGER NOT NULL
            );
            CREATE TABLE track_preferences (
                scope_id TEXT PRIMARY KEY,
                preferred_audio_lang TEXT,
                preferred_audio_track_id INTEGER,
                preferred_subtitle_lang TEXT,
                preferred_subtitle_track_id INTEGER,
                preferred_subtitle_lang_2 TEXT,
                preferred_subtitle_track_id_2 INTEGER,
                subtitles_enabled INTEGER NOT NULL DEFAULT 1
            );
            CREATE TABLE settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at_epoch_sec INTEGER NOT NULL
            );
            INSERT INTO playback_progress VALUES ('legacy-media', 12000, 60000, 1, 111);
            INSERT INTO track_preferences VALUES ('legacy-scope', 'eng', 2, 'spa', 4, NULL, NULL, 0);
            INSERT INTO settings VALUES ('theme', 'dark', 5);
            PRAGMA user_version = 0;
            ",
        )
        .expect("legacy schema");
    }
    let db = VeloxDatabase::open(&path).expect("open upgraded");
    let pref = db
        .get_track_preference("legacy-scope")
        .expect("get legacy pref");
    assert_eq!(
        pref,
        Some(TrackPreference {
            scope_id: "legacy-scope".to_string(),
            preferred_audio_lang: Some("eng".to_string()),
            preferred_audio_track_id: Some(2),
            preferred_subtitle_lang: Some("spa".to_string()),
            preferred_subtitle_track_id: Some(4),
            subtitles_enabled: false,
            preferred_subtitle_lang_2: None,
            preferred_subtitle_track_id_2: None,
        })
    );
    assert_eq!(
        db.get_setting("theme").expect("get legacy setting"),
        Some("dark".to_string())
    );
    let version: i64 = db
        .read_conn()
        .expect("read conn")
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user version");
    assert_eq!(version, 1);
    let old_table: i64 = db
        .read_conn()
        .expect("read conn")
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'playback_progress'",
            [],
            |row| row.get(0),
        )
        .expect("legacy table lookup");
    assert_eq!(old_table, 0);
    db.create_source(&source_input("new-source", SourceKind::Local))
        .expect("new schema usable");
    drop(db);
    remove_db_files(&path);
}

#[test]
fn newer_schema_version_is_rejected_without_touching_file() {
    let _serial = serial_test_guard();
    let path = unique_db_path();
    remove_db_files(&path);
    {
        let conn = Connection::open(&path).expect("raw open");
        conn.execute_batch("CREATE TABLE marker (x INTEGER); PRAGMA user_version = 99;")
            .expect("newer schema");
    }
    let before = fs::read(&path).expect("read before");
    let result = VeloxDatabase::open(&path);
    match result {
        Err(StorageError::UnsupportedSchemaVersion { found, supported }) => {
            assert_eq!(found, 99);
            assert_eq!(supported, 1);
        }
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("newer schema must be rejected"),
    }
    let after = fs::read(&path).expect("read after");
    assert_eq!(before, after);
    remove_db_files(&path);
}

#[test]
fn foreign_keys_are_enabled_on_every_connection() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    {
        let write = db.write_conn().expect("write conn");
        let enabled: i64 = write
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("write pragma");
        assert_eq!(enabled, 1);
    }
    {
        let read = db.read_conn().expect("read conn");
        let enabled: i64 = read
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .expect("read pragma");
        assert_eq!(enabled, 1);
        let journal: String = read
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal mode");
        assert_eq!(journal.to_lowercase(), "wal");
    }
    let source = create_source(db, "cascade-source");
    let batch = scan_files(db, source.id, &[scanned("a.mkv", file_meta(50))]);
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Cascade", Some(501)),
        )
        .expect("scrape");
    assert_eq!(
        db.get_movie_detail(movie.id)
            .expect("detail")
            .expect("movie detail")
            .versions
            .len(),
        1
    );
    // Removing a source keeps files, links and progress.
    assert!(db
        .remove_source(source.id)
        .expect("remove source")
        .is_some());
    assert!(db.get_source(source.id).expect("removed source").is_none());
    let files: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("count files");
    assert_eq!(files, 1);
    let links: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM movie_files", [], |row| row.get(0))
        .expect("count links");
    assert_eq!(links, 1);
    // A hard row delete still cascades through foreign keys.
    db.write_conn()
        .expect("write")
        .execute(
            "DELETE FROM sources WHERE id = ?1",
            params![source.id as i64],
        )
        .expect("hard delete source");
    let files: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("count files after cascade");
    assert_eq!(files, 0);
    let links: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM movie_files", [], |row| row.get(0))
        .expect("count links after cascade");
    assert_eq!(links, 0);
    assert!(db.get_movie(movie.id).expect("movie").is_some());
    let bad_scan = db.begin_scan(999_999);
    assert!(matches!(
        bad_scan,
        Err(StorageError::NotFound {
            entity: "source",
            id: 999_999
        })
    ));
}

#[test]
fn scan_marks_missing_only_after_complete_finish() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "scan-source");
    let first = scan_files(
        db,
        source.id,
        &[
            scanned("a.mkv", file_meta(100)),
            scanned("b.mkv", file_meta(200)),
        ],
    );
    assert_eq!(first.new_file_ids.len(), 2);
    let movie = db
        .test_write_movie_scrape(
            &[first.new_file_ids[1]],
            &movie_scrape("Still Here", Some(601)),
        )
        .expect("scrape");

    let session = db.begin_scan(source.id).expect("begin");
    db.write_scan_batch(session.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch");
    let aborted = db.abort_scan(session.id).expect("abort");
    assert_eq!(aborted.status, ScanStatus::Interrupted);
    assert_eq!(aborted.files_marked_missing, 0);
    let missing_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since_epoch_sec IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count missing");
    assert_eq!(missing_count, 0);
    let page = db
        .get_library_page(&LibraryQuery::default())
        .expect("library");
    assert_eq!(page.total, 1);

    // Start another scan and never finish it; nothing may be marked missing.
    let abandoned = db.begin_scan(source.id).expect("begin abandoned");
    db.write_scan_batch(abandoned.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch abandoned");
    let missing_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since_epoch_sec IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count missing");
    assert_eq!(missing_count, 0);

    // A completed scan marks unseen files missing.
    let session = db.begin_scan(source.id).expect("begin complete");
    db.write_scan_batch(session.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch complete");
    let finished = db.finish_scan(session.id, false, &[]).expect("finish");
    assert_eq!(finished.status, ScanStatus::Completed);
    assert_eq!(finished.files_marked_missing, 1);
    let missing_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since_epoch_sec IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .expect("count missing");
    assert_eq!(missing_count, 1);
    let page = db
        .get_library_page(&LibraryQuery::default())
        .expect("library");
    assert_eq!(page.total, 0);
    let progress = db.get_movie_detail(movie.id).expect("detail");
    assert!(progress.is_some());
}

#[test]
fn scan_batches_report_new_changed_and_unchanged() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "batch-source");
    let session = db.begin_scan(source.id).expect("begin");
    let first = db
        .write_scan_batch(
            session.id,
            &[
                scanned("a.mkv", file_meta(100)),
                scanned("b.mkv", file_meta(200)),
            ],
        )
        .expect("first batch");
    assert_eq!(first.new_file_ids.len(), 2);
    assert!(first.changed_file_ids.is_empty());
    assert!(first.unchanged_file_ids.is_empty());

    let second = db
        .write_scan_batch(
            session.id,
            &[
                scanned("a.mkv", file_meta(100)),
                scanned("b.mkv", file_meta(250)),
                scanned("c.mkv", file_meta(300)),
            ],
        )
        .expect("second batch");
    assert_eq!(second.new_file_ids.len(), 1);
    assert_eq!(second.changed_file_ids.len(), 1);
    assert_eq!(second.unchanged_file_ids.len(), 1);
    assert_eq!(second.unchanged_file_ids[0], first.new_file_ids[0]);
    assert_eq!(second.changed_file_ids[0], first.new_file_ids[1]);
    db.finish_scan(session.id, false, &[]).expect("finish");
}

#[test]
fn missing_movie_hidden_progress_kept_and_unavailable_source_visible() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "nas-source");
    let (_, movie) = add_movie(
        db,
        source.id,
        "movie.mkv",
        "Hidden But Remembered",
        Some(701),
    );
    db.set_movie_progress(movie.id, 120_000, 600_000, 1000)
        .expect("progress");

    let session = db.begin_scan(source.id).expect("begin empty");
    let finish = db.finish_scan(session.id, true, &[]).expect("finish empty");
    assert_eq!(finish.files_marked_missing, 1);
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        0
    );
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress read")
        .expect("progress kept");
    assert_eq!(progress.position_ms, 120_000);
    assert!(db.get_movie(movie.id).expect("movie").is_some());

    // A second source with the same movie makes it visible again with progress.
    let source_b = create_source(db, "backup-source");
    let (_, recovered) = add_movie(
        db,
        source_b.id,
        "backup.mkv",
        "Hidden But Remembered",
        Some(701),
    );
    assert_eq!(recovered.id, movie.id);
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("kept")
            .position_ms,
        120_000
    );
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 1);

    // Unavailable source keeps its movies visible and marks versions unavailable.
    let source_c = create_source(db, "offline-source");
    let (_, movie_c) = add_movie(db, source_c.id, "offline.mkv", "Offline Movie", Some(702));
    let session = db.begin_scan(source_c.id).expect("begin offline");
    db.abort_scan(session.id).expect("abort offline");
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 2);
    let item = page
        .items
        .iter()
        .find(|item| item.id == movie_c.id)
        .expect("offline movie visible");
    assert!(!item.available);
    let detail = db
        .get_movie_detail(movie_c.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    assert!(!detail.versions[0].source_available);
    assert!(!detail.versions[0].available);
}

#[test]
fn readding_source_recovers_by_tmdb_then_title_and_year() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "original-source");
    let (_, movie) = add_movie(db, source.id, "orbit.mkv", "Fictional Orbit", Some(801));
    db.set_movie_progress(movie.id, 180_000, 600_000, 2000)
        .expect("progress");
    assert!(db.delete_source(source.id).expect("delete source"));
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        0
    );
    assert!(db.get_movie(movie.id).expect("movie").is_some());

    let source_again = create_source(db, "readded-source");
    let (_, recovered) = add_movie(
        db,
        source_again.id,
        "orbit-copy.mkv",
        "Fictional Orbit Different Title",
        Some(801),
    );
    assert_eq!(recovered.id, movie.id);
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("kept");
    assert_eq!(progress.position_ms, 180_000);

    // Title + year fallback when no TMDB id exists.
    let source_b = create_source(db, "title-source");
    let batch = scan_files(db, source_b.id, &[scanned("harbor.mkv", file_meta(100))]);
    let mut scrape = movie_scrape("Harbor Lights", None);
    scrape.year = Some(2019);
    let by_title = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("title scrape");
    db.set_movie_progress(by_title.id, 90_000, 600_000, 2100)
        .expect("title progress");
    assert!(db.delete_source(source_b.id).expect("delete title source"));

    let source_c = create_source(db, "title-source-again");
    let batch = scan_files(db, source_c.id, &[scanned("harbor2.mkv", file_meta(100))]);
    let mut scrape_same = movie_scrape("harbor lights", None);
    scrape_same.year = Some(2019);
    let recovered_title = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape_same)
        .expect("title reread");
    assert_eq!(recovered_title.id, by_title.id);
    assert_eq!(
        db.get_movie_progress(by_title.id)
            .expect("progress")
            .expect("kept")
            .position_ms,
        90_000
    );

    let mut scrape_other_year = movie_scrape("Harbor Lights", None);
    scrape_other_year.year = Some(2024);
    let different = db
        .test_write_movie_scrape(&[], &scrape_other_year)
        .expect("different year");
    assert_ne!(different.id, by_title.id);
}

#[test]
fn manual_match_merge_and_split_survive_scraping() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "manual-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("one.mkv", file_meta(100)),
            scanned("two.mkv", file_meta(200)),
            scanned("three.mkv", file_meta(300)),
        ],
    );
    let file_one = batch.new_file_ids[0];
    let file_two = batch.new_file_ids[1];
    let file_three = batch.new_file_ids[2];
    let movie_one = db
        .test_write_movie_scrape(&[file_one], &movie_scrape("Manual One", Some(901)))
        .expect("movie one");
    let movie_two = db
        .test_write_movie_scrape(&[file_two], &movie_scrape("Manual Two", Some(902)))
        .expect("movie two");
    let movie_three = db
        .test_write_movie_scrape(&[file_three], &movie_scrape("Manual Three", Some(903)))
        .expect("movie three");

    db.link_files(
        &[file_two],
        &FileTarget::Movie(movie_one.id),
        MatchOrigin::Manual,
    )
    .expect("merge");
    assert!(db.get_movie(movie_two.id).expect("old gone").is_none());
    let detail = db
        .get_movie_detail(movie_one.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 2);
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.id == file_two && version.manual_link));

    let auto_again = db
        .write_movie_match(
            &[file_two],
            &movie_scrape("Manual Two Scraped", Some(902)),
            MatchOrigin::Auto,
        )
        .expect("locked scrape");
    assert!(auto_again.item.is_none());
    assert_eq!(auto_again.skipped, vec![file_two]);
    let movie_one_after = db
        .get_movie(movie_one.id)
        .expect("movie one")
        .expect("exists");
    assert_eq!(movie_one_after.title, "Manual One");

    db.link_files(
        &[file_three],
        &FileTarget::Movie(movie_one.id),
        MatchOrigin::Manual,
    )
    .expect("manual match");
    assert!(db.get_movie(movie_three.id).expect("three gone").is_none());
    let locked = db
        .write_movie_match(
            &[file_three],
            &movie_scrape("Completely Different", Some(999)),
            MatchOrigin::Auto,
        )
        .expect("locked match scrape");
    assert!(locked.item.is_none());
    assert_eq!(locked.skipped, vec![file_three]);

    let auto_other = db
        .write_movie_match(
            &[file_one],
            &movie_scrape("Updated Same Id", Some(901)),
            MatchOrigin::Auto,
        )
        .expect("same id update");
    let updated = auto_other.item.expect("updated movie");
    assert_eq!(updated.id, movie_one.id);
    assert_eq!(updated.title, "Updated Same Id");

    let split = db
        .split_movie(movie_one.id, &[file_two], "Split Film", Some(2000))
        .expect("split");
    assert_ne!(split.id, movie_one.id);
    assert_eq!(split.match_status, MatchStatus::Unmatched);
    assert_eq!(split.tmdb_id, None);
    let split_scrape = db
        .write_movie_match(
            &[file_two],
            &movie_scrape("Merge Back Attempt", Some(902)),
            MatchOrigin::Auto,
        )
        .expect("split locked");
    assert!(split_scrape.item.is_none());
    let detail_one = db
        .get_movie_detail(movie_one.id)
        .expect("detail")
        .expect("movie");
    assert!(!detail_one
        .versions
        .iter()
        .any(|version| version.file.id == file_two));
}

#[test]
fn watched_flag_survives_rewatch_until_explicitly_cleared() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "watch-source");
    let (file_id, movie) = add_movie(db, source.id, "watch.mkv", "Watch State", Some(1001));
    db.save_play_state(file_id, 560_000, 600_000, false, 10)
        .expect("finish via ratio");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );

    // Replaying from the beginning saves low progress but must stay watched.
    db.save_play_state(file_id, 1_000, 600_000, false, 20)
        .expect("rewatch progress");
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("row");
    assert!(progress.watched);
    assert_eq!(progress.position_ms, 1_000);

    db.set_movie_progress(movie.id, 2_000, 600_000, 30)
        .expect("helper progress");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );

    db.mark_movie_watched(movie.id, false).expect("unwatch");
    assert!(db.get_movie_progress(movie.id).expect("progress").is_none());

    db.mark_movie_watched(movie.id, true).expect("watch");
    let watched = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("row");
    assert!(watched.watched);
    assert_eq!(watched.position_ms, 0);
}

#[test]
fn track_preferences_can_be_read_back() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let pref = TrackPreference {
        scope_id: "episode:42".to_string(),
        preferred_audio_lang: Some("jpn".to_string()),
        preferred_audio_track_id: Some(3),
        preferred_subtitle_lang: Some("eng".to_string()),
        preferred_subtitle_track_id: Some(7),
        subtitles_enabled: true,
        preferred_subtitle_lang_2: None,
        preferred_subtitle_track_id_2: None,
    };
    db.save_track_preference(&pref).expect("save pref");
    assert_eq!(
        db.get_track_preference("episode:42").expect("read pref"),
        Some(pref.clone())
    );
    let updated = TrackPreference {
        preferred_subtitle_lang: None,
        subtitles_enabled: false,
        ..pref
    };
    db.save_track_preference(&updated).expect("update pref");
    assert_eq!(
        db.get_track_preference("episode:42").expect("read pref"),
        Some(updated)
    );
    assert_eq!(db.get_track_preference("missing").expect("missing"), None);
    assert!(db.delete_track_preference("episode:42").expect("delete"));
    assert_eq!(db.get_track_preference("episode:42").expect("gone"), None);
}

#[test]
fn settings_round_trip() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    assert_eq!(db.get_setting("theme").expect("get"), None);
    db.set_setting("theme", "dark").expect("set");
    assert_eq!(
        db.get_setting("theme").expect("get"),
        Some("dark".to_string())
    );
    db.set_setting("theme", "light").expect("update");
    assert_eq!(
        db.get_setting("theme").expect("get"),
        Some("light".to_string())
    );
    assert!(db.delete_setting("theme").expect("delete"));
    assert_eq!(db.get_setting("theme").expect("get"), None);
}

#[test]
fn image_cache_evicts_lru_but_keeps_pause_frames() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "image-cache");
    let batch = scan_files(db, source.id, &[scanned("pause.mkv", file_meta(100))]);
    let pause_file = batch.new_file_ids[0];
    let owner = MediaRef::Movie(1);
    let poster = db
        .save_image(
            owner,
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/poster.jpg".to_string()),
                local_path: Some("poster.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(10),
            },
        )
        .expect("poster");
    let backdrop = db
        .save_image(
            owner,
            &ImageInput {
                kind: ImageKind::Backdrop,
                remote_url: Some("https://example.invalid/backdrop.jpg".to_string()),
                local_path: Some("backdrop.jpg".to_string()),
                width: Some(1280),
                height: Some(720),
                size_bytes: 200,
                last_used_at_epoch_sec: Some(20),
            },
        )
        .expect("backdrop");
    let replaced = db
        .save_pause_frame(pause_file, "pause.jpg", Some(1920), Some(1080), 500)
        .expect("pause frame");
    assert!(replaced.is_none());
    let pause = db
        .get_file_pause_frame(pause_file)
        .expect("get pause")
        .expect("pause row");
    assert!(pause.user_generated);
    assert!(!poster.user_generated);

    let huge = db.evict_images(u64::MAX).expect("huge limit");
    assert!(huge.evicted.is_empty());
    assert_eq!(huge.remaining_bytes, 300);

    let first = db.evict_images(200).expect("evict to 200");
    assert_eq!(first.evicted.len(), 1);
    assert_eq!(first.evicted[0].id, poster.id);
    assert_eq!(first.evicted[0].local_path.as_deref(), Some("poster.jpg"));
    assert_eq!(first.remaining_bytes, 200);
    let poster_after = db.get_image(poster.id).expect("get").expect("record kept");
    assert!(poster_after.local_path.is_none());
    assert_eq!(poster_after.size_bytes, 0);
    assert_eq!(
        poster_after.remote_url.as_deref(),
        Some("https://example.invalid/poster.jpg")
    );
    assert!(db.get_image(backdrop.id).expect("get").is_some());

    let second = db.evict_images(0).expect("evict to 0");
    assert_eq!(second.evicted.len(), 1);
    assert_eq!(second.evicted[0].id, backdrop.id);
    assert_eq!(second.remaining_bytes, 0);
    let backdrop_after = db
        .get_image(backdrop.id)
        .expect("get")
        .expect("record kept");
    assert!(backdrop_after.local_path.is_none());
    assert_eq!(backdrop_after.size_bytes, 0);
    let pause_after = db.get_image(pause.id).expect("get").expect("pause kept");
    assert_eq!(pause_after.local_path.as_deref(), Some("pause.jpg"));
    assert_eq!(pause_after.size_bytes, 500);
    let paths = db.list_local_image_paths().expect("local paths");
    assert!(paths.contains(&"pause.jpg".to_string()));
    assert!(!paths.contains(&"poster.jpg".to_string()));
    assert!(!paths.contains(&"backdrop.jpg".to_string()));

    // A cleared entry can be downloaded again into the same record.
    let redownloaded = db
        .save_image(
            owner,
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/poster.jpg".to_string()),
                local_path: Some("cache/poster-new.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 120,
                last_used_at_epoch_sec: Some(30),
            },
        )
        .expect("redownload");
    assert_eq!(redownloaded.id, poster.id);
    assert_eq!(redownloaded.size_bytes, 120);
    assert_eq!(
        redownloaded.local_path.as_deref(),
        Some("cache/poster-new.jpg")
    );

    // Touching an image updates its last-used time.
    let touched = db
        .save_image(
            MediaRef::Movie(2),
            &ImageInput {
                kind: ImageKind::Logo,
                remote_url: Some("https://example.invalid/logo.png".to_string()),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 50,
                last_used_at_epoch_sec: Some(5),
            },
        )
        .expect("logo");
    assert!(db.touch_image(touched.id, 500).expect("touch"));
    let listed = db.list_images(MediaRef::Movie(2)).expect("list");
    assert_eq!(listed[0].last_used_at_epoch_sec, 500);
}

#[test]
fn scrape_show_details_adjacency_and_bulk_watch_marks() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "series-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie.mkv", file_meta(1000)),
            scanned("s01e01.mkv", file_meta(2000)),
            scanned("s01e02-e03.mkv", file_meta(3000)),
            scanned("unmatched.mkv", file_meta(4000)),
        ],
    );
    let movie_file = batch.new_file_ids[0];
    let ep1_file = batch.new_file_ids[1];
    let ep23_file = batch.new_file_ids[2];

    let mut movie_data = movie_scrape("Fictional Cast Movie", Some(1101));
    movie_data.people = vec![
        CreditInput {
            name: "Mina Hart".to_string(),
            tmdb_id: Some(5011),
            role: "cast".to_string(),
            department: None,
            character: Some("Captain".to_string()),
            order: 1,
        },
        CreditInput {
            name: "Owen Reed".to_string(),
            tmdb_id: Some(5012),
            role: "crew".to_string(),
            department: Some("Directing".to_string()),
            character: None,
            order: 0,
        },
    ];
    movie_data.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/poster".to_string()),
        local_path: Some("cache/poster.jpg".to_string()),
        width: Some(500),
        height: Some(750),
        size_bytes: 1200,
        last_used_at_epoch_sec: Some(100),
    }];
    let movie = db
        .test_write_movie_scrape(&[movie_file], &movie_data)
        .expect("write movie");
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie detail");
    assert_eq!(detail.movie.id, movie.id);
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions[0].available);
    assert!(!detail.versions[0].manual_link);
    assert_eq!(detail.people.len(), 2);
    assert!(detail
        .people
        .iter()
        .any(|credit| credit.person.name == "Mina Hart"));
    assert!(detail.progress.is_none());
    assert_eq!(
        db.list_images(MediaRef::Movie(movie.id))
            .expect("images")
            .len(),
        1
    );

    let unmatched_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[3]],
            &movie_scrape("Needs A Match", None),
        )
        .expect("unmatched movie");
    assert_eq!(unmatched_movie.match_status, MatchStatus::Unmatched);
    let unmatched = db.get_unmatched_media().expect("unmatched");
    assert!(unmatched.movies.iter().any(|m| m.id == unmatched_movie.id));

    let mut show_data = show_scrape("Fictional Station", Some(2201));
    show_data.people = vec![CreditInput {
        name: "Mina Hart".to_string(),
        tmdb_id: Some(5011),
        role: "cast".to_string(),
        department: None,
        character: Some("Commander".to_string()),
        order: 1,
    }];
    let show = db.test_write_show_scrape(&show_data).expect("write show");
    let season = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: Some("Arrival".to_string()),
                overview: None,
                images: vec![ImageInput {
                    kind: ImageKind::Backdrop,
                    remote_url: Some("https://example.invalid/season".to_string()),
                    local_path: None,
                    width: Some(1280),
                    height: Some(720),
                    size_bytes: 500,
                    last_used_at_epoch_sec: None,
                }],
            },
        )
        .expect("write season");
    assert_eq!(season.season_number, 1);
    let mut ep1_data = episode_scrape(1, "First Light", Some(3301));
    ep1_data.people = vec![CreditInput {
        name: "Tessa Voss".to_string(),
        tmdb_id: Some(5013),
        role: "cast".to_string(),
        department: None,
        character: Some("Pilot".to_string()),
        order: 2,
    }];
    let ep1 = test_write_episode_scrape(db, show.id, 1, &ep1_data, &[ep1_file]).expect("ep1");
    let ep2 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(2, "Second Orbit", Some(1002)))
        .expect("ep2 metadata");
    let ep3 = db
        .write_episode_scrape(show.id, 1, &episode_scrape(3, "Third Orbit", Some(1003)))
        .expect("ep3 metadata");
    db.link_files(
        &[ep23_file],
        &FileTarget::Episodes(vec![ep2.id, ep3.id]),
        MatchOrigin::Auto,
    )
    .expect("link multi-episode file");

    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert_eq!(show_detail.seasons.len(), 1);
    assert_eq!(show_detail.seasons[0].episodes.len(), 3);
    assert_eq!(show_detail.people.len(), 1);
    assert!(show_detail.seasons[0]
        .episodes
        .iter()
        .all(|episode| episode.available));
    assert_eq!(
        db.list_images(MediaRef::Season(season.id))
            .expect("images")
            .len(),
        1
    );

    let ep1_adj = db
        .get_adjacent_episodes(ep1.id, None)
        .expect("adj")
        .expect("exists");
    assert!(ep1_adj.previous.is_none());
    assert_eq!(ep1_adj.next.expect("next").id, ep2.id);
    let ep2_adj = db
        .get_adjacent_episodes(ep2.id, None)
        .expect("adj")
        .expect("exists");
    assert_eq!(ep2_adj.previous.expect("prev").id, ep1.id);
    assert_eq!(ep2_adj.next.expect("next").id, ep3.id);

    db.set_episode_progress(ep1.id, 500_000, 2_400_000, 40)
        .expect("ep progress");
    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert_eq!(
        show_detail.seasons[0].episodes[0]
            .progress
            .as_ref()
            .expect("progress")
            .position_ms,
        500_000
    );

    assert_eq!(
        db.mark_season_watched(show.id, 1, true)
            .expect("season watch")
            .previous
            .len(),
        2
    );
    for id in [ep1.id, ep2.id, ep3.id] {
        assert!(
            db.get_episode_progress(id)
                .expect("progress")
                .expect("row")
                .watched
        );
    }
    assert!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .items
            .iter()
            .find(|item| item.media_type == MediaType::Show && item.id == show.id)
            .expect("show item")
            .watched
    );
    assert_eq!(
        db.mark_season_watched(show.id, 1, false)
            .expect("unwatch")
            .previous
            .len(),
        2
    );
    for id in [ep1.id, ep2.id, ep3.id] {
        assert!(db.get_episode_progress(id).expect("progress").is_none());
    }
    assert_eq!(
        db.mark_show_watched(show.id, true)
            .expect("show watch")
            .previous
            .len(),
        2
    );
    assert_eq!(
        db.mark_show_watched(show.id, false)
            .expect("show unwatch")
            .previous
            .len(),
        2
    );
}

#[test]
fn continue_watching_rules() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "home-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("short.mkv", file_meta(1000)),
            scanned("long.mkv", file_meta(1000)),
            scanned("watched.mkv", file_meta(1000)),
            scanned("s01e01.mkv", file_meta(1000)),
            scanned("s01e02.mkv", file_meta(1000)),
            scanned("s01e03.mkv", file_meta(1000)),
        ],
    );
    let short_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Short Open", Some(4001)),
        )
        .expect("short movie");
    let long_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[1]],
            &movie_scrape("Long Open", Some(4002)),
        )
        .expect("long movie");
    let watched_movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[2]],
            &movie_scrape("Watched Movie", Some(4003)),
        )
        .expect("watched movie");
    let show = db
        .test_write_show_scrape(&show_scrape("Home Show", Some(4100)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[3]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[4]]);
    let ep3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[5]]);

    db.set_movie_progress(short_movie.id, 30_000, 600_000, 500)
        .expect("short progress");
    db.set_movie_progress(long_movie.id, 120_000, 600_000, 100)
        .expect("long progress");
    db.set_movie_progress(watched_movie.id, 590_000, 600_000, 400)
        .expect("watched progress");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(short_movie.id)));
    assert!(items
        .iter()
        .any(|item| item.movie.as_ref().map(|m| m.id) == Some(long_movie.id)));
    assert!(items
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(watched_movie.id)));
    assert!(items
        .iter()
        .all(|item| item.episode.as_ref().map(|e| e.id) != Some(ep3.id)));

    // Finishing episode one surfaces episode two as next up.
    db.set_episode_progress(ep1.id, 2_280_000, 2_400_000, 50)
        .expect("finish ep1");
    let items = db.get_continue_watching(10).expect("continue");
    let show_items: Vec<_> = items.iter().filter(|item| item.show.is_some()).collect();
    assert_eq!(show_items.len(), 1);
    let next_episode = show_items[0].episode.as_ref().expect("episode");
    assert_eq!(next_episode.id, ep2.id);
    assert_eq!(show_items[0].position_ms, 0);

    // Episode two in progress has one entry for the show.
    db.set_episode_progress(ep2.id, 120_000, 2_400_000, 60)
        .expect("ep2 progress");
    let items = db.get_continue_watching(10).expect("continue");
    let show_items: Vec<_> = items.iter().filter(|item| item.show.is_some()).collect();
    assert_eq!(show_items.len(), 1);
    assert_eq!(show_items[0].episode.as_ref().expect("episode").id, ep2.id);
    assert_eq!(show_items[0].position_ms, 120_000);

    // Opening episode three for less than a minute keeps episode two listed.
    db.set_episode_progress(ep3.id, 10_000, 2_400_000, 70)
        .expect("ep3 just opened");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.episode.as_ref().map(|e| e.id) != Some(ep3.id)));
    let show_items: Vec<_> = items.iter().filter(|item| item.show.is_some()).collect();
    assert_eq!(show_items.len(), 1);
    assert_eq!(show_items[0].episode.as_ref().expect("episode").id, ep2.id);
}

#[test]
fn recently_added_and_long_unwatched() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let now = 1_800_000_000;
    let day = 86_400;
    let source = create_source(db, "home-order-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("old.mkv", file_meta(1000)),
            scanned("recent.mkv", file_meta(1000)),
            scanned("opened.mkv", file_meta(1000)),
            scanned("show.mkv", file_meta(1000)),
        ],
    );
    let old_unwatched = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Old Unwatched", Some(4201)),
        )
        .expect("old unwatched");
    let recent_unwatched = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[1]],
            &movie_scrape("Recent Unwatched", Some(4202)),
        )
        .expect("recent unwatched");
    let old_opened = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[2]],
            &movie_scrape("Old Opened", Some(4203)),
        )
        .expect("old opened");
    set_added_at(db, "movies", old_unwatched.id, now - 40 * day);
    set_added_at(db, "movies", recent_unwatched.id, now - 5 * day);
    set_added_at(db, "movies", old_opened.id, now - 50 * day);
    db.set_movie_progress(old_opened.id, 90_000, 600_000, now - 20 * day)
        .expect("opened progress");

    let show = db
        .test_write_show_scrape(&show_scrape("Old Show", Some(4204)))
        .expect("show");
    let _ep = add_episode(db, show.id, 1, 1, "Pilot", &[batch.new_file_ids[3]]);
    set_added_at(db, "shows", show.id, now - 35 * day);

    let recent = db.get_recently_added(10).expect("recent");
    assert_eq!(recent.len(), 4);
    assert_eq!(recent[0].media_type, MediaType::Movie);
    assert_eq!(recent[0].id, recent_unwatched.id);
    assert_eq!(recent[1].id, show.id);
    assert_eq!(recent[2].id, old_unwatched.id);

    let long = db.get_long_unwatched_at(30, now, 10).expect("long");
    let ids: Vec<(MediaType, u64)> = long.iter().map(|item| (item.media_type, item.id)).collect();
    assert_eq!(
        ids,
        vec![
            (MediaType::Movie, old_unwatched.id),
            (MediaType::Show, show.id)
        ]
    );
    assert!(long.iter().all(|item| item.id != old_opened.id));
    assert!(long.iter().all(|item| item.id != recent_unwatched.id));

    let long_60 = db.get_long_unwatched_at(60, now, 10).expect("long 60");
    assert!(long_60.is_empty());
}

#[test]
fn library_filters_sort_pagination_and_facets() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "library-a");
    let source_b = create_source(db, "library-b");

    let batch_a = scan_files(
        db,
        source_a.id,
        &[
            scanned(
                "alpha.mkv",
                file_meta_video(100, 1920, 1080, HdrFormat::Sdr),
            ),
            scanned(
                "beta.mkv",
                file_meta_video(200, 3840, 2160, HdrFormat::Hdr10),
            ),
        ],
    );
    db.write_file_probe(
        batch_a.new_file_ids[0],
        &probe_meta(1920, 1080, HdrFormat::Sdr),
    )
    .expect("probe alpha");
    db.write_file_probe(
        batch_a.new_file_ids[1],
        &probe_meta(3840, 2160, HdrFormat::Hdr10),
    )
    .expect("probe beta");
    let mut alpha_scrape = movie_scrape("Alpha", Some(5101));
    alpha_scrape.year = Some(2001);
    alpha_scrape.rating = Some(8.5);
    alpha_scrape.genres = vec!["Drama".to_string(), "Comedy".to_string()];
    let alpha = db
        .test_write_movie_scrape(&[batch_a.new_file_ids[0]], &alpha_scrape)
        .expect("alpha");
    set_added_at(db, "movies", alpha.id, 100);

    let mut beta_scrape = movie_scrape("Beta", Some(5102));
    beta_scrape.year = Some(2010);
    beta_scrape.rating = Some(6.0);
    beta_scrape.genres = vec!["Drama".to_string()];
    let beta = db
        .test_write_movie_scrape(&[batch_a.new_file_ids[1]], &beta_scrape)
        .expect("beta");
    set_added_at(db, "movies", beta.id, 200);
    db.set_movie_progress(beta.id, 300_000, 600_000, 500)
        .expect("beta playback");
    db.mark_movie_watched(beta.id, true).expect("watch beta");

    let batch_b = scan_files(
        db,
        source_b.id,
        &[
            scanned("gamma.mkv", file_meta_video(300, 1280, 720, HdrFormat::Sdr)),
            scanned(
                "delta.mkv",
                file_meta_video(400, 1920, 1080, HdrFormat::Hdr10),
            ),
        ],
    );
    db.write_file_probe(
        batch_b.new_file_ids[0],
        &probe_meta(1280, 720, HdrFormat::Sdr),
    )
    .expect("probe gamma");
    db.write_file_probe(
        batch_b.new_file_ids[1],
        &probe_meta(1920, 1080, HdrFormat::Hdr10),
    )
    .expect("probe delta");
    let mut gamma_scrape = movie_scrape("Gamma", Some(5103));
    gamma_scrape.year = Some(2022);
    gamma_scrape.rating = Some(9.1);
    gamma_scrape.genres = vec!["Horror".to_string()];
    let gamma = db
        .test_write_movie_scrape(&[batch_b.new_file_ids[0]], &gamma_scrape)
        .expect("gamma");
    set_added_at(db, "movies", gamma.id, 300);

    let mut delta_scrape = show_scrape("Delta Show", Some(5104));
    delta_scrape.year = Some(2015);
    delta_scrape.rating = Some(8.1);
    delta_scrape.genres = vec!["Drama".to_string()];
    let delta = db.test_write_show_scrape(&delta_scrape).expect("delta");
    add_episode(
        db,
        delta.id,
        1,
        1,
        "Delta Pilot",
        &[batch_b.new_file_ids[1]],
    );
    set_added_at(db, "shows", delta.id, 400);

    let all = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            offset: 0,
            ..Default::default()
        })
        .expect("all");
    assert_eq!(all.total, 4);
    assert_eq!(
        all.items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Delta Show", "Gamma", "Beta", "Alpha"]
    );

    let query = |filter: LibraryFilter| LibraryQuery {
        filter,
        sort: LibrarySort::AddedAt,
        direction: SortDirection::Desc,
        limit: 50,
        offset: 0,
    };
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            media_type: Some(MediaType::Movie),
            ..Default::default()
        }))
        .expect("movies")
        .total,
        3
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            source_id: Some(source_a.id),
            ..Default::default()
        }))
        .expect("source a")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            watched: Some(true),
            ..Default::default()
        }))
        .expect("watched")
        .total,
        1
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            genre: Some("drama".to_string()),
            ..Default::default()
        }))
        .expect("genre")
        .total,
        3
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            year_min: Some(2005),
            year_max: Some(2016),
            ..Default::default()
        }))
        .expect("years")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            resolution: Some(ResolutionBucket::Uhd4k),
            ..Default::default()
        }))
        .expect("4k")
        .total,
        1
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            resolution: Some(ResolutionBucket::FullHd1080),
            ..Default::default()
        }))
        .expect("1080")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        }))
        .expect("hdr")
        .total,
        2
    );
    assert_eq!(
        db.get_library_page(&query(LibraryFilter {
            keyword: Some("ALPH".to_string()),
            ..Default::default()
        }))
        .expect("keyword")
        .total,
        1
    );

    let title_asc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Title,
            direction: SortDirection::Asc,
            limit: 10,
            ..Default::default()
        })
        .expect("title sort");
    assert_eq!(
        title_asc
            .items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Alpha", "Beta", "Delta Show", "Gamma"]
    );
    let year_desc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Year,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("year sort");
    assert_eq!(
        year_desc
            .items
            .iter()
            .map(|item| item.year)
            .collect::<Vec<_>>(),
        vec![Some(2022), Some(2015), Some(2010), Some(2001)]
    );
    let rating_desc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::Rating,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("rating sort");
    assert_eq!(rating_desc.items[0].title, "Gamma");
    let last_played = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::LastPlayed,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("last played sort");
    assert_eq!(last_played.items[0].id, beta.id);

    let page = db
        .get_library_page(&LibraryQuery {
            limit: 2,
            offset: 1,
            ..Default::default()
        })
        .expect("page");
    assert_eq!(page.total, 4);
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.title.as_str())
            .collect::<Vec<_>>(),
        vec!["Gamma", "Beta"]
    );

    let facets = db.get_library_facets().expect("facets");
    let find = |list: &[FacetCount], value: &str| {
        list.iter()
            .find(|item| item.value == value)
            .map(|item| item.count)
    };
    assert_eq!(find(&facets.types, "movie"), Some(3));
    assert_eq!(find(&facets.types, "show"), Some(1));
    assert_eq!(find(&facets.watched, "watched"), Some(1));
    assert_eq!(find(&facets.watched, "unwatched"), Some(3));
    assert_eq!(find(&facets.genres, "Drama"), Some(3));
    assert_eq!(find(&facets.genres, "Horror"), Some(1));
    assert_eq!(find(&facets.years, "2010"), Some(1));
    assert_eq!(find(&facets.resolutions, "4k"), Some(1));
    assert_eq!(find(&facets.resolutions, "1080p"), Some(2));
    assert_eq!(find(&facets.hdr_formats, "hdr10"), Some(2));
    let source_a_facet = facets
        .sources
        .iter()
        .find(|item| item.source_id == source_a.id)
        .expect("source facet a");
    assert_eq!(source_a_facet.count, 2);
    let source_b_facet = facets
        .sources
        .iter()
        .find(|item| item.source_id == source_b.id)
        .expect("source facet b");
    assert_eq!(source_b_facet.count, 2);
}

#[test]
fn search_ignores_case_width_punctuation_and_finds_people_and_two_han_chars() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "search-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("night.mkv", file_meta(100)),
            scanned("star.mkv", file_meta(100)),
        ],
    );
    let mut movie = movie_scrape("Night Signal", Some(6101));
    movie.original_title = Some("夜航星图".to_string());
    movie.people = vec![CreditInput {
        name: "Mina Hart".to_string(),
        tmdb_id: Some(6102),
        role: "cast".to_string(),
        department: None,
        character: Some("Lead".to_string()),
        order: 1,
    }];
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &movie)
        .expect("movie");
    let mut show_data = show_scrape("Star Harbor", Some(6201));
    show_data.original_title = Some("星港纪事".to_string());
    show_data.people = vec![CreditInput {
        name: "Mina Hart".to_string(),
        tmdb_id: Some(6102),
        role: "cast".to_string(),
        department: None,
        character: Some("Captain".to_string()),
        order: 1,
    }];
    let show = db.test_write_show_scrape(&show_data).expect("show");
    add_episode(db, show.id, 1, 1, "Pilot", &[batch.new_file_ids[1]]);

    let hyphen = db.search("night-signal", 10).expect("hyphen search");
    assert!(hyphen
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == movie.id));
    let full_width = db
        .search("ＮＩＧＨＴ　ＳＩＧＮＡＬ", 10)
        .expect("width search");
    assert!(full_width
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == movie.id));
    let two_han = db.search("夜航", 10).expect("two han search");
    assert!(two_han
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == movie.id));
    let other_han = db.search("星港", 10).expect("show original search");
    assert!(other_han
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == show.id));
    let person = db.search("MINA-HART", 10).expect("person search");
    assert!(person
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie
            && hit.id == movie.id
            && hit.matched_person.as_deref() == Some("Mina Hart")));
    assert!(person
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == show.id));
    assert!(person.people.iter().any(|p| p.name == "Mina Hart"));
    let limited = db.search("star", 1).expect("limited");
    assert!(limited.media.len() <= 1);
    let none = db.search("---", 10).expect("punctuation only");
    assert!(none.media.is_empty());
}

#[test]
fn home_and_library_reads_do_not_wait_for_bulk_scan_writes() {
    let _serial = serial_test_guard();
    let path = unique_db_path();
    remove_db_files(&path);
    let db = Arc::new(VeloxDatabase::open(&path).expect("open"));
    let source = db
        .create_source(&source_input("wal-source", SourceKind::Smb))
        .expect("source");
    let source_id = source.id;
    let (tx, rx) = mpsc::channel();
    let writer = Arc::clone(&db);
    let handle = std::thread::spawn(move || {
        let mut conn = writer.write_conn().expect("writer conn");
        let tx_write = conn.transaction().expect("writer tx");
        {
            let mut stmt = tx_write
                .prepare(
                    "INSERT INTO files (source_id, locator, size_bytes, hdr_format, first_seen_at_epoch_sec)
                     VALUES (?1, ?2, ?3, 'sdr', ?4)",
                )
                .expect("prepare insert");
            for index in 0..8_000 {
                stmt.execute(params![
                    source_id as i64,
                    format!("bulk-{index}.mkv"),
                    1024_i64,
                    1_700_000_000_i64,
                ])
                .expect("bulk insert");
            }
        }
        tx.send(()).expect("signal started");
        std::thread::sleep(Duration::from_millis(1_000));
        tx_write.commit().expect("commit bulk");
    });

    rx.recv().expect("writer started");
    let start = Instant::now();
    let recent = db.get_recently_added(10).expect("recent");
    let continuing = db.get_continue_watching(10).expect("continue");
    let long = db
        .get_long_unwatched_at(30, 1_800_000_000, 10)
        .expect("long");
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("library");
    let elapsed = start.elapsed();
    assert!(recent.is_empty());
    assert!(continuing.is_empty());
    assert!(long.is_empty());
    assert_eq!(page.total, 0);
    assert!(
        elapsed < Duration::from_millis(500),
        "home/library reads waited for writer: {elapsed:?}"
    );
    handle.join().expect("writer thread");
    let file_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .expect("count");
    assert_eq!(file_count, 8_000);
    drop(db);
    remove_db_files(&path);
}

fn explain_plan(db: &VeloxDatabase, sql: &str, values: &[rusqlite::types::Value]) -> Vec<String> {
    let conn = db.read_conn().expect("read conn");
    let mut stmt = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .expect("explain prepare");
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
            row.get::<_, String>(3)
        })
        .expect("explain query");
    let mut lines = Vec::new();
    for row in rows {
        lines.push(row.expect("plan row"));
    }
    lines
}

#[test]
fn explain_query_plans_use_indexes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let recent_plan = explain_plan(
        db,
        crate::home::RECENT_IDS_SQL,
        &[rusqlite::types::Value::Integer(20)],
    );
    let long_plan = explain_plan(
        db,
        &crate::home::long_unwatched_ids_sql(),
        &[
            rusqlite::types::Value::Integer(1_700_000_000),
            rusqlite::types::Value::Integer(20),
        ],
    );
    let continue_movie_plan = explain_plan(
        db,
        &crate::home::continue_movies_sql(),
        &[rusqlite::types::Value::Integer(20)],
    );
    let continue_episode_plan = explain_plan(
        db,
        &crate::home::show_episodes_sql(),
        &[rusqlite::types::Value::Integer(1)],
    );
    let (library_sql, library_params) =
        crate::library::build_library_page_query(&LibraryQuery::default());
    let library_plan = explain_plan(db, &library_sql, &library_params);
    let (library_count_sql, library_count_params) =
        crate::library::build_library_count_query(&LibraryFilter::default());
    let library_count_plan = explain_plan(db, &library_count_sql, &library_count_params);
    let (filtered_sql, filtered_params) = crate::library::build_library_page_query(&LibraryQuery {
        filter: LibraryFilter {
            source_id: Some(1),
            watched: Some(false),
            genre: Some("Drama".to_string()),
            year_min: Some(2000),
            year_max: Some(2025),
            resolution: Some(ResolutionBucket::FullHd1080),
            hdr_format: Some(HdrFormat::Hdr10),
            ..Default::default()
        },
        sort: LibrarySort::Rating,
        direction: SortDirection::Desc,
        limit: 20,
        offset: 0,
    });
    let filtered_plan = explain_plan(db, &filtered_sql, &filtered_params);
    let show_state_sql = format!(
        "WITH {} SELECT s.id, s.year, COALESCE(sp.watched, 0) FROM shows s LEFT JOIN show_state sp ON sp.show_id = s.id",
        crate::visibility::show_state_cte(None)
    );
    let show_state_plan = explain_plan(db, &show_state_sql, &[]);
    assert!(show_state_plan
        .iter()
        .any(|line| line.contains("MATERIALIZE show_state")));
    for line in &show_state_plan {
        if line.starts_with("SCAN ") {
            assert!(
                !line.contains("ef") && !line.contains("episode_files"),
                "show_state nested scan: {line}"
            );
        }
    }
    let single_show_sql = format!(
        "WITH {} SELECT watched FROM show_state WHERE show_id = 1",
        crate::visibility::show_state_cte(Some(1))
    );
    let single_show_plan = explain_plan(db, &single_show_sql, &[]);
    assert!(single_show_plan
        .iter()
        .any(|line| line.contains("idx_episode_files_show")));

    println!("recent: {recent_plan:?}");
    println!("long: {long_plan:?}");
    println!("continue_movies: {continue_movie_plan:?}");
    println!("continue_episodes: {continue_episode_plan:?}");
    println!("library: {library_plan:?}");
    println!("library_count: {library_count_plan:?}");
    println!("filtered: {filtered_plan:?}");

    for (name, plan) in [
        ("recent", &recent_plan),
        ("long", &long_plan),
        ("continue_movies", &continue_movie_plan),
        ("continue_episodes", &continue_episode_plan),
        ("library", &library_plan),
        ("library_count", &library_count_plan),
        ("filtered", &filtered_plan),
    ] {
        let uses_index = plan
            .iter()
            .any(|line| line.contains("USING INDEX") || line.contains("USING COVERING INDEX"));
        assert!(uses_index, "{name} plan does not use an index: {plan:?}");
    }
    assert!(recent_plan
        .iter()
        .any(|line| line.contains("idx_movies_added")));
    assert!(recent_plan
        .iter()
        .any(|line| line.contains("idx_shows_latest_episode_added")));
    assert!(long_plan
        .iter()
        .any(|line| line.contains("idx_movies_added")));
    assert!(long_plan
        .iter()
        .any(|line| line.contains("idx_shows_added")));
    assert!(continue_movie_plan
        .iter()
        .any(|line| line.contains("idx_movie_files_movie")));
    assert!(continue_movie_plan
        .iter()
        .any(|line| line.contains("USING INTEGER PRIMARY KEY")));
    assert!(continue_episode_plan
        .iter()
        .any(|line| line.contains("idx_episodes_show")));
    assert!(continue_episode_plan
        .iter()
        .any(|line| line.contains("episode_files")));
    assert!(continue_episode_plan
        .iter()
        .any(|line| line.contains("idx_play_states_last_played")
            || line.contains("USING INTEGER PRIMARY KEY")));
    assert!(filtered_plan
        .iter()
        .any(|line| line.contains("idx_movies_year")));
    assert!(filtered_plan
        .iter()
        .any(|line| line.contains("idx_shows_year")));
}
#[test]
fn scale_home_library_and_search_under_50ms_in_debug() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let now = 1_800_000_000_i64;
    let day = 86_400_i64;
    {
        let mut conn = db.write_conn().expect("write conn");
        let tx = conn.transaction().expect("tx");
        let source1: i64 = {
            tx.execute(
                "INSERT INTO sources (kind, name, address, options, sort_order, available, created_at_epoch_sec)
                 VALUES ('local', 'scale-a', '/scale/a', '', 0, 1, ?1)",
                params![now],
            )
            .expect("source a");
            tx.last_insert_rowid()
        };
        let source2: i64 = {
            tx.execute(
                "INSERT INTO sources (kind, name, address, options, sort_order, available, created_at_epoch_sec)
                 VALUES ('local', 'scale-b', '/scale/b', '', 1, 1, ?1)",
                params![now],
            )
            .expect("source b");
            tx.last_insert_rowid()
        };

        let genre_pool = ["Drama", "Comedy", "Horror", "Action", "Science Fiction"];
        let mut file_stmt = tx
            .prepare(
                "INSERT INTO files (
                    source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                    duration_ms, width, height, video_codec, hdr_format,
                    audio_codec, audio_channels, first_seen_at_epoch_sec,
                    seen_in_scan, probed, in_library
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'hevc', ?10, 'eac3', 6, ?11, 1, 1, 1)",
            )
            .expect("file stmt");
        let mut movie_stmt = tx
            .prepare(
                "INSERT INTO movies (
                    title, original_title, sort_title, year, overview, runtime_ms,
                    rating, tmdb_id, imdb_id, match_status, added_at_epoch_sec,
                    title_search, original_search, sort_key, title_pinyin,
                    title_initials, original_pinyin, original_initials
                 ) VALUES (?1, ?2, ?3, ?4, ?5, 600000, ?6, ?7, NULL, 'auto', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )
            .expect("movie stmt");
        let mut movie_genre_stmt = tx
            .prepare("INSERT OR IGNORE INTO movie_genres (movie_id, genre) VALUES (?1, ?2)")
            .expect("movie genre stmt");
        let mut movie_file_stmt = tx
            .prepare(
                "INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec)
                 VALUES (?1, ?2, ?3)",
            )
            .expect("movie file stmt");
        let mut show_stmt = tx
            .prepare(
                "INSERT INTO shows (
                    title, original_title, sort_title, year, overview, rating,
                    tmdb_id, imdb_id, match_status, added_at_epoch_sec,
                    latest_episode_added_at_epoch_sec,
                    title_search, original_search, sort_key, title_pinyin,
                    title_initials, original_pinyin, original_initials
                 ) VALUES (?1, NULL, ?1, ?2, 'Series', ?3, ?4, NULL, 'auto', ?5, ?5, ?6, '', ?7, ?8, ?9, '', '')",
            )
            .expect("show stmt");
        let mut show_genre_stmt = tx
            .prepare("INSERT INTO show_genres (show_id, genre) VALUES (?1, ?2)")
            .expect("show genre stmt");
        let mut season_stmt = tx
            .prepare(
                "INSERT INTO seasons (show_id, season_number, title, overview)
                 VALUES (?1, ?2, ?3, NULL)",
            )
            .expect("season stmt");
        let mut episode_stmt = tx
            .prepare(
                "INSERT INTO episodes (
                    show_id, season_id, season_number, episode_number,
                    title, original_title, overview, runtime_ms, rating,
                    tmdb_id, match_status, added_at_epoch_sec,
                    first_file_added_at_epoch_sec
                 ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, 2400000, 7.5, ?6, 'auto', ?7, ?7)",
            )
            .expect("episode stmt");
        let mut episode_file_stmt = tx
            .prepare("INSERT INTO episode_files (file_id, episode_id) VALUES (?1, ?2)")
            .expect("episode file stmt");
        let mut progress_stmt = tx
            .prepare(
                "INSERT INTO play_states (
                    file_id, position_ms, duration_ms, watched,
                    last_played_at_epoch_sec, updated_at_epoch_sec
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            )
            .expect("progress stmt");
        let mut person_stmt = tx
            .prepare(
                "INSERT INTO people (name, name_search, tmdb_id, imdb_id)
                 VALUES (?1, ?2, ?3, NULL)",
            )
            .expect("person stmt");
        let mut credit_stmt = tx
            .prepare(
                "INSERT INTO credits (
                    media_type, media_id, person_id, role, department,
                    character_name, ordering
                 ) VALUES ('movie', ?1, ?2, 'cast', '', ?3, ?4)",
            )
            .expect("credit stmt");

        let mut person_ids = Vec::with_capacity(1_000);
        for p in 0..1_000_i64 {
            let name = format!("Performer {p:04}");
            person_stmt
                .execute(params![name, normalize_search(&name), 5_000_000 + p])
                .expect("person");
            person_ids.push(tx.last_insert_rowid());
        }

        let mut movie_file_ids = Vec::with_capacity(8_000);
        for i in 0..8_000_i64 {
            let title = if i == 420 {
                "Kestrel Odyssey 0420".to_string()
            } else if i == 421 {
                "落潮星球".to_string()
            } else {
                format!("Fictional Film {i:05}")
            };
            let original = if i % 10 == 0 {
                Some(format!("Original Film {i:05}"))
            } else {
                None
            };
            let year = 1980 + (i % 45);
            let rating = 5.0 + ((i % 50) as f64) / 10.0;
            let added = if (3_500..3_700).contains(&i) {
                now - 100 * day + i
            } else {
                now - 1_000 + i
            };
            let title_fields = crate::sort::sort_fields(&title);
            let original_fields = crate::sort::sort_fields(original.as_deref().unwrap_or(""));
            let sort_fields = crate::sort::sort_fields(&title);
            movie_stmt
                .execute(params![
                    title,
                    original,
                    title,
                    year,
                    "Film overview",
                    rating,
                    1_000_000 + i,
                    added,
                    title_search_text(&title),
                    original
                        .as_deref()
                        .map(title_search_text)
                        .unwrap_or_default(),
                    sort_fields.sort_key,
                    title_fields.pinyin_full,
                    title_fields.pinyin_initials,
                    original_fields.pinyin_full,
                    original_fields.pinyin_initials,
                ])
                .expect("insert movie");
            let movie_id = tx.last_insert_rowid();
            movie_genre_stmt
                .execute(params![movie_id, genre_pool[(i % 5) as usize]])
                .expect("movie genre");
            let source = if i % 2 == 0 { source1 } else { source2 };
            let (width, height, hdr) = match i % 3 {
                0 => (1280_i64, 720_i64, "sdr"),
                1 => (1920_i64, 1080_i64, "hdr10"),
                _ => (3840_i64, 1600_i64, "hlg"),
            };
            file_stmt
                .execute(params![
                    source,
                    format!("movie/{i}.mkv"),
                    "movie".to_string(),
                    1_000_000_000_i64,
                    1_700_000_000_i64,
                    format!("etag-{i}"),
                    600_000_i64,
                    width,
                    height,
                    hdr,
                    added,
                ])
                .expect("movie file");
            let file_id = tx.last_insert_rowid();
            movie_file_ids.push(file_id);
            movie_file_stmt
                .execute(params![file_id, movie_id, added])
                .expect("movie file link");
            let start_person = ((i * 5) % 1_000) as usize;
            for k in 0..5_usize {
                let person_id = person_ids[(start_person + k) % 1_000];
                credit_stmt
                    .execute(params![movie_id, person_id, format!("Role {k}"), k as i64])
                    .expect("credit");
            }
            if i < 2_000 {
                let (position, watched) = if i < 1_000 {
                    (120_000_i64, 0_i64)
                } else {
                    (600_000_i64, 1_i64)
                };
                let last = if i < 1_000 {
                    now - 50_000 + i
                } else {
                    now - 40_000 + i
                };
                progress_stmt
                    .execute(params![file_id, position, 600_000_i64, watched, last])
                    .expect("movie progress");
            }
        }
        // A 4000-file folder in source1 for folder browsing.
        let mut folder_file_ids = Vec::with_capacity(4_000);
        for k in 0..4_000_i64 {
            file_stmt
                .execute(params![
                    source1,
                    format!("folder/file_{k:04}.mkv"),
                    "folder".to_string(),
                    500_000_000_i64,
                    1_700_000_000_i64,
                    format!("folder-etag-{k}"),
                    600_000_i64,
                    1920_i64,
                    1080_i64,
                    "sdr",
                    now,
                ])
                .expect("folder file");
            folder_file_ids.push(tx.last_insert_rowid());
        }

        let mut flat_episode_file_ids: Vec<i64> = Vec::with_capacity(8_000);
        let mut show_ids: Vec<i64> = Vec::with_capacity(300);
        let mut episode_ids: Vec<i64> = Vec::with_capacity(8_000);
        for s in 0..300_i64 {
            let title = format!("Fictional Series {s:03}");
            let added = now - 500 + s;
            let show_fields = crate::sort::sort_fields(&title);
            show_stmt
                .execute(params![
                    title,
                    2000 + (s % 20),
                    6.5 + ((s % 20) as f64) / 10.0,
                    2_000_000 + s,
                    added,
                    title_search_text(&title),
                    show_fields.sort_key,
                    show_fields.pinyin_full,
                    show_fields.pinyin_initials,
                ])
                .expect("show");
            let show_id = tx.last_insert_rowid();
            show_ids.push(show_id);
            show_genre_stmt
                .execute(params![show_id, genre_pool[(s % 5) as usize]])
                .expect("show genre");
            let count = if s == 299 {
                1_000
            } else if s < 123 {
                24
            } else {
                23
            };
            let season_count = ((count + 23) / 24).max(3);
            let mut season_ids = Vec::with_capacity(season_count as usize);
            for season_number in 1..=season_count {
                season_stmt
                    .execute(params![
                        show_id,
                        season_number,
                        format!("Season {season_number}")
                    ])
                    .expect("season");
                season_ids.push(tx.last_insert_rowid());
            }
            for j in 0..count {
                let season_index = (j / 24) as usize;
                let season_number = season_index as i64 + 1;
                let episode_number = j % 24 + 1;
                episode_stmt
                    .execute(params![
                        show_id,
                        season_ids[season_index],
                        season_number,
                        episode_number,
                        format!("Episode {}", j + 1),
                        3_000_000 + s * 2_000 + j,
                        added,
                    ])
                    .expect("episode");
                let episode_id = tx.last_insert_rowid();
                episode_ids.push(episode_id);
                let source = if (s + j) % 2 == 0 { source1 } else { source2 };
                let height = if (s + j) % 3 == 0 { 1080_i64 } else { 720_i64 };
                file_stmt
                    .execute(params![
                        source,
                        format!("show/{s}/ep{j}.mkv"),
                        format!("show/{s}"),
                        500_000_000_i64,
                        1_700_000_000_i64,
                        format!("ep-etag-{s}-{j}"),
                        2_400_000_i64,
                        height * 16 / 9,
                        height,
                        if (s + j) % 2 == 0 { "sdr" } else { "hdr10" },
                        added,
                    ])
                    .expect("episode file");
                let file_id = tx.last_insert_rowid();
                flat_episode_file_ids.push(file_id);
                episode_file_stmt
                    .execute(params![file_id, episode_id])
                    .expect("episode file link");
            }
        }
        assert_eq!(flat_episode_file_ids.len(), 8_000);
        for s in 0..100_usize {
            for j in 0..10_usize {
                let file_id = flat_episode_file_ids[s * 1000 / 100 + j];
                let watched = if j % 2 == 0 { 0_i64 } else { 1_i64 };
                let position = if j % 2 == 0 {
                    120_000_i64
                } else {
                    2_400_000_i64
                };
                progress_stmt
                    .execute(params![
                        file_id,
                        position,
                        2_400_000_i64,
                        watched,
                        now - 30_000 + (s * 10 + j) as i64,
                    ])
                    .expect("episode progress");
            }
        }
        {
            let mut image_stmt = tx
                .prepare(
                    "INSERT INTO images (
                        owner_type, owner_id, kind, remote_url, local_path, width, height,
                        size_bytes, last_used_at_epoch_sec, user_generated, created_at_epoch_sec
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?9)",
                )
                .expect("image stmt");
            for movie_id in 1..=8_000_i64 {
                image_stmt
                    .execute(params![
                        "movie",
                        movie_id,
                        "poster",
                        format!("https://example.invalid/poster-{movie_id}.jpg"),
                        format!("cache/poster-{movie_id}.jpg"),
                        300_i64,
                        450_i64,
                        10_000_i64,
                        now,
                    ])
                    .expect("movie poster");
            }
            for show_id in &show_ids {
                image_stmt
                    .execute(params![
                        "show",
                        show_id,
                        "poster",
                        format!("https://example.invalid/show-poster-{show_id}.jpg"),
                        format!("cache/show-poster-{show_id}.jpg"),
                        300_i64,
                        450_i64,
                        8_000_i64,
                        now,
                    ])
                    .expect("show poster");
                image_stmt
                    .execute(params![
                        "show",
                        show_id,
                        "backdrop",
                        format!("https://example.invalid/show-backdrop-{show_id}.jpg"),
                        format!("cache/show-backdrop-{show_id}.jpg"),
                        1280_i64,
                        720_i64,
                        30_000_i64,
                        now,
                    ])
                    .expect("show backdrop");
            }
            for episode_id in &episode_ids {
                image_stmt
                    .execute(params![
                        "episode",
                        episode_id,
                        "still",
                        format!("https://example.invalid/still-{episode_id}.jpg"),
                        format!("cache/still-{episode_id}.jpg"),
                        1280_i64,
                        720_i64,
                        20_000_i64,
                        now,
                    ])
                    .expect("episode still");
            }
            for file_id in movie_file_ids.iter().take(2_000) {
                image_stmt
                    .execute(params![
                        "file",
                        file_id,
                        "pause_frame",
                        Option::<String>::None,
                        format!("cache/pause-{file_id}.jpg"),
                        640_i64,
                        360_i64,
                        12_000_i64,
                        now,
                    ])
                    .expect("movie pause");
            }
            for file_id in flat_episode_file_ids.iter().take(1_000) {
                image_stmt
                    .execute(params![
                        "file",
                        file_id,
                        "pause_frame",
                        Option::<String>::None,
                        format!("cache/pause-ep-{file_id}.jpg"),
                        640_i64,
                        360_i64,
                        12_000_i64,
                        now,
                    ])
                    .expect("episode pause");
            }
            let mut track_stmt = tx
                .prepare(
                    "INSERT INTO file_tracks (
                        file_id, kind, ordering, stream_index, language, title, codec, profile,
                        channels, is_default, is_forced, is_external, external_path
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 0, NULL)",
                )
                .expect("track stmt");
            let all_files: Vec<i64> = movie_file_ids
                .iter()
                .chain(folder_file_ids.iter())
                .chain(flat_episode_file_ids.iter())
                .copied()
                .collect();
            for (index, file_id) in all_files.iter().enumerate() {
                track_stmt
                    .execute(params![
                        *file_id,
                        "video",
                        0_i64,
                        0_i64,
                        Option::<String>::None,
                        Option::<String>::None,
                        "hevc",
                        "Main 10",
                        Option::<i64>::None,
                        1_i64,
                    ])
                    .expect("video track");
                track_stmt
                    .execute(params![
                        *file_id,
                        "audio",
                        1_i64,
                        1_i64,
                        "eng",
                        "Main Audio",
                        "eac3",
                        "Atmos",
                        6_i64,
                        1_i64,
                    ])
                    .expect("audio track");
                if index % 5 == 0 {
                    track_stmt
                        .execute(params![
                            *file_id,
                            "subtitle",
                            2_i64,
                            2_i64,
                            "eng",
                            "English",
                            "srt",
                            Option::<String>::None,
                            Option::<i64>::None,
                            0_i64,
                        ])
                        .expect("subtitle track");
                }
            }
        }
        drop((
            file_stmt,
            movie_stmt,
            movie_genre_stmt,
            movie_file_stmt,
            show_stmt,
            show_genre_stmt,
            season_stmt,
            episode_stmt,
            episode_file_stmt,
            progress_stmt,
            person_stmt,
            credit_stmt,
        ));
        tx.commit().expect("commit fixture");
    }

    let count = |sql: &str| -> i64 {
        db.read_conn()
            .expect("read")
            .query_row(sql, [], |row| row.get(0))
            .expect("count")
    };
    assert_eq!(count("SELECT COUNT(*) FROM files"), 20_000);
    assert_eq!(count("SELECT COUNT(*) FROM movies"), 8_000);
    assert_eq!(count("SELECT COUNT(*) FROM shows"), 300);
    assert_eq!(count("SELECT COUNT(*) FROM episodes"), 8_000);
    assert_eq!(count("SELECT COUNT(*) FROM play_states"), 3_000);
    let show_detail_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM episodes WHERE show_id = 300",
            [],
            |row| row.get(0),
        )
        .expect("long show episodes");
    assert_eq!(show_detail_count, 1_000);

    let limit_multiplier = if std::env::var_os("CI").is_some() {
        5.0
    } else {
        1.0
    };
    let mut timings: Vec<(String, f64, f64)> = Vec::new();
    let mut timed = |name: &str, limit: f64, f: &mut dyn FnMut()| {
        let start = Instant::now();
        f();
        let ms = start.elapsed().as_secs_f64() * 1_000.0;
        timings.push((name.to_string(), ms, limit * limit_multiplier));
    };

    let mut continue_items = 0usize;
    timed("continue_watching", 50.0, &mut || {
        continue_items = db.get_continue_watching(20).expect("continue").len();
    });
    let mut recent_items = 0usize;
    timed("recently_added", 50.0, &mut || {
        recent_items = db.get_recently_added(20).expect("recent").len();
    });
    let mut long_items = 0usize;
    timed("long_unwatched", 50.0, &mut || {
        long_items = db
            .get_long_unwatched_at(30, now, 20)
            .expect("long unwatched")
            .len();
    });
    timed("library_first_page", 50.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery::default())
            .expect("library page");
        assert_eq!(page.total, 8_300);
        assert_eq!(page.items.len(), 50);
    });

    for (mode_name, media_type) in [
        ("mixed", None),
        ("movies", Some(MediaType::Movie)),
        ("shows", Some(MediaType::Show)),
    ] {
        for (sort_name, sort) in [
            ("added", LibrarySort::AddedAt),
            ("title", LibrarySort::Title),
            ("year", LibrarySort::Year),
            ("rating", LibrarySort::Rating),
            ("last_played", LibrarySort::LastPlayed),
        ] {
            let mut query = LibraryQuery {
                filter: LibraryFilter {
                    media_type,
                    ..Default::default()
                },
                sort,
                direction: SortDirection::Desc,
                limit: 50,
                offset: 0,
            };
            timed(&format!("page_{mode_name}_{sort_name}"), 50.0, &mut || {
                let page = db.get_library_page(&query).expect("sorted page");
                assert_eq!(page.items.len(), 50);
            });
            if sort == LibrarySort::LastPlayed && media_type.is_none() {
                query.filter.watched = Some(false);
                timed("page_mixed_unwatched_last_played", 50.0, &mut || {
                    let page = db.get_library_page(&query).expect("unwatched page");
                    assert_eq!(page.items.len(), 50);
                });
                query.filter.watched = Some(true);
                timed("page_mixed_watched_last_played", 50.0, &mut || {
                    let page = db.get_library_page(&query).expect("watched page");
                    assert_eq!(page.items.len(), 50);
                });
            }
        }
    }

    let mut title_hits = 0usize;
    timed("search_title", 50.0, &mut || {
        let results = db.search("kestrel odyssey 0420", 20).expect("title search");
        title_hits = results.media.len();
        assert!(results.media.iter().any(|hit| hit.id == 421));
    });
    let mut actor_hits = 0usize;
    timed("search_actor", 50.0, &mut || {
        let results = db.search("Performer 0777", 20).expect("actor search");
        actor_hits = results.media.len();
        assert!(!results.media.is_empty());
        assert!(results
            .media
            .iter()
            .any(|hit| hit.matched_person.as_deref() == Some("Performer 0777")));
    });
    timed("search_pinyin", 50.0, &mut || {
        let results = db.search("luochao", 20).expect("pinyin search");
        assert!(results.media.iter().any(|hit| hit.title == "落潮星球"));
        let initials = db.search("lcxq", 20).expect("pinyin initials");
        assert!(initials.media.iter().any(|hit| hit.title == "落潮星球"));
    });
    timed("library_keyword", 50.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    keyword: Some("kestrel odyssey 0420".to_string()),
                    ..Default::default()
                },
                limit: 20,
                ..Default::default()
            })
            .expect("keyword library");
        assert_eq!(page.total, 1);
    });
    let mut facet_count = 0usize;
    timed("filters_facets", 100.0, &mut || {
        let facets = db.get_library_facets().expect("facets");
        facet_count = facets.genres.len() + facets.resolutions.len();
    });
    timed("folder_4000_files", 100.0, &mut || {
        let files = db
            .list_folder(source_id_by_name(db, "scale-a"), "folder")
            .expect("folder");
        assert_eq!(files.len(), 4_000);
    });
    let mut long_show_episodes = 0usize;
    timed("show_detail_1000_episodes", 100.0, &mut || {
        let long_show_id: u64 = db
            .read_conn()
            .expect("read")
            .query_row(
                "SELECT id FROM shows WHERE title = 'Fictional Series 299'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("long show id") as u64;
        let show = db
            .get_show_detail(long_show_id)
            .expect("show detail")
            .expect("show");
        long_show_episodes = show
            .seasons
            .iter()
            .map(|season| season.episodes.len())
            .sum();
    });
    assert_eq!(long_show_episodes, 1_000);

    // Extreme case: every file has a play state.
    {
        let mut conn = db.write_conn().expect("write");
        let tx = conn.transaction().expect("tx");
        tx.execute(
            "INSERT OR IGNORE INTO play_states (
                file_id, position_ms, duration_ms, watched,
                last_played_at_epoch_sec, updated_at_epoch_sec
             )
             SELECT id, 120000, 600000, 0, ?1 - id, ?1 - id FROM files",
            params![now],
        )
        .expect("play all files");
        tx.commit().expect("commit all played");
    }
    let all_played = count("SELECT COUNT(*) FROM play_states");
    assert_eq!(all_played, 20_000);
    timed("page_all_played_default", 150.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                limit: 50,
                ..Default::default()
            })
            .expect("all played default");
        assert_eq!(page.items.len(), 50);
    });
    timed("page_all_played_last_played", 150.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                sort: LibrarySort::LastPlayed,
                direction: SortDirection::Desc,
                limit: 50,
                ..Default::default()
            })
            .expect("all played lastplayed");
        assert_eq!(page.items.len(), 50);
    });
    timed("page_all_played_unwatched", 150.0, &mut || {
        let page = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    watched: Some(false),
                    ..Default::default()
                },
                sort: LibrarySort::LastPlayed,
                direction: SortDirection::Desc,
                limit: 50,
                ..Default::default()
            })
            .expect("all played unwatched");
        assert_eq!(page.items.len(), 50);
    });

    println!(
        "scale fixture: continue={continue_items} recent={recent_items} long={long_items} title_hits={title_hits} actor_hits={actor_hits} facets={facet_count} long_show_eps={long_show_episodes}"
    );
    for (name, ms, limit) in &timings {
        println!("scale timing {name}: {ms:.2} ms (limit {limit:.0} ms)");
    }
    assert!(continue_items > 0);
    assert_eq!(recent_items, 20);
    assert_eq!(long_items, 20);
    assert!(title_hits > 0 && actor_hits > 0);
    for (name, ms, limit) in &timings {
        assert!(
            *ms < *limit,
            "{name} took {ms:.2} ms, expected under {limit:.0} ms"
        );
    }
}

fn source_id_by_name(db: &VeloxDatabase, name: &str) -> u64 {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT id FROM sources WHERE name = ?1",
            params![name],
            |row| row.get::<_, i64>(0),
        )
        .expect("source id") as u64
}

#[test]
fn in_memory_database_works_with_read_and_write_connections() {
    let _serial = serial_test_guard();
    let db = VeloxDatabase::open(":memory:").expect("open memory");
    let source = create_source(&db, "memory-source");
    let (_, movie) = add_movie(&db, source.id, "memory.mkv", "Memory Movie", Some(7101));
    db.set_movie_progress(movie.id, 90_000, 600_000, 10)
        .expect("progress");
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        90_000
    );
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        1
    );
}

#[test]
fn source_crud_listing_and_reordering() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let first = db
        .create_source(&source_input("first", SourceKind::Local))
        .expect("first");
    let second = db
        .create_source(&source_input("second", SourceKind::Smb))
        .expect("second");
    let third = db
        .create_source(&source_input("third", SourceKind::Webdav))
        .expect("third");
    assert_eq!(
        db.list_sources()
            .expect("list")
            .iter()
            .map(|source| source.id)
            .collect::<Vec<_>>(),
        vec![first.id, second.id, third.id]
    );
    let updated_input = SourceInput {
        kind: SourceKind::Jellyfin,
        name: "second-renamed".to_string(),
        address: "https://media.example.invalid".to_string(),
        options: "tls=true".to_string(),
        credential_ref: Some("keychain:jellyfin-main".to_string()),
    };
    let updated = db.update_source(second.id, &updated_input).expect("update");
    assert_eq!(updated.kind, SourceKind::Jellyfin);
    assert_eq!(updated.name, "second-renamed");
    assert_eq!(updated.options, "tls=true");
    assert_eq!(
        updated.credential_ref.as_deref(),
        Some("keychain:jellyfin-main")
    );
    db.reorder_sources(&[third.id, first.id]).expect("reorder");
    assert_eq!(
        db.list_sources()
            .expect("list")
            .iter()
            .map(|source| source.id)
            .collect::<Vec<_>>(),
        vec![third.id, first.id, second.id]
    );
    assert!(db.delete_source(third.id).expect("delete"));
    assert!(db.get_source(third.id).expect("get deleted").is_none());
}

#[test]
fn multiple_versions_share_progress_and_survive_one_version_missing() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "version-a");
    let source_b = create_source(db, "version-b");
    let batch_a = scan_files(
        db,
        source_a.id,
        &[scanned(
            "version-a.mkv",
            file_meta_video(100, 1920, 1080, HdrFormat::Sdr),
        )],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch_a.new_file_ids[0]],
            &movie_scrape("Two Versions", Some(7301)),
        )
        .expect("movie a");
    let batch_b = scan_files(
        db,
        source_b.id,
        &[scanned(
            "version-b.mkv",
            file_meta_video(200, 3840, 2160, HdrFormat::Hdr10),
        )],
    );
    let same = db
        .test_write_movie_scrape(
            &[batch_b.new_file_ids[0]],
            &movie_scrape("Two Versions", Some(7301)),
        )
        .expect("movie b");
    assert_eq!(same.id, movie.id);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 2);
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.source_id == source_a.id));
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.source_id == source_b.id));

    db.set_movie_progress(movie.id, 240_000, 600_000, 50)
        .expect("progress");
    let session = db.begin_scan(source_a.id).expect("scan a empty");
    db.finish_scan(session.id, true, &[]).expect("finish a");
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie still present");
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions.iter().all(|version| version.available));
    assert_eq!(detail.progress.expect("progress kept").position_ms, 240_000);
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 1);
}

#[test]
fn scrape_with_external_id_reuses_auto_linked_movie() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a1-source");
    let batch = scan_files(db, source.id, &[scanned("cut.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let offline = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Offline Cut", None))
        .expect("offline scrape");
    assert_eq!(offline.match_status, MatchStatus::Unmatched);
    db.set_movie_progress(offline.id, 150_000, 600_000, 10)
        .expect("offline progress");
    let online = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Online Matched", Some(9001)))
        .expect("online scrape");
    assert_eq!(online.id, offline.id);
    assert_eq!(online.title, "Online Matched");
    assert_eq!(online.tmdb_id, Some(9001));
    assert_eq!(online.match_status, MatchStatus::Auto);
    assert_eq!(
        db.get_movie_progress(offline.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        150_000
    );

    let show_offline = db
        .test_write_show_scrape(&show_scrape("Fictional Series", None))
        .expect("offline show");
    let show_online = db
        .test_write_show_scrape(&show_scrape("Fictional Series", Some(9100)))
        .expect("online show");
    assert_eq!(show_online.id, show_offline.id);
    assert_eq!(show_online.tmdb_id, Some(9100));
}

#[test]
fn progress_follows_file_between_movies_and_episodes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a2-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("x.mkv", file_meta(100)),
            scanned("y.mkv", file_meta(200)),
            scanned("z.mkv", file_meta(300)),
            scanned("auto.mkv", file_meta(400)),
            scanned("move.mkv", file_meta(500)),
        ],
    );
    let file_x = batch.new_file_ids[0];
    let file_y = batch.new_file_ids[1];
    let file_z = batch.new_file_ids[2];
    let file_auto = batch.new_file_ids[3];
    let file_move = batch.new_file_ids[4];

    let mut scrape_x = movie_scrape("Movie X", Some(9201));
    scrape_x.people = vec![CreditInput {
        name: "Wren Calder".to_string(),
        tmdb_id: Some(7001),
        role: "cast".to_string(),
        department: None,
        character: None,
        order: 1,
    }];
    scrape_x.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/x-poster".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 100,
        last_used_at_epoch_sec: None,
    }];
    let movie_x = db.test_write_movie_scrape(&[file_x], &scrape_x).expect("x");
    let movie_y = db
        .test_write_movie_scrape(&[file_y], &movie_scrape("Movie Y", Some(9202)))
        .expect("y");
    db.set_movie_progress(movie_x.id, 120_000, 600_000, 100)
        .expect("x progress");
    db.mark_movie_watched(movie_x.id, true).expect("x watched");
    db.set_movie_progress(movie_y.id, 240_000, 600_000, 200)
        .expect("y progress later");

    db.manual_match_movie(file_x, movie_y.id)
        .expect("move file x to y");
    assert!(db.get_movie(movie_x.id).expect("get old").is_none());
    let merged = db
        .get_movie_progress(movie_y.id)
        .expect("progress")
        .expect("row");
    assert_eq!(merged.position_ms, 240_000);
    assert!(merged.watched);
    assert_eq!(
        db.list_images(MediaRef::Movie(movie_x.id))
            .expect("images")
            .len(),
        0
    );
    let old_credits: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM credits WHERE media_type = 'movie' AND media_id = ?1",
            params![movie_x.id as i64],
            |row| row.get(0),
        )
        .expect("credits");
    assert_eq!(old_credits, 0);

    // Automatic re-identification with a conflicting external id moves the link too.
    let auto_movie = db
        .test_write_movie_scrape(&[file_auto], &movie_scrape("Auto Movie", Some(9206)))
        .expect("auto movie");
    db.set_movie_progress(auto_movie.id, 240_000, 600_000, 250)
        .expect("auto progress");
    let mut conflict = movie_scrape("Different Identity", Some(9203));
    conflict.runtime_ms = Some(500_000);
    let new_movie = db
        .test_write_movie_scrape(&[file_auto], &conflict)
        .expect("conflict scrape");
    assert_ne!(new_movie.id, auto_movie.id);
    assert!(db
        .get_movie(auto_movie.id)
        .expect("old auto gone")
        .is_none());
    let new_progress = db
        .get_movie_progress(new_movie.id)
        .expect("progress")
        .expect("row")
        .position_ms;
    assert_eq!(new_progress, 240_000);
    // Movie Y still has file_y, so it is not deleted.
    assert!(db.get_movie(movie_y.id).expect("y remains").is_some());

    // When the destination has no progress, the old progress is used directly.
    let movie_move = db
        .test_write_movie_scrape(&[file_move], &movie_scrape("Movie Move", Some(9204)))
        .expect("move source");
    db.set_movie_progress(movie_move.id, 180_000, 600_000, 300)
        .expect("move progress");
    let target = db
        .test_write_movie_scrape(&[], &movie_scrape("Target No Progress", Some(9205)))
        .expect("target");
    db.manual_match_movie(file_move, target.id)
        .expect("move file");
    assert!(db.get_movie(movie_move.id).expect("old gone").is_none());
    assert_eq!(
        db.get_movie_progress(target.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        180_000
    );

    // Episodes follow the same rule.
    let show = db
        .test_write_show_scrape(&show_scrape("A2 Show", Some(9300)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[file_z]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[]);
    db.set_episode_progress(ep1.id, 90_000, 2_400_000, 400)
        .expect("ep1 progress");
    db.manual_match_episode(file_z, ep2.id)
        .expect("move episode file");
    assert!(db.get_episode(ep1.id).expect("old ep").is_none());
    assert_eq!(
        db.get_episode_progress(ep2.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        90_000
    );
}

#[test]
fn scrape_without_external_ids_keeps_existing_metadata() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie.mkv", file_meta(100)),
            scanned("ep.mkv", file_meta(100)),
        ],
    );
    let mut full = movie_scrape("Matched Title", Some(9401));
    full.overview = Some("Original overview".to_string());
    full.rating = Some(8.4);
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &full)
        .expect("full scrape");
    let mut bare = movie_scrape("Filename Guess", None);
    bare.overview = None;
    bare.rating = None;
    let after = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &bare)
        .expect("bare scrape");
    assert_eq!(after.id, movie.id);
    assert_eq!(after.title, "Matched Title");
    assert_eq!(after.tmdb_id, Some(9401));
    assert_eq!(after.overview.as_deref(), Some("Original overview"));
    assert_eq!(after.rating, Some(8.4));
    assert_eq!(after.match_status, MatchStatus::Auto);

    let mut show_full = show_scrape("Matched Show", Some(9402));
    show_full.overview = Some("Show overview".to_string());
    let show = db.test_write_show_scrape(&show_full).expect("show full");
    let mut show_bare = show_scrape("Matched Show", None);
    show_bare.overview = None;
    show_bare.rating = None;
    let show_after = db.test_write_show_scrape(&show_bare).expect("show bare");
    assert_eq!(show_after.id, show.id);
    assert_eq!(show_after.tmdb_id, Some(9402));
    assert_eq!(show_after.overview.as_deref(), Some("Show overview"));

    let season = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: Some("Arrival".to_string()),
                overview: Some("Season overview".to_string()),
                images: Vec::new(),
            },
        )
        .expect("season");
    let season_after = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: None,
                overview: Some("   ".to_string()),
                images: Vec::new(),
            },
        )
        .expect("season empty");
    assert_eq!(season_after.id, season.id);
    assert_eq!(season_after.title.as_deref(), Some("Arrival"));
    assert_eq!(season_after.overview.as_deref(), Some("Season overview"));

    let mut ep_full = episode_scrape(1, "Full Episode", Some(9403));
    ep_full.overview = Some("Episode overview".to_string());
    ep_full.rating = Some(9.0);
    let ep = test_write_episode_scrape(db, show.id, 1, &ep_full, &[batch.new_file_ids[1]])
        .expect("ep full");
    let mut ep_bare = episode_scrape(1, "Bare Episode", None);
    ep_bare.overview = None;
    ep_bare.rating = None;
    let ep_after = test_write_episode_scrape(db, show.id, 1, &ep_bare, &[batch.new_file_ids[1]])
        .expect("ep bare");
    assert_eq!(ep_after.id, ep.id);
    assert_eq!(ep_after.title, "Full Episode");
    assert_eq!(ep_after.tmdb_id, Some(9403));
    assert_eq!(ep_after.overview.as_deref(), Some("Episode overview"));
    assert_eq!(ep_after.rating, Some(9.0));
    assert_eq!(ep_after.match_status, MatchStatus::Auto);
}

#[test]
fn manual_match_allows_matching_id_updates_and_rejects_other_ids() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a4-source");
    let batch = scan_files(db, source.id, &[scanned("manual.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let movie = db
        .write_movie_match(
            &[file_id],
            &movie_scrape("Original", Some(9501)),
            MatchOrigin::Manual,
        )
        .expect("movie")
        .item
        .expect("movie item");
    assert_eq!(movie.match_status, MatchStatus::Manual);
    let mut updated = movie_scrape("Localized Title", Some(9501));
    updated.overview = Some("Localized overview".to_string());
    updated.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/new-poster".to_string()),
        local_path: None,
        width: Some(300),
        height: Some(450),
        size_bytes: 100,
        last_used_at_epoch_sec: None,
    }];
    let same_id = db
        .write_movie_match(&[file_id], &updated, MatchOrigin::Auto)
        .expect("same id update")
        .item
        .expect("refreshed");
    assert_eq!(same_id.id, movie.id);
    assert_eq!(same_id.title, "Localized Title");
    assert_eq!(same_id.overview.as_deref(), Some("Localized overview"));
    assert_eq!(same_id.match_status, MatchStatus::Manual);
    assert_eq!(
        db.list_images(MediaRef::Movie(movie.id))
            .expect("images")
            .len(),
        1
    );
    let mut no_id = movie_scrape("No Id Attempt", None);
    no_id.overview = Some("Should not apply".to_string());
    let rejected_no_id = db
        .write_movie_match(&[file_id], &no_id, MatchOrigin::Auto)
        .expect("no id rejected");
    assert!(rejected_no_id.item.is_none());
    assert_eq!(rejected_no_id.skipped, vec![file_id]);
    let stored = db.get_movie(movie.id).expect("movie").expect("row");
    assert_eq!(stored.title, "Localized Title");
    let different = movie_scrape("Different Id", Some(9999));
    let rejected_diff = db
        .write_movie_match(&[file_id], &different, MatchOrigin::Auto)
        .expect("different id skipped");
    assert!(rejected_diff.item.is_none());
    let stored = db.get_movie(movie.id).expect("movie").expect("row");
    assert_eq!(stored.title, "Localized Title");
}

#[test]
fn registered_file_progress_and_continue_watching() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a5-source");
    let registered_id = db
        .register_file(source.id, "home-video.mkv")
        .expect("register");
    let other = scan_files(db, source.id, &[scanned("other.mkv", file_meta(100))]);
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![registered_id as i64],
            |row| row.get(0),
        )
        .expect("missing row");
    assert!(missing.is_none());

    db.set_file_progress(registered_id, 120_000, 600_000, 10)
        .expect("file progress");
    assert_eq!(
        db.get_file_progress(registered_id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .any(|item| item.file.as_ref().map(|file| file.id) == Some(registered_id)));
    db.mark_file_watched(registered_id, true)
        .expect("file watched");
    assert!(
        db.get_file_progress(registered_id)
            .expect("progress")
            .expect("row")
            .watched
    );
    db.mark_file_watched(registered_id, false)
        .expect("file unwatched");

    // Once seen in a scan and matched, file progress moves to the movie.
    let seen = scan_files(
        db,
        source.id,
        &[
            scanned("home-video.mkv", file_meta(500)),
            scanned("other.mkv", file_meta(100)),
        ],
    );
    assert_eq!(seen.new_file_ids, vec![registered_id]);
    assert!(seen.changed_file_ids.is_empty());
    db.set_file_progress(registered_id, 150_000, 600_000, 20)
        .expect("progress again");
    let movie = db
        .test_write_movie_scrape(&[registered_id], &movie_scrape("Home Video", Some(9601)))
        .expect("match");
    assert_eq!(
        db.get_file_progress(registered_id)
            .expect("file")
            .expect("state kept")
            .position_ms,
        150_000
    );
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("movie progress")
            .expect("row")
            .position_ms,
        150_000
    );
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .any(|item| item.movie.as_ref().map(|m| m.id) == Some(movie.id)));
    assert!(items.iter().all(|item| item.file.is_none()));

    // After being seen once, the registered file can be marked missing.
    let second_source = create_source(db, "a5-source-2");
    let file_id = db
        .register_file(second_source.id, "later.mkv")
        .expect("reg 2");
    db.set_file_progress(file_id, 90_000, 600_000, 30)
        .expect("p2");
    let s1 = db.begin_scan(second_source.id).expect("begin 1");
    db.write_scan_batch(s1.id, &[scanned("other.mkv", file_meta(100))])
        .expect("batch 1");
    db.finish_scan(s1.id, false, &[]).expect("finish 1");
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("row 2");
    assert!(missing.is_none());
    let s2 = db.begin_scan(second_source.id).expect("begin 2");
    db.write_scan_batch(
        s2.id,
        &[
            scanned("later.mkv", file_meta(100)),
            scanned("other.mkv", file_meta(100)),
        ],
    )
    .expect("batch 2");
    db.finish_scan(s2.id, false, &[]).expect("finish 2");
    let s3 = db.begin_scan(second_source.id).expect("begin 3");
    db.write_scan_batch(s3.id, &[scanned("other.mkv", file_meta(100))])
        .expect("batch 3");
    db.finish_scan(s3.id, false, &[]).expect("finish 3");
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("row 3");
    assert!(missing.is_some());
    let _ = other;
    let _ = db;
}

#[test]
fn begin_scan_interrupts_previous_and_closed_scans_reject_writes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a6-source");
    let scan1 = db.begin_scan(source.id).expect("scan1");
    db.write_scan_batch(scan1.id, &[scanned("one.mkv", file_meta(100))])
        .expect("scan1 batch");
    let scan2 = db.begin_scan(source.id).expect("scan2");
    let scan1_status: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT status FROM scans WHERE id = ?1",
            params![scan1.id as i64],
            |row| row.get(0),
        )
        .expect("status");
    assert_eq!(scan1_status, "interrupted");
    assert!(matches!(
        db.write_scan_batch(scan1.id, &[]),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.finish_scan(scan1.id, false, &[]),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.abort_scan(scan1.id),
        Err(StorageError::InvalidState(_))
    ));
    db.write_scan_batch(scan2.id, &[scanned("two.mkv", file_meta(100))])
        .expect("scan2 batch");
    db.finish_scan(scan2.id, false, &[]).expect("scan2 finish");
}

#[test]
fn empty_completed_scan_requires_allow_empty() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "a7-source");
    let (_, movie) = add_movie(db, source.id, "kept.mkv", "Kept Movie", Some(9701));
    let empty = db.begin_scan(source.id).expect("empty scan");
    let finish = db
        .finish_scan(empty.id, false, &[])
        .expect("finish protected");
    assert!(finish.empty_scan_skipped);
    assert_eq!(finish.files_marked_missing, 0);
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 1);
    assert!(db.get_movie(movie.id).expect("movie").is_some());

    let allowed = db.begin_scan(source.id).expect("allowed scan");
    let finish = db
        .finish_scan(allowed.id, true, &[])
        .expect("finish allowed");
    assert!(!finish.empty_scan_skipped);
    assert_eq!(finish.files_marked_missing, 1);
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    assert_eq!(page.total, 0);
    assert!(db.get_movie(movie.id).expect("movie").is_some());
}

#[test]
fn scan_compares_only_basic_fields_and_keeps_probe_state_separate() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b1-source");
    let session = db.begin_scan(source.id).expect("begin");
    let batch = db
        .write_scan_batch(
            session.id,
            &[ScannedFile {
                locator: "b1.mkv".to_string(),
                size_bytes: 100,
                modified_at_epoch_sec: Some(10),
                etag: Some("e1".to_string()),
            }],
        )
        .expect("new file");
    let file_id = batch.new_file_ids[0];
    assert_eq!(db.list_unprobed_files(10).expect("unprobed").len(), 1);
    let probe = probe_meta(3840, 2160, HdrFormat::Hdr10);
    db.write_file_probe(file_id, &probe).expect("write probe");
    assert!(db.list_unprobed_files(10).expect("probed").is_empty());
    let movie = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Probed Movie", Some(11001)))
        .expect("movie");
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    let meta = &detail.versions[0].file.metadata;
    assert_eq!(meta.duration_ms, Some(600_000));
    assert_eq!(meta.width, Some(3840));
    assert_eq!(meta.height, Some(2160));
    assert_eq!(meta.hdr_format, Some(HdrFormat::Hdr10));

    let unchanged = db
        .write_scan_batch(
            session.id,
            &[ScannedFile {
                locator: "b1.mkv".to_string(),
                size_bytes: 100,
                modified_at_epoch_sec: Some(10),
                etag: Some("e1".to_string()),
            }],
        )
        .expect("unchanged batch");
    assert_eq!(unchanged.unchanged_file_ids, vec![file_id]);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions[0].file.metadata.height, Some(2160));
    assert!(db.list_unprobed_files(10).expect("still empty").is_empty());

    let changed = db
        .write_scan_batch(
            session.id,
            &[ScannedFile {
                locator: "b1.mkv".to_string(),
                size_bytes: 200,
                modified_at_epoch_sec: Some(20),
                etag: Some("e2".to_string()),
            }],
        )
        .expect("changed batch");
    assert_eq!(changed.changed_file_ids, vec![file_id]);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    let meta = &detail.versions[0].file.metadata;
    assert_eq!(meta.duration_ms, None);
    assert_eq!(meta.width, None);
    assert_eq!(meta.height, None);
    assert_eq!(meta.hdr_format, None);
    assert_eq!(db.list_unprobed_files(10).expect("unprobed again").len(), 1);
    db.finish_scan(session.id, false, &[]).expect("finish");
}

#[test]
fn unknown_probe_values_are_not_filtered_or_counted_as_sd_or_sdr() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b1-unknown");
    let batch = scan_files(db, source.id, &[scanned("unknown.mkv", file_meta(100))]);
    let _movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Unknown Media", Some(11101)),
        )
        .expect("movie");
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                hdr_format: Some(HdrFormat::Sdr),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("sdr filter");
    assert_eq!(page.total, 0);
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                resolution: Some(ResolutionBucket::Sd),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("sd filter");
    assert_eq!(page.total, 0);
    let facets = db.get_library_facets().expect("facets");
    assert!(facets.hdr_formats.iter().all(|facet| facet.value != "sdr"));
    assert!(facets.resolutions.iter().all(|facet| facet.value != "sd"));

    db.write_file_probe(batch.new_file_ids[0], &probe_meta(640, 480, HdrFormat::Sdr))
        .expect("probe sd");
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                hdr_format: Some(HdrFormat::Sdr),
                resolution: Some(ResolutionBucket::Sd),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("sd sdr filter");
    assert_eq!(page.total, 1);
    let facets = db.get_library_facets().expect("facets after probe");
    assert!(facets
        .hdr_formats
        .iter()
        .any(|facet| facet.value == "sdr" && facet.count == 1));
    assert!(facets
        .resolutions
        .iter()
        .any(|facet| facet.value == "sd" && facet.count == 1));
}

#[test]
fn scan_history_is_bounded_and_seen_rows_are_removed() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b2-source");
    for index in 0..25 {
        let session = db.begin_scan(source.id).expect("begin");
        db.write_scan_batch(
            session.id,
            &[scanned(&format!("f{index}.mkv"), file_meta(100))],
        )
        .expect("batch");
        db.finish_scan(session.id, false, &[]).expect("finish");
    }
    let conn = db.read_conn().expect("read");
    let scans: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM scans WHERE source_id = ?1",
            params![source.id as i64],
            |row| row.get(0),
        )
        .expect("scan count");
    assert_eq!(scans, 20);
    let remaining_seen: i64 = conn
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen count");
    assert_eq!(remaining_seen, 0);
    drop(conn);

    let session = db.begin_scan(source.id).expect("abort begin");
    db.write_scan_batch(session.id, &[scanned("abort.mkv", file_meta(100))])
        .expect("abort batch");
    let before: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen before");
    assert_eq!(before, 1);
    db.abort_scan(session.id).expect("abort");
    let after: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen after");
    assert_eq!(after, 0);

    let session = db.begin_scan(source.id).expect("fail begin");
    db.write_scan_batch(session.id, &[scanned("fail.mkv", file_meta(100))])
        .expect("fail batch");
    db.fail_scan(session.id, "fictional failure").expect("fail");
    let after_fail: i64 = db
        .read_conn()
        .expect("read")
        .query_row("SELECT COUNT(*) FROM scan_seen_files", [], |row| row.get(0))
        .expect("seen after fail");
    assert_eq!(after_fail, 0);
}

#[test]
fn cancel_scan_keeps_source_available_while_disconnect_marks_unavailable() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "b3-source");
    let scan = db.begin_scan(source.id).expect("begin");
    db.write_scan_batch(scan.id, &[scanned("cancel.mkv", file_meta(100))])
        .expect("batch");
    let finish = db.cancel_scan(scan.id).expect("cancel");
    assert_eq!(finish.status, ScanStatus::Interrupted);
    assert!(
        db.get_source(source.id)
            .expect("source")
            .expect("exists")
            .available
    );

    let scan = db.begin_scan(source.id).expect("begin abort");
    db.write_scan_batch(scan.id, &[scanned("abort.mkv", file_meta(100))])
        .expect("batch abort");
    db.abort_scan(scan.id).expect("abort");
    assert!(
        !db.get_source(source.id)
            .expect("source")
            .expect("exists")
            .available
    );

    db.set_source_available(source.id, true)
        .expect("set available");
    let scan = db.begin_scan(source.id).expect("begin fail");
    db.fail_scan(scan.id, "network error").expect("fail");
    assert!(
        !db.get_source(source.id)
            .expect("source")
            .expect("exists")
            .available
    );
}

#[test]
fn progress_separates_updated_time_from_last_played_time() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c1-source");
    let (file_id, movie) = add_movie(db, source.id, "c1.mkv", "Timeline Movie", Some(12001));
    db.set_movie_progress(movie.id, 100_000, 600_000, 100)
        .expect("play progress");
    let (updated, last_played): (i64, Option<i64>) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT updated_at_epoch_sec, last_played_at_epoch_sec
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert_eq!(updated, 100);
    assert_eq!(last_played, Some(100));

    db.mark_movie_watched(movie.id, true).expect("mark watched");
    let (updated, last_played, position, watched): (i64, Option<i64>, i64, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT updated_at_epoch_sec, last_played_at_epoch_sec, position_ms, watched
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("row");
    assert_eq!(last_played, Some(100));
    assert_eq!(position, 0);
    assert_eq!(watched, 1);
    assert!(updated > 100);

    db.set_movie_progress(movie.id, 120_000, 600_000, 200)
        .expect("replay");
    let (updated, last_played): (i64, Option<i64>) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT updated_at_epoch_sec, last_played_at_epoch_sec
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert_eq!(updated, 200);
    assert_eq!(last_played, Some(200));
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );

    db.mark_movie_watched(movie.id, false).expect("unwatch");
    assert!(db.get_movie_progress(movie.id).expect("progress").is_none());
    let state_count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("state count");
    assert_eq!(state_count, 0);

    db.mark_movie_watched(movie.id, true)
        .expect("mark watched again");
    let (last_played, position): (Option<i64>, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT last_played_at_epoch_sec, position_ms
             FROM play_states WHERE file_id = ?1",
            params![file_id as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("row");
    assert!(last_played.is_none());
    assert_eq!(position, 0);
}

#[test]
fn movie_and_file_continue_watching_include_rewatches() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c2-source");
    let (_, movie) = add_movie(db, source.id, "c2.mkv", "Rewatch Movie", Some(12101));
    db.set_movie_progress(movie.id, 560_000, 600_000, 100)
        .expect("finish movie");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );
    db.set_movie_progress(movie.id, 120_000, 600_000, 200)
        .expect("rewatch movie");
    assert!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .watched
    );
    let file_id = db.register_file(source.id, "c2-file.mkv").expect("file");
    db.set_file_progress(file_id, 560_000, 600_000, 100)
        .expect("finish file");
    db.set_file_progress(file_id, 120_000, 600_000, 200)
        .expect("rewatch file");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .any(|item| item.movie.as_ref().map(|m| m.id) == Some(movie.id)));
    assert!(items
        .iter()
        .any(|item| item.file.as_ref().map(|f| f.id) == Some(file_id)));
}

#[test]
fn show_continue_uses_latest_eligible_action_and_rewatch_fallback() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("c3e1.mkv", file_meta(100)),
            scanned("c3e2.mkv", file_meta(100)),
            scanned("c3e3.mkv", file_meta(100)),
            scanned("c3b1.mkv", file_meta(100)),
            scanned("c3b2.mkv", file_meta(100)),
            scanned("c3b3.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("C3 Show", Some(12200)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[0]]);
    let e2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[1]]);
    let e3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[2]]);
    db.set_episode_progress(e1.id, 2_280_000, 2_400_000, 100)
        .expect("e1 watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e2.id);

    db.set_episode_progress(e2.id, 10_000, 2_400_000, 300)
        .expect("e2 just opened");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item stays");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e2.id);

    db.set_episode_progress(e3.id, 120_000, 2_400_000, 200)
        .expect("e3 in progress");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item e3");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e3.id);

    db.set_episode_progress(e1.id, 120_000, 2_400_000, 400)
        .expect("e1 rewatch progress");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item e1 rewatch");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e1.id);

    let show_b = db
        .test_write_show_scrape(&show_scrape("C3 Rewatch", Some(12201)))
        .expect("show b");
    let b1 = add_episode(db, show_b.id, 1, 1, "B One", &[batch.new_file_ids[3]]);
    let b2 = add_episode(db, show_b.id, 1, 2, "B Two", &[batch.new_file_ids[4]]);
    let b3 = add_episode(db, show_b.id, 1, 3, "B Three", &[batch.new_file_ids[5]]);
    db.set_episode_progress(b1.id, 2_280_000, 2_400_000, 10)
        .expect("b1 watched");
    db.set_episode_progress(b2.id, 2_280_000, 2_400_000, 20)
        .expect("b2 watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show_b.id))
        .expect("b3 next");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, b3.id);
    assert_eq!(show_item.position_ms, 0);

    db.set_episode_progress(b3.id, 2_280_000, 2_400_000, 30)
        .expect("b3 watched");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.show.as_ref().map(|s| s.id) != Some(show_b.id)));

    db.mark_episode_watched(b3.id, true)
        .expect("mark last regular");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.show.as_ref().map(|s| s.id) != Some(show_b.id)));
}

#[test]
fn next_episode_skips_missing_files_but_keeps_unavailable_sources() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "c4-a");
    let source_b = create_source(db, "c4-b");
    let batch_a = scan_files(db, source_a.id, &[scanned("c4e1.mkv", file_meta(100))]);
    let batch_b = scan_files(db, source_b.id, &[scanned("c4e3.mkv", file_meta(100))]);
    let show = db
        .test_write_show_scrape(&show_scrape("C4 Show", Some(12300)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch_a.new_file_ids[0]]);
    let _e2 = add_episode(db, show.id, 1, 2, "Two No File", &[]);
    let e3 = add_episode(db, show.id, 1, 3, "Three", &[batch_b.new_file_ids[0]]);
    let abort_scan = db.begin_scan(source_b.id).expect("abort begin");
    db.abort_scan(abort_scan.id).expect("abort source b");

    let adjacent = db
        .get_adjacent_episodes(e1.id, None)
        .expect("adjacent")
        .expect("exists");
    assert!(adjacent.previous.is_none());
    assert_eq!(adjacent.next.expect("next").id, e3.id);
    assert_eq!(adjacent.next_available, Some(false));
    let back = db
        .get_adjacent_episodes(e3.id, None)
        .expect("adjacent back")
        .expect("exists");
    assert_eq!(back.previous.expect("prev").id, e1.id);
    assert_eq!(back.previous_available, Some(true));

    db.set_episode_progress(e1.id, 2_280_000, 2_400_000, 100)
        .expect("e1 watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show continue");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, e3.id);
    assert!(!show_item.available);
}

#[test]
fn specials_and_regular_episodes_walk_separately() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c5-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("s0e1.mkv", file_meta(100)),
            scanned("s0e2.mkv", file_meta(100)),
            scanned("s1e1.mkv", file_meta(100)),
            scanned("s1e2.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("C5 Show", Some(12400)))
        .expect("show");
    let s0e1 = add_episode(db, show.id, 0, 1, "Special One", &[batch.new_file_ids[0]]);
    let s0e2 = add_episode(db, show.id, 0, 2, "Special Two", &[batch.new_file_ids[1]]);
    let s1e1 = add_episode(db, show.id, 1, 1, "Regular One", &[batch.new_file_ids[2]]);
    let s1e2 = add_episode(db, show.id, 1, 2, "Regular Two", &[batch.new_file_ids[3]]);

    let special_adj = db
        .get_adjacent_episodes(s0e1.id, None)
        .expect("special adj")
        .expect("exists");
    assert!(special_adj.previous.is_none());
    assert_eq!(special_adj.next.expect("next").id, s0e2.id);
    let regular_adj = db
        .get_adjacent_episodes(s1e1.id, None)
        .expect("regular adj")
        .expect("exists");
    assert!(regular_adj.previous.is_none());
    assert_eq!(regular_adj.next.expect("next").id, s1e2.id);

    db.set_episode_progress(s0e1.id, 2_280_000, 2_400_000, 100)
        .expect("special watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("special continue");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, s0e2.id);

    db.set_episode_progress(s1e1.id, 2_280_000, 2_400_000, 200)
        .expect("regular watched");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("regular continue");
    assert_eq!(show_item.episode.as_ref().expect("ep").id, s1e2.id);

    db.set_episode_progress(s1e2.id, 2_280_000, 2_400_000, 300)
        .expect("regular last watched");
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.show.as_ref().map(|s| s.id) != Some(show.id)));

    // Specials do not affect whole-show watched while regular episodes exist.
    db.mark_episode_watched(s1e1.id, false)
        .expect("unwatch regular");
    db.mark_episode_watched(s1e2.id, false)
        .expect("unwatch regular 2");
    db.mark_episode_watched(s0e1.id, true)
        .expect("watch special");
    db.mark_episode_watched(s0e2.id, true)
        .expect("watch special 2");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);
    db.mark_episode_watched(s1e1.id, true)
        .expect("watch regular");
    db.mark_episode_watched(s1e2.id, true)
        .expect("watch regular 2");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    let special_only = db
        .test_write_show_scrape(&show_scrape("Special Only", Some(12401)))
        .expect("special only show");
    let only_batch = scan_files(
        db,
        source.id,
        &[scanned("only-special.mkv", file_meta(100))],
    );
    let only_ep = add_episode(
        db,
        special_only.id,
        0,
        1,
        "Only Special",
        &[only_batch.new_file_ids[0]],
    );
    db.mark_episode_watched(only_ep.id, true)
        .expect("watch only special");
    let watched = show_watched(db, special_only.id);
    assert_eq!(watched, 1);
}

#[test]
fn show_watched_counts_only_episodes_with_files_and_refreshes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "c6-a");
    let source_b = create_source(db, "c6-b");
    let batch = scan_files(db, source_a.id, &[scanned("c6e1.mkv", file_meta(100))]);
    let show = db
        .test_write_show_scrape(&show_scrape("C6 Show", Some(12500)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[0]]);
    let e2 = add_episode(db, show.id, 1, 2, "Two", &[]);
    db.set_episode_progress(e1.id, 2_280_000, 2_400_000, 100)
        .expect("e1 watched");
    assert!(db.get_show(show.id).expect("show").expect("row").id == show.id);
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    // Adding a file to episode two makes the show unwatched until it is watched.
    let batch_b = scan_files(db, source_b.id, &[scanned("c6e2.mkv", file_meta(100))]);
    let _ = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(2, "Two", Some(12502)),
        &[batch_b.new_file_ids[0]],
    )
    .expect("link e2");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    db.mark_episode_watched(e2.id, true).expect("e2 watched");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    db.mark_episode_watched(e2.id, false).expect("e2 unwatched");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    // Removing the source with episode two removes it from the count.
    db.remove_source(source_b.id).expect("remove");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    db.create_source(&source_input("c6-b", SourceKind::Local))
        .expect("restore");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    // Missing the episode-two file also removes it from the count.
    let scan = db.begin_scan(source_b.id).expect("scan b");
    db.finish_scan(scan.id, true, &[]).expect("empty scan");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);

    // Restoring the file brings the unwatched episode back.
    let scan = db.begin_scan(source_b.id).expect("scan restore");
    db.write_scan_batch(scan.id, &[scanned("c6e2.mkv", file_meta(100))])
        .expect("restore batch");
    db.finish_scan(scan.id, false, &[]).expect("restore finish");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 0);

    // Deleting the source with episode two removes it from the count too.
    db.delete_source(source_b.id).expect("delete source b");
    let watched = show_watched(db, show.id);
    assert_eq!(watched, 1);
}

#[test]
fn recently_added_uses_latest_episode_file_time_and_stays_stable() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "c7-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("c7e1.mkv", file_meta(100)),
            scanned("c7e2.mkv", file_meta(100)),
            scanned("c7movie.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("C7 Show", Some(12600)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "C7 One", &[batch.new_file_ids[0]]);
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[2]],
            &movie_scrape("C7 Movie", Some(12610)),
        )
        .expect("movie");
    // Pin the show's first episode much earlier than the movie.
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE episodes SET first_file_added_at_epoch_sec = 100 WHERE id = ?1",
            params![ep1.id as i64],
        )
        .expect("pin ep1");
        conn.execute(
            "UPDATE shows SET added_at_epoch_sec = 100,
                latest_episode_added_at_epoch_sec = 100 WHERE id = ?1",
            params![show.id as i64],
        )
        .expect("pin show");
        conn.execute(
            "UPDATE movies SET added_at_epoch_sec = 200 WHERE id = ?1",
            params![movie.id as i64],
        )
        .expect("pin movie");
    }
    let recent = db.get_recently_added(10).expect("recent old order");
    assert_eq!(recent[0].id, movie.id);

    // A new episode with its first file moves the show ahead of the movie.
    let _ep2 = add_episode(db, show.id, 1, 2, "C7 Two", &[batch.new_file_ids[1]]);
    let recent = db.get_recently_added(10).expect("recent new ep");
    assert_eq!(recent[0].media_type, MediaType::Show);
    assert_eq!(recent[0].id, show.id);

    // Removing and re-adding the source or rescraping keeps the old timestamp.
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE episodes SET first_file_added_at_epoch_sec = 100
             WHERE show_id = ?1",
            params![show.id as i64],
        )
        .expect("pin all episodes");
        conn.execute(
            "UPDATE shows SET latest_episode_added_at_epoch_sec = 100 WHERE id = ?1",
            params![show.id as i64],
        )
        .expect("pin show old");
    }
    db.delete_source(source.id).expect("delete source");
    let source2 = create_source(db, "c7-source-2");
    let batch2 = scan_files(db, source2.id, &[scanned("c7e2.mkv", file_meta(100))]);
    let _ = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(2, "C7 Two", Some(12602)),
        &[batch2.new_file_ids[0]],
    )
    .expect("rescape ep2");
    let recent = db.get_recently_added(10).expect("recent after readd");
    assert_eq!(recent[0].id, movie.id);
}

#[test]
fn manual_cross_type_match_clears_other_side_and_blocks_auto_links() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d1-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d1a.mkv", file_meta(100)),
            scanned("d1b.mkv", file_meta(100)),
        ],
    );
    let file_a = batch.new_file_ids[0];
    let file_b = batch.new_file_ids[1];
    let movie_a = db
        .test_write_movie_scrape(&[file_a], &movie_scrape("Fake Movie", Some(13001)))
        .expect("fake movie");
    db.set_movie_progress(movie_a.id, 120_000, 600_000, 100)
        .expect("movie progress");
    let show = db
        .test_write_show_scrape(&show_scrape("D1 Show", Some(13002)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[]);

    db.manual_match_episode(file_a, ep1.id)
        .expect("match file to episode");
    assert!(db.get_movie(movie_a.id).expect("movie").is_none());
    assert_eq!(
        db.get_episode_progress(ep1.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let auto_outcome = db
        .write_movie_match(
            &[file_a],
            &movie_scrape("Fake Movie", Some(13001)),
            MatchOrigin::Auto,
        )
        .expect("auto scrape locked by episode");
    assert!(auto_outcome.item.is_none());
    assert_eq!(auto_outcome.skipped, vec![file_a]);
    assert_eq!(
        db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(MediaType::Movie),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("movies")
        .total,
        0
    );

    let ep2 = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(2, "Two", Some(13003)),
        &[file_b],
    )
    .expect("ep2");
    let auto_movie = db
        .test_write_movie_scrape(&[], &movie_scrape("Fake Movie", Some(13001)))
        .expect("target movie");
    db.manual_match_movie(file_a, auto_movie.id)
        .expect("match file to movie");
    assert!(db.get_episode(ep1.id).expect("ep1 gone").is_none());
    assert_eq!(
        db.get_movie_progress(auto_movie.id)
            .expect("movie progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let detail = db
        .get_movie_detail(auto_movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions[0].manual_link);

    // A manually matched file is skipped by auto episode writing.
    let auto_ep = db
        .write_show_match(
            &[ShowFile {
                file_id: file_a,
                season_number: 1,
                episode_numbers: vec![3],
            }],
            &show_scrape("D1 Show", Some(13002)),
            MatchOrigin::Auto,
        )
        .expect("auto episode locked");
    assert!(auto_ep.skipped.contains(&file_a));
    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert!(show_detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .all(|item| item.episode.episode_number != 3));
    assert!(db.get_episode(ep2.id).expect("ep2").is_some());
}

#[test]
fn unmatched_list_only_contains_items_with_visible_files() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d2-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d2movie.mkv", file_meta(100)),
            scanned("d2ep.mkv", file_meta(100)),
        ],
    );
    let with_file = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Unmatched With File", None),
        )
        .expect("movie with file");
    let without_file = db
        .test_write_movie_scrape(&[], &movie_scrape("Unmatched No File", None))
        .expect("movie without file");
    let show = db
        .test_write_show_scrape(&show_scrape("Unmatched Show", None))
        .expect("show");
    let ep = test_write_episode_scrape(
        db,
        show.id,
        1,
        &episode_scrape(1, "Unmatched Episode", None),
        &[batch.new_file_ids[1]],
    )
    .expect("episode");
    let empty_show = db
        .test_write_show_scrape(&show_scrape("Empty Show", None))
        .expect("empty show");
    let _empty_ep = test_write_episode_scrape(
        db,
        empty_show.id,
        1,
        &episode_scrape(1, "No File Episode", None),
        &[],
    )
    .expect("empty episode");

    let unmatched = db.get_unmatched_media().expect("unmatched");
    assert!(unmatched.movies.iter().any(|m| m.id == with_file.id));
    assert!(unmatched.movies.iter().all(|m| m.id != without_file.id));
    assert!(unmatched.shows.iter().any(|s| s.id == show.id));
    assert!(unmatched.shows.iter().all(|s| s.id != empty_show.id));
    assert!(unmatched.episodes.iter().any(|e| e.id == ep.id));
    assert!(unmatched
        .episodes
        .iter()
        .all(|e| e.episode_number != 1 || e.show_id != empty_show.id));

    db.delete_source(source.id).expect("delete source");
    let unmatched = db.get_unmatched_media().expect("unmatched after delete");
    assert!(unmatched.movies.is_empty());
    assert!(unmatched.shows.is_empty());
    assert!(unmatched.episodes.is_empty());
}

#[test]
fn manual_match_show_moves_files_episodes_and_progress() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d3s1e1.mkv", file_meta(100)),
            scanned("d3s2e5.mkv", file_meta(100)),
        ],
    );
    let source_show = db
        .test_write_show_scrape(&show_scrape("Source Show", Some(13101)))
        .expect("source show");
    let s1e1 = add_episode(
        db,
        source_show.id,
        1,
        1,
        "Source S1E1",
        &[batch.new_file_ids[0]],
    );
    let s2e5 = add_episode(
        db,
        source_show.id,
        2,
        5,
        "Source S2E5",
        &[batch.new_file_ids[1]],
    );
    db.set_episode_progress(s1e1.id, 120_000, 2_400_000, 100)
        .expect("source progress");
    let target_show = db
        .test_write_show_scrape(&show_scrape("Target Show", Some(13102)))
        .expect("target show");
    let target_existing = add_episode(db, target_show.id, 1, 1, "Existing S1E1", &[]);

    let target_scrape = show_scrape("Target Show", Some(13102));
    let outcome = db
        .write_show_match(
            &[
                ShowFile {
                    file_id: batch.new_file_ids[0],
                    season_number: 1,
                    episode_numbers: vec![1],
                },
                ShowFile {
                    file_id: batch.new_file_ids[1],
                    season_number: 2,
                    episode_numbers: vec![5],
                },
            ],
            &target_scrape,
            MatchOrigin::Manual,
        )
        .expect("match shows");
    assert_eq!(outcome.linked.len(), 2);
    assert!(db.get_show(source_show.id).expect("source gone").is_none());
    assert!(db.get_episode(s2e5.id).expect("old ep gone").is_none());
    let target = db
        .get_show(target_show.id)
        .expect("target")
        .expect("exists");
    assert_eq!(target.match_status, MatchStatus::Manual);
    let detail = db
        .get_show_detail(target_show.id)
        .expect("detail")
        .expect("show");
    let episodes: Vec<_> = detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .collect();
    let matched_s1e1 = episodes
        .iter()
        .find(|item| item.episode.season_number == 1 && item.episode.episode_number == 1)
        .expect("existing s1e1");
    assert_eq!(matched_s1e1.episode.id, target_existing.id);
    assert_eq!(matched_s1e1.episode.title, "Existing S1E1");
    let new_s2e5 = episodes
        .iter()
        .find(|item| item.episode.season_number == 2 && item.episode.episode_number == 5)
        .expect("created s2e5");
    assert_eq!(new_s2e5.episode.title, "");
    assert_eq!(new_s2e5.episode.tmdb_id, None);
    assert_eq!(new_s2e5.episode.match_status, MatchStatus::Unmatched);
    assert!(new_s2e5.available);
    assert_eq!(
        db.get_episode_progress(target_existing.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    let filled = db
        .write_episode_scrape(
            target_show.id,
            2,
            &episode_scrape(5, "Filled S2E5", Some(13105)),
        )
        .expect("fill placeholder");
    assert_eq!(filled.title, "Filled S2E5");
    assert_eq!(filled.tmdb_id, Some(13105));

    // Auto episode matching cannot move a manually matched file.
    let mut auto_ep = episode_scrape(9, "Wrong Episode", Some(13109));
    auto_ep.episode_number = 9;
    let auto_outcome = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[0],
                season_number: 1,
                episode_numbers: vec![9],
            }],
            &target_scrape,
            MatchOrigin::Auto,
        )
        .expect("auto locked");
    assert!(auto_outcome.skipped.contains(&batch.new_file_ids[0]));
    let detail = db
        .get_show_detail(target_show.id)
        .expect("detail")
        .expect("show");
    let target_ep1 = detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .find(|item| item.episode.season_number == 1 && item.episode.episode_number == 1)
        .expect("ep1");
    assert!(target_ep1.available);
    assert!(detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .all(|item| !(item.episode.season_number == 1 && item.episode.episode_number == 9)));
}

#[test]
fn set_file_episodes_replaces_auto_links_and_keeps_manual_links() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d4-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d4main.mkv", file_meta(100)),
            scanned("d4keep1.mkv", file_meta(100)),
            scanned("d4keep2.mkv", file_meta(100)),
            scanned("d4keep3.mkv", file_meta(100)),
        ],
    );
    let file_id = batch.new_file_ids[0];
    let show = db
        .test_write_show_scrape(&show_scrape("D4 Show", Some(13200)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[1]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[2]]);
    let _ep3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[3]]);
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep1.id]),
        MatchOrigin::Auto,
    )
    .expect("auto ep1");
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("auto ep2");
    let links: Vec<i64> = {
        let conn = db.read_conn().expect("read");
        let mut stmt = conn
            .prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id")
            .expect("prepare links");
        let rows = stmt
            .query_map(params![file_id as i64], |row| row.get(0))
            .expect("query links");
        let mut list = Vec::new();
        for row in rows {
            list.push(row.expect("link row"));
        }
        list
    };
    assert_eq!(links, vec![ep2.id as i64]);

    db.manual_match_episode(file_id, ep1.id)
        .expect("manual ep1");
    let state: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("state");
    assert_eq!(state, "manual");
    // Auto linking skips manual files, keeping the manual link.
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("auto skipped");
    let links: Vec<i64> = {
        let conn = db.read_conn().expect("read");
        let mut stmt = conn
            .prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id")
            .expect("prepare links");
        let rows = stmt
            .query_map(params![file_id as i64], |row| row.get(0))
            .expect("query links");
        let mut list = Vec::new();
        for row in rows {
            list.push(row.expect("link row"));
        }
        list
    };
    assert_eq!(links, vec![ep1.id as i64]);

    db.restore_auto_match(&[file_id]).expect("restore auto");
    db.link_files(
        &[file_id],
        &FileTarget::Episodes(vec![ep2.id]),
        MatchOrigin::Auto,
    )
    .expect("auto ep2");
    let links: Vec<i64> = {
        let conn = db.read_conn().expect("read");
        let mut stmt = conn
            .prepare("SELECT episode_id FROM episode_files WHERE file_id = ?1 ORDER BY episode_id")
            .expect("prepare links");
        let rows = stmt
            .query_map(params![file_id as i64], |row| row.get(0))
            .expect("query links");
        let mut list = Vec::new();
        for row in rows {
            list.push(row.expect("link row"));
        }
        list
    };
    assert_eq!(links, vec![ep2.id as i64]);
}

#[test]
fn split_movie_does_not_copy_old_metadata_or_images() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "d5-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d5a.mkv", file_meta(100)),
            scanned("d5b.mkv", file_meta(100)),
            scanned("d5c.mkv", file_meta(100)),
        ],
    );
    let mut scrape = movie_scrape("Split Poster", Some(13301));
    scrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/poster.jpg".to_string()),
            local_path: Some("cache/poster.jpg".to_string()),
            width: Some(300),
            height: Some(450),
            size_bytes: 500,
            last_used_at_epoch_sec: Some(100),
        },
        ImageInput {
            kind: ImageKind::PauseFrame,
            remote_url: None,
            local_path: Some("cache/pause.jpg".to_string()),
            width: Some(1920),
            height: Some(1080),
            size_bytes: 700,
            last_used_at_epoch_sec: Some(100),
        },
    ];
    let movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("movie");
    db.link_files(
        &[batch.new_file_ids[1]],
        &FileTarget::Movie(movie.id),
        MatchOrigin::Manual,
    )
    .expect("merge");
    let split = db
        .split_movie(
            movie.id,
            &[batch.new_file_ids[1]],
            "Clean Split",
            Some(1999),
        )
        .expect("split");
    assert_eq!(split.title, "Clean Split");
    assert_eq!(split.year, Some(1999));
    assert_eq!(split.tmdb_id, None);
    assert_eq!(split.imdb_id, None);
    assert_eq!(split.overview, None);
    assert_eq!(split.match_status, MatchStatus::Unmatched);
    let images = db.list_images(MediaRef::Movie(split.id)).expect("images");
    assert!(images.is_empty());
    let credits: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM credits WHERE media_type = 'movie' AND media_id = ?1",
            params![split.id as i64],
            |row| row.get(0),
        )
        .expect("credits");
    assert_eq!(credits, 0);
    let _ = batch.new_file_ids[2];
}

#[test]
fn disabled_source_files_are_invisible_everywhere_and_restore() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "d6-a");
    let source_b = create_source(db, "d6-b");
    let batch_a = scan_files(db, source_a.id, &[scanned("d6a.mkv", file_meta(100))]);
    let movie_a = db
        .test_write_movie_scrape(
            &[batch_a.new_file_ids[0]],
            &movie_scrape("Visible A", Some(13401)),
        )
        .expect("movie a");
    let batch_b = scan_files(
        db,
        source_b.id,
        &[
            scanned("d6movie.mkv", file_meta(100)),
            scanned("d6e1.mkv", file_meta(100)),
            scanned("d6e2.mkv", file_meta(100)),
        ],
    );
    let movie_b = db
        .test_write_movie_scrape(
            &[batch_b.new_file_ids[0]],
            &movie_scrape("Hidden B", Some(13402)),
        )
        .expect("movie b");
    db.set_movie_progress(movie_b.id, 120_000, 600_000, 100)
        .expect("movie b progress");
    let show = db
        .test_write_show_scrape(&show_scrape("Hidden Show", Some(13403)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "Hidden One", &[batch_b.new_file_ids[1]]);
    let ep2 = add_episode(db, show.id, 1, 2, "Hidden Two", &[batch_b.new_file_ids[2]]);
    db.set_episode_progress(ep1.id, 120_000, 2_400_000, 100)
        .expect("ep1 progress");

    db.remove_source(source_b.id).expect("remove");
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, movie_a.id);
    assert_eq!(
        db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                source_id: Some(source_b.id),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("source filter")
        .total,
        0
    );
    let facets = db.get_library_facets().expect("facets");
    assert!(facets
        .sources
        .iter()
        .all(|item| item.source_id != source_b.id));
    assert_eq!(
        facets
            .types
            .iter()
            .find(|facet| facet.value == "movie")
            .map(|facet| facet.count),
        Some(1)
    );
    assert_eq!(
        facets
            .types
            .iter()
            .find(|facet| facet.value == "show")
            .map(|facet| facet.count),
        Some(0)
    );
    let search = db.search("hidden", 10).expect("search");
    assert!(search
        .media
        .iter()
        .all(|hit| hit.id != movie_b.id && hit.id != show.id));
    let detail = db
        .get_movie_detail(movie_b.id)
        .expect("detail")
        .expect("movie");
    assert!(detail.versions.is_empty());
    let progress = db
        .get_movie_progress(movie_b.id)
        .expect("progress")
        .expect("kept");
    assert_eq!(progress.position_ms, 120_000);
    let show_detail = db
        .get_show_detail(show.id)
        .expect("show detail")
        .expect("show");
    assert!(show_detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .all(|episode| !episode.available));
    assert!(db
        .get_adjacent_episodes(ep1.id, None)
        .expect("adjacent")
        .expect("exists")
        .next
        .is_none());
    let items = db.get_continue_watching(10).expect("continue");
    assert!(items
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(movie_b.id)));
    assert!(items
        .iter()
        .all(|item| item.episode.as_ref().map(|e| e.id) != Some(ep1.id)));
    let recent = db.get_recently_added(10).expect("recent");
    assert!(recent.iter().all(|item| {
        !(item.media_type == MediaType::Movie && item.id == movie_b.id)
            && !(item.media_type == MediaType::Show && item.id == show.id)
    }));
    let missing: Option<i64> = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT missing_since_epoch_sec FROM files WHERE id = ?1",
            params![batch_b.new_file_ids[0] as i64],
            |row| row.get(0),
        )
        .expect("missing row");
    assert!(missing.is_none());

    let restored = db
        .create_source(&source_input("d6-b", SourceKind::Local))
        .expect("restore");
    assert_eq!(restored.id, source_b.id);
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page restored");
    assert_eq!(page.total, 3);
    let detail = db
        .get_movie_detail(movie_b.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    let adjacent = db
        .get_adjacent_episodes(ep1.id, None)
        .expect("adjacent restored")
        .expect("exists");
    assert_eq!(adjacent.next.expect("next").id, ep2.id);
    let search = db.search("hidden", 10).expect("search restored");
    assert!(search.media.iter().any(|hit| hit.id == movie_b.id));
    assert!(!db
        .get_continue_watching(10)
        .expect("continue restored")
        .iter()
        .all(|item| item.movie.as_ref().map(|m| m.id) != Some(movie_b.id)));
}

#[test]
fn image_save_dedupes_by_owner_kind_and_remote_url() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let owner = MediaRef::Movie(10);
    let input = ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/p1.jpg".to_string()),
        local_path: Some("cache/a.jpg".to_string()),
        width: Some(300),
        height: Some(450),
        size_bytes: 100,
        last_used_at_epoch_sec: Some(10),
    };
    let first = db.save_image(owner, &input).expect("first");
    let mut second_input = input.clone();
    second_input.local_path = Some("cache/b.jpg".to_string());
    second_input.size_bytes = 250;
    let second = db.save_image(owner, &second_input).expect("second");
    assert_eq!(first.id, second.id);
    assert_eq!(second.local_path.as_deref(), Some("cache/b.jpg"));
    assert_eq!(second.size_bytes, 250);
    assert_eq!(db.list_images(owner).expect("images").len(), 1);

    let mut other_remote = input.clone();
    other_remote.remote_url = Some("https://example.invalid/p2.jpg".to_string());
    other_remote.local_path = Some("cache/c.jpg".to_string());
    let third = db.save_image(owner, &other_remote).expect("third");
    assert_ne!(third.id, first.id);
    assert_eq!(db.list_images(owner).expect("images").len(), 2);

    let mut other_kind = input.clone();
    other_kind.kind = ImageKind::Backdrop;
    let fourth = db.save_image(owner, &other_kind).expect("fourth");
    assert_ne!(fourth.id, first.id);
    assert_eq!(db.list_images(owner).expect("images").len(), 3);
}

#[test]
fn image_local_paths_must_be_relative_without_parent_segments() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let base = ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/x.jpg".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 10,
        last_used_at_epoch_sec: None,
    };
    for bad in [
        "/absolute/poster.jpg",
        "\\\\server\\share\\poster.jpg",
        "C:\\cache\\poster.jpg",
        "C:/cache/poster.jpg",
        "../poster.jpg",
        "cache/../poster.jpg",
        "cache\\..\\poster.jpg",
        "",
    ] {
        let mut input = base.clone();
        input.local_path = Some(bad.to_string());
        let result = db.save_image(MediaRef::Movie(20), &input);
        assert!(
            matches!(result, Err(StorageError::InvalidData(_))),
            "expected rejection for {bad:?}"
        );
    }
    let mut good = base.clone();
    good.local_path = Some("cache/sub/poster.jpg".to_string());
    assert!(db.save_image(MediaRef::Movie(20), &good).is_ok());
}

#[test]
fn rescrape_replaces_same_kind_images_and_keeps_user_frames() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "e4-source");
    let batch = scan_files(db, source.id, &[scanned("e4.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let mut scrape = movie_scrape("Image Movie", Some(14001));
    scrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/old-poster.jpg".to_string()),
            local_path: Some("cache/old-poster.jpg".to_string()),
            width: Some(300),
            height: Some(450),
            size_bytes: 100,
            last_used_at_epoch_sec: Some(10),
        },
        ImageInput {
            kind: ImageKind::Backdrop,
            remote_url: Some("https://example.invalid/backdrop.jpg".to_string()),
            local_path: Some("cache/backdrop.jpg".to_string()),
            width: Some(1280),
            height: Some(720),
            size_bytes: 200,
            last_used_at_epoch_sec: Some(10),
        },
    ];
    let movie = db
        .test_write_movie_scrape(&[file_id], &scrape)
        .expect("movie");
    let old_images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    let old_poster = old_images
        .iter()
        .find(|image| image.kind == ImageKind::Poster)
        .expect("old poster");
    let old_backdrop = old_images
        .iter()
        .find(|image| image.kind == ImageKind::Backdrop)
        .expect("old backdrop");
    db.save_pause_frame(file_id, "cache/pause.jpg", Some(1920), Some(1080), 500)
        .expect("pause");
    let pause = db
        .get_file_pause_frame(file_id)
        .expect("get pause")
        .expect("pause row");

    let mut rescrape = movie_scrape("Image Movie", Some(14001));
    rescrape.images = vec![
        ImageInput {
            kind: ImageKind::Poster,
            remote_url: Some("https://example.invalid/new-poster.jpg".to_string()),
            local_path: Some("cache/new-poster.jpg".to_string()),
            width: Some(300),
            height: Some(450),
            size_bytes: 120,
            last_used_at_epoch_sec: Some(20),
        },
        ImageInput {
            kind: ImageKind::Backdrop,
            remote_url: Some("https://example.invalid/backdrop.jpg".to_string()),
            local_path: Some("cache/backdrop.jpg".to_string()),
            width: Some(1280),
            height: Some(720),
            size_bytes: 210,
            last_used_at_epoch_sec: Some(20),
        },
        ImageInput {
            kind: ImageKind::Still,
            remote_url: Some("https://example.invalid/still.jpg".to_string()),
            local_path: None,
            width: Some(1280),
            height: Some(720),
            size_bytes: 0,
            last_used_at_epoch_sec: None,
        },
    ];
    db.test_write_movie_scrape(&[file_id], &rescrape)
        .expect("rescrape");
    let images = db.list_images(MediaRef::Movie(movie.id)).expect("images");
    assert!(images.iter().all(|image| image.id != old_poster.id));
    assert!(images.iter().any(|image| image.id == old_backdrop.id));
    assert!(images.iter().all(|image| image.id != pause.id));
    assert_eq!(
        db.get_pause_frame(MediaRef::File(file_id))
            .expect("pause frame")
            .expect("pause")
            .id,
        pause.id
    );
    let posters: Vec<_> = images
        .iter()
        .filter(|image| image.kind == ImageKind::Poster)
        .collect();
    assert_eq!(posters.len(), 1);
    assert_eq!(
        posters[0].remote_url.as_deref(),
        Some("https://example.invalid/new-poster.jpg")
    );
    assert_eq!(
        images
            .iter()
            .find(|image| image.kind == ImageKind::Backdrop)
            .expect("backdrop")
            .size_bytes,
        210
    );
    assert!(images.iter().any(|image| image.kind == ImageKind::Still));
    let paths = db.list_local_image_paths().expect("local paths");
    assert!(paths.contains(&"cache/new-poster.jpg".to_string()));
    assert!(paths.contains(&"cache/pause.jpg".to_string()));
    assert!(!paths.contains(&"cache/old-poster.jpg".to_string()));
}

#[test]
fn source_address_with_password_is_rejected_while_username_is_allowed() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let mut input = source_input("secret-share", SourceKind::Smb);
    input.address = "smb://user:secret@example.invalid/share".to_string();
    let result = db.create_source(&input);
    assert!(matches!(result, Err(StorageError::InvalidData(_))));
    assert!(db.list_sources().expect("list").is_empty());

    input.address = "smb://user@example.invalid/share".to_string();
    let created = db.create_source(&input).expect("username allowed");
    assert_eq!(created.address, "smb://user@example.invalid/share");

    let mut update = input.clone();
    update.address = "smb://user:newsecret@example.invalid/share".to_string();
    let result = db.update_source(created.id, &update);
    assert!(matches!(result, Err(StorageError::InvalidData(_))));
    let stored = db
        .get_source(created.id)
        .expect("get")
        .expect("source exists");
    assert_eq!(stored.address, "smb://user@example.invalid/share");
}

#[test]
fn search_people_only_returns_people_with_visible_works() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f2-source");
    let batch = scan_files(db, source.id, &[scanned("f2.mkv", file_meta(100))]);
    let mut scrape = movie_scrape("F2 Movie", Some(15001));
    scrape.people = vec![CreditInput {
        name: "Mira Fenn".to_string(),
        tmdb_id: Some(15002),
        role: "cast".to_string(),
        department: None,
        character: Some("Lead".to_string()),
        order: 1,
    }];
    let _movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &scrape)
        .expect("movie");
    let found = db.search("mira fenn", 10).expect("search");
    assert!(found.people.iter().any(|person| person.name == "Mira Fenn"));
    assert!(found
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.title == "F2 Movie"));

    db.delete_source(source.id).expect("delete source");
    let found = db.search("mira fenn", 10).expect("search hidden");
    assert!(found.people.is_empty());
    assert!(found.media.is_empty());
}

#[test]
fn library_sorts_null_year_rating_and_last_played_last() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f3-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("f3a.mkv", file_meta(100)),
            scanned("f3b.mkv", file_meta(100)),
            scanned("f3c.mkv", file_meta(100)),
        ],
    );
    let mut with_values = movie_scrape("With Values", Some(15101));
    with_values.year = Some(2020);
    with_values.rating = Some(8.0);
    let with_values = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &with_values)
        .expect("with values");
    let mut no_values = movie_scrape("No Values", Some(15102));
    no_values.year = None;
    no_values.rating = None;
    let no_values = db
        .test_write_movie_scrape(&[batch.new_file_ids[1]], &no_values)
        .expect("no values");
    let mut played = movie_scrape("Played Later", Some(15103));
    played.year = Some(2022);
    played.rating = Some(6.0);
    let played = db
        .test_write_movie_scrape(&[batch.new_file_ids[2]], &played)
        .expect("played");
    db.set_movie_progress(with_values.id, 100_000, 600_000, 100)
        .expect("progress a");
    db.set_movie_progress(played.id, 100_000, 600_000, 200)
        .expect("progress c");

    for (sort, direction) in [
        (LibrarySort::Year, SortDirection::Asc),
        (LibrarySort::Year, SortDirection::Desc),
        (LibrarySort::Rating, SortDirection::Asc),
        (LibrarySort::Rating, SortDirection::Desc),
        (LibrarySort::LastPlayed, SortDirection::Asc),
        (LibrarySort::LastPlayed, SortDirection::Desc),
    ] {
        let page = db
            .get_library_page(&LibraryQuery {
                sort,
                direction,
                limit: 10,
                ..Default::default()
            })
            .expect("sorted page");
        let last = page.items.last().expect("items");
        assert_eq!(
            last.id, no_values.id,
            "null must sort last for {sort:?} {direction:?}"
        );
    }
    let played_desc = db
        .get_library_page(&LibraryQuery {
            sort: LibrarySort::LastPlayed,
            direction: SortDirection::Desc,
            limit: 10,
            ..Default::default()
        })
        .expect("played desc");
    assert_eq!(played_desc.items[0].id, played.id);
}

#[test]
fn search_ignores_accents_without_breaking_japanese_or_korean() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f4-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("f4a.mkv", file_meta(100)),
            scanned("f4b.mkv", file_meta(100)),
            scanned("f4c.mkv", file_meta(100)),
        ],
    );
    let mut accent_movie = movie_scrape("Amélie of Northwind", Some(15201));
    accent_movie.original_title = Some("Étoile du Nord".to_string());
    let accent_movie = db
        .test_write_movie_scrape(&[batch.new_file_ids[0]], &accent_movie)
        .expect("accent movie");
    let japanese_show = db
        .test_write_show_scrape(&show_scrape("ガラスの庭", Some(15202)))
        .expect("japanese show");
    add_episode(
        db,
        japanese_show.id,
        1,
        1,
        "第一話",
        &[batch.new_file_ids[1]],
    );
    let korean_show = db
        .test_write_show_scrape(&show_scrape("하늘의 노래", Some(15203)))
        .expect("korean show");
    add_episode(
        db,
        korean_show.id,
        1,
        1,
        "첫 번째",
        &[batch.new_file_ids[2]],
    );

    let accent = db.search("amelie", 10).expect("accent search");
    assert!(accent
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == accent_movie.id));
    let original_accent = db.search("etoile", 10).expect("original accent search");
    assert!(original_accent
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Movie && hit.id == accent_movie.id));
    let japanese = db.search("ガラス", 10).expect("japanese search");
    assert!(japanese
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == japanese_show.id));
    let korean = db.search("하늘", 10).expect("korean search");
    assert!(korean
        .media
        .iter()
        .any(|hit| hit.media_type == MediaType::Show && hit.id == korean_show.id));
}

#[test]
fn rescrape_preserves_unchanged_movie_file_added_time() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f5-source");
    let batch = scan_files(db, source.id, &[scanned("f5.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let movie = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("F5 Movie", Some(15301)))
        .expect("movie");
    {
        let conn = db.write_conn().expect("write");
        conn.execute(
            "UPDATE movie_files SET added_at_epoch_sec = 123 WHERE file_id = ?1",
            params![file_id as i64],
        )
        .expect("pin added_at");
    }
    db.test_write_movie_scrape(&[file_id], &movie_scrape("F5 Movie Updated", Some(15301)))
        .expect("rescrape");
    let added_at: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT added_at_epoch_sec FROM movie_files WHERE file_id = ?1",
            params![file_id as i64],
            |row| row.get(0),
        )
        .expect("added_at");
    assert_eq!(added_at, 123);
    assert_eq!(
        db.get_movie(movie.id)
            .expect("movie")
            .expect("exists")
            .title,
        "F5 Movie Updated"
    );
}

#[test]
fn folder_browse_returns_direct_files_with_matches_progress_and_index() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "f6-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("Movies/Action/one.mkv", file_meta(100)),
            scanned("Movies/Action/ep.mkv", file_meta(100)),
            scanned("Movies/Action/raw.mkv", file_meta(100)),
            scanned("Movies/Action/Sub/deep.mkv", file_meta(100)),
            scanned("Movies/Other/other.mkv", file_meta(100)),
        ],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Action One", Some(15401)),
        )
        .expect("movie");
    db.set_movie_progress(movie.id, 120_000, 600_000, 100)
        .expect("movie progress");
    let show = db
        .test_write_show_scrape(&show_scrape("Folder Show", Some(15402)))
        .expect("show");
    let episode = add_episode(
        db,
        show.id,
        1,
        1,
        "Folder Episode",
        &[batch.new_file_ids[1]],
    );
    db.set_episode_progress(episode.id, 2_280_000, 2_400_000, 100)
        .expect("episode progress");
    db.set_file_progress(batch.new_file_ids[2], 90_000, 600_000, 100)
        .expect("file progress");
    db.mark_file_watched(batch.new_file_ids[2], true)
        .expect("file watched");

    let files = db.list_folder(source.id, "Movies/Action").expect("folder");
    assert_eq!(files.len(), 3);
    assert!(files.iter().all(|file| !file.locator.contains("/Sub/")));
    assert!(files
        .iter()
        .all(|file| file.locator != "/Movies/Other/other.mkv"));
    let one = files
        .iter()
        .find(|file| file.locator.ends_with("/one.mkv"))
        .expect("one");
    assert_eq!(one.movie_id, Some(movie.id));
    assert_eq!(one.movie_title.as_deref(), Some("Action One"));
    assert_eq!(
        one.progress.as_ref().expect("progress").position_ms,
        120_000
    );
    assert!(!one.watched);
    let ep = files
        .iter()
        .find(|file| file.locator.ends_with("/ep.mkv"))
        .expect("ep");
    assert_eq!(ep.episode_id, Some(episode.id));
    assert_eq!(ep.episode_title.as_deref(), Some("Folder Episode"));
    assert!(ep.watched);
    let raw = files
        .iter()
        .find(|file| file.locator.ends_with("/raw.mkv"))
        .expect("raw");
    assert!(raw.movie_id.is_none());
    assert!(raw.episode_id.is_none());
    assert!(raw.watched);
    assert_eq!(raw.progress.as_ref().expect("progress").position_ms, 0);

    let trailing = db
        .list_folder(source.id, "Movies/Action/")
        .expect("trailing slash");
    assert_eq!(trailing.len(), 3);
    let other = db
        .list_folder(source.id, "Movies/Other")
        .expect("other folder");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0].movie_id, None);

    let plan = explain_plan(
        db,
        crate::folder::FOLDER_FILES_SQL,
        &[
            rusqlite::types::Value::Integer(source.id as i64),
            rusqlite::types::Value::Text("Movies/Action".to_string()),
        ],
    );
    println!("folder plan: {plan:?}");
    assert!(plan.iter().any(|line| line.contains("idx_files_folder")));

    db.remove_source(source.id).expect("remove");
    assert!(db
        .list_folder(source.id, "Movies/Action")
        .expect("removed folder")
        .is_empty());
}
