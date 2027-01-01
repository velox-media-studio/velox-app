//! Several devices do random things over an unreliable network. Once they are
//! connected again they must agree, stop sending and have lost no source.
//!
//! `VELOX_SYNC_SEED=<n>` runs one failing seed again.

use super::*;

const PLACES: [&str; 4] = ["alpha", "beta", "gamma", "delta"];
const FILES: [&str; 5] = [
    "films/m0.mkv",
    "films/m1.mkv",
    "series/s1.mkv",
    "series/s2.mkv",
    "clips/x.mkv",
];
const FOLDERS: [&str; 3] = ["films", "series", "clips"];
const SEEDS: u64 = 300;
const STEPS: usize = 70;

struct Random(u64);

impl Random {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.next(n) == 0
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            None
        } else {
            items.get(self.next(items.len() as u64) as usize)
        }
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for index in (1..items.len()).rev() {
            items.swap(index, self.next(index as u64 + 1) as usize);
        }
    }
}

fn place_of(source: &Source) -> usize {
    PLACES
        .iter()
        .position(|place| source.address.ends_with(place))
        .expect("a known place")
}

/// Scans a source and matches its files, the same way on every device.
fn scan_all(device: &Device, source: &Source) {
    let place = place_of(source) as u64;
    let scanned: bool = device.sql(&format!(
        "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = {})",
        source.id
    ));
    if scanned {
        return;
    }
    let files = device.scan(source.id, &FILES);
    device.movie(files[0], place * 100 + 1);
    device.movie(files[1], place * 100 + 2);
    device.show(&[(files[2], 1), (files[3], 2)], place * 100 + 50);
}

fn some_file(random: &mut Random, device: &Device) -> Option<u64> {
    let sources = device.live_sources();
    let source = random.pick(&sources)?;
    let locator = random.pick(&FILES)?;
    let scanned: bool = device.sql(&format!(
        "SELECT EXISTS (SELECT 1 FROM files WHERE source_id = {})",
        source.id
    ));
    scanned.then(|| device.file(source.id, locator))
}

fn act(
    random: &mut Random,
    device: &Device,
    now: i64,
    uuids: &mut u64,
    removed: &mut BTreeSet<usize>,
    added: &mut BTreeSet<usize>,
) -> bool {
    device.at(now);
    let sources = device.live_sources();
    match random.next(20) {
        0..=2 => {
            let place = random.next(PLACES.len() as u64) as usize;
            if sources.iter().all(|source| place_of(source) != place) {
                let rows: i64 = device.sql("SELECT COUNT(*) FROM sources");
                let source = device.add_source(PLACES[place]);
                added.insert(place);
                // A source added again comes back with the uuid it had.
                if rows == device.sql::<i64>("SELECT COUNT(*) FROM sources") {
                    return false;
                }
                // Fixed by the seed, and in no particular order.
                *uuids += 1;
                let uuid = format!("{:08x}{:024x}", random.next(u64::from(u32::MAX)), uuids);
                device
                    .db
                    .write_conn()
                    .expect("conn")
                    .execute(
                        "UPDATE sources SET uuid = ?1 WHERE id = ?2",
                        rusqlite::params![uuid, source.id as i64],
                    )
                    .expect("uuid");
            }
        }
        3 => {
            if let Some(source) = random.pick(&sources) {
                let mut input = smb(PLACES[place_of(source)]);
                input.name = format!("name {}", random.next(100));
                input.credential_ref = source.credential_ref.clone();
                device.db.update_source(source.id, &input).expect("update");
            }
        }
        4 => {
            if random.one_in(3) {
                if let Some(source) = random.pick(&sources) {
                    removed.insert(place_of(source));
                    device.db.remove_source(source.id).expect("remove");
                }
            }
        }
        5 => {
            if let (Some(source), Some(folder)) = (random.pick(&sources), random.pick(&FOLDERS)) {
                let kind = [FolderKind::Auto, FolderKind::Movie][random.next(2) as usize];
                device
                    .db
                    .set_folder_in_library(source.id, folder, random.one_in(2), kind)
                    .expect("rule");
            }
        }
        6 => {
            if let (Some(source), Some(folder)) = (random.pick(&sources), random.pick(&FOLDERS)) {
                if random.one_in(3) {
                    device.db.unpin_folder(source.id, folder).expect("unpin");
                } else {
                    device.db.pin_folder(source.id, folder).expect("pin");
                }
            }
        }
        7..=8 => {
            if let Some(source) = random.pick(&sources) {
                scan_all(device, source);
            }
        }
        9..=13 => {
            if let Some(file) = some_file(random, device) {
                let position = random.next(600_000);
                device.play(file, position, now);
            }
        }
        14 => {
            if let Some(file) = some_file(random, device) {
                let watched = random.one_in(2);
                device
                    .db
                    .mark_file_watched(file, watched)
                    .expect("mark watched");
            }
        }
        15..=16 => {
            let name = ["speed", "size", "colour"][random.next(3) as usize];
            let value = (!random.one_in(5)).then(|| random.next(10).to_string());
            device
                .db
                .sync_set_setting(name, value.as_deref())
                .expect("setting");
        }
        17..=18 => {
            let scope = match (random.pick(&sources), random.one_in(2)) {
                (Some(source), true) => TrackScope::Folder {
                    source_id: source.id,
                    folder: "clips".into(),
                },
                _ => {
                    let movies = device.rows("SELECT CAST(id AS TEXT) FROM movies");
                    let Some(movie) = random.pick(&movies) else {
                        return false;
                    };
                    TrackScope::Movie(movie.parse().expect("id"))
                }
            };
            if random.one_in(5) {
                device.db.forget_track_choices(&scope).expect("forget");
            } else {
                device
                    .db
                    .save_track_choice(&scope, TrackSlot::Subtitle, &TrackChoice::Off)
                    .expect("choice");
            }
        }
        _ => {
            if random.one_in(6) {
                device.db.sync_reset().expect("reset");
                return true;
            }
        }
    }
    false
}

