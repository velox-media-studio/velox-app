//! A store that behaves like the real one, devices with their own databases
//! and clocks, one test per rule, and a long random run over all of them.

use super::*;
use crate::VeloxDatabase;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;
use velox_model::library::*;
use velox_model::tracks::{TrackChoice, TrackScope, TrackSlot};

mod convergence;
mod measure;
mod rules;
mod writes;

const START_MS: i64 = 1_800_000_000_000;

/// Accepts a write only over the copy the writer has seen.
#[derive(Default)]
struct Store {
    records: BTreeMap<String, StoredRecord>,
    /// Names in the order they changed, for fetching from a position.
    log: Vec<String>,
    now: i64,
    tags: u64,
}

enum Push {
    Saved(SentRecord),
    Refused(StoredRecord),
    Missing,
}

impl Store {
    fn push(&mut self, record: &SyncRecord, now: i64) -> Push {
        match self.records.get(&record.name) {
            Some(held) if Some(&held.server_tag) != record.server_tag.as_ref() => {
                return Push::Refused(held.clone())
            }
            None if record.server_tag.is_some() => return Push::Missing,
            _ => {}
        }
        self.now = now.max(self.now + 1);
        self.tags += 1;
        let tag = self.tags.to_be_bytes().to_vec();
        self.records.insert(
            record.name.clone(),
            StoredRecord {
                name: record.name.clone(),
                kind: record.kind.clone(),
                content: record.content.clone(),
                modified_ms: record.modified_ms,
                device_id: record.device_id.clone(),
                deleted: record.deleted,
                server_tag: tag.clone(),
                server_modified_ms: self.now,
            },
        );
        self.log.push(record.name.clone());
        Push::Saved(SentRecord {
            name: record.name.clone(),
            revision: record.revision,
            server_tag: tag,
            server_modified_ms: self.now,
        })
    }

    fn since(&self, position: usize) -> Vec<StoredRecord> {
        let names: BTreeSet<&String> = self.log[position..].iter().collect();
        names
            .into_iter()
            .filter_map(|name| self.records.get(name).cloned())
            .collect()
    }
}

struct Device {
    db: VeloxDatabase,
    /// How far this clock is from the true one.
    skew_ms: i64,
    position: usize,
}

fn device(number: u32) -> Device {
    let db = VeloxDatabase::open(":memory:").expect("open");
    db.write_conn()
        .expect("conn")
        .execute(
            "UPDATE sync_config SET device_id = ?1",
            [format!("device-{number}")],
        )
        .expect("device id");
    db.sync_set_device(&format!("Device {number}"), "Test")
        .expect("device name");
    let device = Device {
        db,
        skew_ms: 0,
        position: 0,
    };
    device.at(START_MS);
    device
}

impl Device {
    /// Sets the time this device believes it is.
    fn at(&self, true_ms: i64) {
        self.db
            .write_conn()
            .expect("conn")
            .execute(
                "UPDATE sync_config SET test_clock_ms = ?1",
                [true_ms + self.skew_ms],
            )
            .expect("clock");
    }

    /// Sends everything pending; returns how many records were offered.
    fn send(&mut self, store: &mut Store, now: i64, lose_reply: &mut dyn FnMut() -> bool) -> usize {
        let names = self.db.sync_pending_names().expect("pending");
        for name in &names {
            let Some(record) = self.db.sync_record(name).expect("record") else {
                continue;
            };
            assert!(name.is_ascii() && name.len() <= 200, "bad name {name}");
            match store.push(&record, now) {
                Push::Saved(sent) => {
                    if !lose_reply() {
                        self.db.sync_sent(&[sent]).expect("sent");
                    }
                }
                Push::Refused(held) => {
                    self.take(vec![held]);
                }
                Push::Missing => self
                    .db
                    .sync_missing_on_server(std::slice::from_ref(name))
                    .expect("missing"),
            }
        }
        names.len()
    }

    fn take(&self, records: Vec<StoredRecord>) -> SyncOutcome {
        let outcome = self.db.sync_receive(records).expect("receive");
        for id in &outcome.sources_removed {
            self.db.remove_synced_source(*id).expect("remove");
        }
        outcome
    }

