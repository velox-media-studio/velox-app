mod browse;
mod browse_random;
mod browse_scale;
mod filters_search_and_scan_state;
mod library_views_and_folder_rules;
mod matching_and_search;
mod media_lifecycle;
mod playlist;
mod quality;
mod queries_and_scale;
mod random;
mod random_model;
mod scan_rules;
mod schema_and_core;
mod search_page;
mod selection_and_playback;
mod show_detail_scale;
mod show_merge_and_tmdb_cache;
mod sources_and_progress;
mod wal_growth;
mod watched_paths;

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
use velox_model::tracks::{TrackChoice, TrackScope, TrackSlot};
use velox_model::HdrFormat;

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
        frame_rate_milli: None,
        has_hdr10_plus: false,
        best_audio: None,
        best_audio_channels: None,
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

/// A track choice whose title says which one it is.
fn choice(title: &str) -> TrackChoice {
    TrackChoice::Track(velox_model::tracks::TrackDescription {
        language: Some("ja".into()),
        title: Some(title.into()),
        ..Default::default()
    })
}

fn chosen_audio(db: &VeloxDatabase, scope: TrackScope) -> Option<TrackChoice> {
    db.track_choices(&scope).expect("choices").audio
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

/// Movies, shows and people of one query as a single list, the best match
/// first: what most tests of matching look at.
struct Found {
    media: Vec<velox_model::library::SearchMedia>,
    people: Vec<velox_model::library::SearchPerson>,
}

trait Find {
    fn find(&self, text: &str, limit: usize) -> Result<Found, StorageError>;
}

impl Find for VeloxDatabase {
    fn find(&self, text: &str, limit: usize) -> Result<Found, StorageError> {
        let results = self.search(
            self.begin_search(),
            &velox_model::library::SearchQuery {
                text: text.to_string(),
                scope: None,
                limit,
            },
        )?;
        let mut media: Vec<_> = results
            .best
            .into_iter()
            .chain(results.media.items)
            .collect();
        media.truncate(limit);
        Ok(Found {
            media,
            people: results.people.items,
        })
    }
}

mod choices;