/// One exchange with the store over a network that loses replies, delivers
/// twice and out of order.
fn exchange(random: &mut Random, device: &mut Device, store: &mut Store, now: i64) {
    device.at(now);
    if random.one_in(2) {
        let mut records = store.since(device.position);
        random.shuffle(&mut records);
        let all = store.log.len();
        let split = random.next(records.len() as u64 + 1) as usize;
        let second = records.split_off(split);
        if !records.is_empty() {
            device.take(records.clone());
        }
        if random.one_in(4) {
            // Cut off: the rest is asked for again.
            return;
        }
        device.take(second);
        if !records.is_empty() && random.one_in(5) {
            device.take(records);
        }
        device.position = all;
        device.db.sync_fetch_completed().expect("fetched");
    } else {
        let mut lose = || random.one_in(5);
        device.send(store, now, &mut lose);
    }
}

/// Syncs everyone until a whole round neither sends nor receives.
fn settle_all(devices: &mut [Device], store: &mut Store, now: &mut i64, seed: u64) {
    for _ in 0..40 {
        let mut quiet = true;
        for device in devices.iter_mut() {
            *now += 1_000;
            device.at(*now);
            quiet &= device.position == store.log.len();
            device.fetch(store);
            quiet &= device.send(store, *now, &mut || false) == 0;
        }
        if quiet {
            return;
        }
    }
    panic!("seed {seed}: devices keep sending");
}

/// What a device holds of what everyone shares.
fn records(device: &Device) -> BTreeMap<String, (String, bool)> {
    device
        .rows(
            "SELECT json_array(name, content, deleted) FROM sync_records
             WHERE kind != 'device'",
        )
        .into_iter()
        .map(|row| {
            let (name, content, deleted): (String, String, i64) =
                serde_json::from_str(&row).expect("row");
            (name, (content, deleted != 0))
        })
        .collect()
}

const LIVE: &str = "FROM sources s WHERE s.removed_at_epoch_sec IS NULL";