    fn fetch(&mut self, store: &Store) -> SyncOutcome {
        let records = store.since(self.position);
        self.position = store.log.len();
        let outcome = self.take(records);
        self.db.sync_fetch_completed().expect("fetched");
        outcome
    }

    fn sync(&mut self, store: &mut Store, now: i64) -> SyncOutcome {
        self.at(now);
        let outcome = self.fetch(store);
        self.send(store, now, &mut || false);
        outcome
    }

    fn sql<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        self.db
            .read_conn()
            .expect("conn")
            .query_row(sql, [], |row| row.get(0))
            .unwrap_or_else(|error| panic!("{sql}: {error}"))
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let conn = self.db.read_conn().expect("conn");
        let mut statement = conn.prepare(sql).expect("prepare");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query");
        rows.collect::<Result<_, _>>().expect("rows")
    }

    /// A source on a made-up server; the same `place` is the same server.
    fn add_source(&self, place: &str) -> Source {
        self.db.create_source(&smb(place)).expect("source")
    }

    fn scan(&self, source_id: u64, locators: &[&str]) -> Vec<u64> {
        let session = self.db.begin_scan(source_id).expect("begin scan");
        let files: Vec<ScannedFile> = locators
            .iter()
            .map(|locator| ScannedFile {
                locator: locator.to_string(),
                size_bytes: 1_000,
                modified_at_epoch_sec: Some(1_700_000_000),
                etag: None,
            })
            .collect();
        self.db.write_scan_batch(session.id, &files).expect("batch");
        self.db
            .finish_scan(session.id, true, &[])
            .expect("finish scan");
        locators
            .iter()
            .map(|locator| self.file(source_id, locator))
            .collect()
    }

    fn file(&self, source_id: u64, locator: &str) -> u64 {
        self.db
            .read_conn()
            .expect("conn")
            .query_row(
                "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
                rusqlite::params![source_id as i64, locator],
                |row| row.get::<_, i64>(0),
            )
            .expect("file") as u64
    }

    fn movie(&self, file_id: u64, tmdb: u64) -> u64 {
        self.db
            .write_movie_match(&[file_id], &movie_scrape(tmdb), MatchOrigin::Auto)
            .expect("movie")
            .item
            .expect("matched")
            .id
    }

    fn show(&self, files: &[(u64, u32)], tmdb: u64) -> u64 {
        let files: Vec<ShowFile> = files
            .iter()
            .map(|(file_id, episode)| ShowFile {
                file_id: *file_id,
                season_number: 1,
                episode_numbers: vec![*episode],
            })
            .collect();
        self.db
            .write_show_match(&files, &show_scrape(tmdb), MatchOrigin::Auto)
            .expect("show")
            .item
            .expect("matched")
            .id
    }

    fn play(&self, file_id: u64, position_ms: u64, now_ms: i64) {
        self.at(now_ms);
        self.db
            .save_play_state(
                file_id,
                position_ms,
                600_000,
                false,
                (now_ms + self.skew_ms) / 1000,
            )
            .expect("save");
    }

    fn position(&self, file_id: u64) -> Option<u64> {
        self.db
            .get_play_state(file_id)
            .expect("state")
            .map(|state| state.position_ms)
    }

    fn live_sources(&self) -> Vec<Source> {
        self.db.list_sources().expect("sources")
    }
}

fn smb(place: &str) -> SourceInput {
    SourceInput {
        kind: SourceKind::Smb,
        name: place.to_string(),
        address: format!("smb://example.invalid/{place}"),
        options: "{}".to_string(),
        credential_ref: Some(format!("local-{place}")),
    }
}

fn movie_scrape(tmdb: u64) -> MovieScrape {
    MovieScrape {
        title: format!("Movie {tmdb}"),
        original_title: None,
        sort_title: None,
        year: Some(2021),
        overview: None,
        runtime_ms: Some(600_000),
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(tmdb),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

fn show_scrape(tmdb: u64) -> ShowScrape {
    ShowScrape {
        title: format!("Series {tmdb}"),
        original_title: None,
        sort_title: None,
        year: Some(2020),
        overview: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(tmdb),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}