fn library(device: &Device) -> Vec<(&'static str, Vec<String>)> {
    let queries = [
        (
            "sources",
            format!("SELECT json_array(s.uuid, s.address, s.name) {LIVE} ORDER BY 1"),
        ),
        (
            "folders",
            "SELECT json_array(s.uuid, f.path, f.included, f.kind) FROM library_folders f
             JOIN sources s ON s.id = f.source_id
             WHERE s.removed_at_epoch_sec IS NULL ORDER BY 1"
                .to_string(),
        ),
        (
            "pins",
            "SELECT json_array(s.uuid, p.path) FROM pinned_folders p
             JOIN sources s ON s.id = p.source_id
             WHERE s.removed_at_epoch_sec IS NULL ORDER BY 1"
                .to_string(),
        ),
        (
            "settings",
            "SELECT json_array(name, value) FROM sync_settings ORDER BY 1".to_string(),
        ),
        (
            "progress",
            "SELECT json_array(s.address, f.locator, p.position_ms, p.watched)
             FROM play_states p JOIN files f ON f.id = p.file_id
             JOIN sources s ON s.id = f.source_id
             WHERE s.removed_at_epoch_sec IS NULL ORDER BY 1"
                .to_string(),
        ),
        (
            "choices",
            "SELECT json_array(COALESCE(
                 (SELECT 'movie ' || tmdb_id FROM movies WHERE t.scope_id = 'movie:' || id),
                 (SELECT 'folder ' || uuid FROM sources WHERE id = t.source_id
                    AND removed_at_epoch_sec IS NULL)), t.slot, t.choice)
             FROM track_choices t
             WHERE t.source_id IN (SELECT id FROM sources WHERE removed_at_epoch_sec IS NULL)
                OR t.scope_id IN (
                    SELECT 'movie:' || mf.movie_id FROM movie_files mf
                    JOIN files f ON f.id = mf.file_id JOIN sources s ON s.id = f.source_id
                    WHERE s.removed_at_epoch_sec IS NULL)
             ORDER BY 1"
                .to_string(),
        ),
    ];
    queries
        .into_iter()
        .map(|(what, sql)| (what, device.rows(&sql)))
        .collect()
}

fn run(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut store = Store::default();
    let count = 2 + random.next(2) as u32;
    let mut devices: Vec<Device> = (1..=count).map(device).collect();
    for device in &mut devices {
        device.skew_ms = [0, 0, 90_000, -90_000, -3_600_000, 86_400_000][random.next(6) as usize];
    }
    let mut now = START_MS;
    let (mut uuids, mut removed, mut added) = (0, BTreeSet::new(), BTreeSet::new());
    for _ in 0..STEPS {
        now += 1 + random.next(200_000) as i64;
        let index = random.next(u64::from(count)) as usize;
        if random.one_in(3) {
            exchange(&mut random, &mut devices[index], &mut store, now);
        } else if act(
            &mut random,
            &devices[index],
            now,
            &mut uuids,
            &mut removed,
            &mut added,
        ) {
            // The sync engine starts over with the reset.
            devices[index].position = 0;
        }
    }
    settle_all(&mut devices, &mut store, &mut now, seed);
    // Every device ends up scanning what it has.
    for device in &devices {
        device.at(now);
        for source in device.live_sources() {
            scan_all(device, &source);
        }
    }
    settle_all(&mut devices, &mut store, &mut now, seed);

    let first = (records(&devices[0]), library(&devices[0]));
    for (name, (content, deleted)) in &first.0 {
        let held = store.records.get(name);
        assert!(
            held.is_some_and(
                |held| held.deleted == *deleted && record::same_content(&held.content, content)
            ),
            "seed {seed}: the store differs on {name}: {content} {deleted} vs {held:?}"
        );
    }
    for (number, device) in devices.iter().enumerate().skip(1) {
        let other = (records(device), library(device));
        assert_eq!(
            first.0,
            other.0,
            "seed {seed}: records of device {}",
            number + 1
        );
        for (left, right) in first.1.iter().zip(&other.1) {
            assert_eq!(left, right, "seed {seed}: device {}", number + 1);
        }
    }
    for device in &devices {
        let places: BTreeSet<usize> = device.live_sources().iter().map(place_of).collect();
        for place in added.difference(&removed) {
            assert!(
                places.contains(place),
                "seed {seed}: the source {} was lost",
                PLACES[*place]
            );
        }
        assert_eq!(
            places.len(),
            device.live_sources().len(),
            "seed {seed}: a source is there twice"
        );
    }
}

#[test]
fn devices_agree_after_random_histories() {
    let started = Instant::now();
    if let Ok(seed) = std::env::var("VELOX_SYNC_SEED") {
        run(seed.parse().expect("a number"));
        return;
    }
    let mut failed = Vec::new();
    let histories = std::env::var("VELOX_SYNC_HISTORIES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(SEEDS);
    for seed in 1..=histories {
        if std::panic::catch_unwind(|| run(seed)).is_err() {
            failed.push(seed);
        }
    }
    eprintln!("{histories} histories in {:?}", started.elapsed());
    assert!(failed.is_empty(), "failing seeds: {failed:?}");
}
