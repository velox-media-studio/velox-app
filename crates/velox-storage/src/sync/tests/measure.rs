//! Times for a large library, and what recording costs who never syncs.
//!
//! Run with `--ignored --nocapture`.

use super::*;

const TITLES: u64 = 10_000;

fn locators(folder: &str) -> Vec<String> {
    (0..TITLES)
        .map(|n| format!("{folder}/{n:05}.mkv"))
        .collect()
}

/// A source with one recognized movie per file, written straight to the tables.
fn large(number: u32, folder: &str, matched: bool) -> (Device, Vec<u64>) {
    let device = device(number);
    let source = device.add_source("share");
    let names = locators(folder);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let files = device.scan(source.id, &names);
    if matched {
        match_all(&device, &files);
    }
    (device, files)
}

fn match_all(device: &Device, files: &[u64]) {
    let conn = device.db.write_conn().expect("conn");
    let tx = conn.unchecked_transaction().expect("tx");
    for (index, file) in files.iter().enumerate() {
        tx.execute(
            "INSERT INTO movies (title, sort_title, tmdb_id, added_at_epoch_sec)
             VALUES ('m', 'm', ?1, 0)",
            [index as i64 + 1],
        )
        .expect("movie");
        tx.execute(
            "INSERT INTO movie_files (movie_id, file_id, added_at_epoch_sec)
             VALUES (last_insert_rowid(), ?1, 0)",
            [*file as i64],
        )
        .expect("link");
    }
    tx.commit().expect("commit");
}

#[test]
#[ignore = "timing"]
fn ten_thousand_titles() {
    let (a, files) = large(1, "films", true);
    {
        let conn = a.db.write_conn().expect("conn");
        conn.execute(
            "INSERT INTO play_states (file_id, position_ms, duration_ms, updated_at_epoch_sec,
                                      last_played_at_epoch_sec)
             SELECT id, 1000, 600000, 1800000000, 1800000000 FROM files",
            [],
        )
        .expect("states");
    }
    let mut store = Store::default();
    let started = Instant::now();
    let names = a.db.sync_pending_names().expect("pending");
    eprintln!(
        "first records for {} items: {:?}",
        names.len(),
        started.elapsed()
    );
    let started = Instant::now();
    for name in &names {
        let record = a.db.sync_record(name).expect("record").expect("held");
        store.push(&record, START_MS);
    }
    eprintln!("reading them one by one: {:?}", started.elapsed());
    let all = store.since(0);

    let (b, there) = large(2, "films", true);
    let started = Instant::now();
    for batch in all.chunks(400) {
        b.take(batch.to_vec());
    }
    eprintln!("receiving them in batches of 400: {:?}", started.elapsed());
    assert_eq!(
        b.sql::<i64>("SELECT COUNT(*) FROM play_states"),
        TITLES as i64
    );
    assert_eq!(there.len(), files.len());

    // Other file names, so that only a match can find the progress.
    let (c, later) = large(3, "other", false);
    for batch in all.chunks(400) {
        c.take(batch.to_vec());
    }
    assert_eq!(c.sql::<i64>("SELECT COUNT(*) FROM play_states"), 0);
    // Matching all of them in one write, then filling them when it ends.
    let started = Instant::now();
    match_all(&c, &later);
    eprintln!(
        "matching {TITLES} files and filling their progress: {:?}",
        started.elapsed()
    );
    assert_eq!(
        c.sql::<i64>("SELECT COUNT(*) FROM play_states"),
        TITLES as i64
    );
}

/// Compare with the same work on a database without the sync triggers.
#[test]
#[ignore = "timing"]
fn cost_of_recording_for_who_never_syncs() {
    for triggers in [false, true, false, true] {
        // A file on disk, as the app has it.
        let folder =
            std::env::temp_dir().join(format!("velox-sync-cost-{}-{triggers}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        let device = Device {
            db: VeloxDatabase::open(folder.join("library.db")).expect("open"),
            skew_ms: 0,
            position: 0,
        };
        if !triggers {
            let conn = device.db.write_conn().expect("conn");
            let names: Vec<String> = {
                let mut statement = conn
                    .prepare(
                        "SELECT name FROM sqlite_master
                         WHERE type = 'trigger' AND name LIKE 'trg_sync_%'",
                    )
                    .expect("prepare");
                let rows = statement.query_map([], |row| row.get(0)).expect("query");
                rows.collect::<Result<_, _>>().expect("names")
            };
            assert!(names.len() > 20);
            for name in names {
                conn.execute_batch(&format!("DROP TRIGGER {name}"))
                    .expect("drop");
            }
        }
        let source = device.add_source("share");
        let names = locators("films");
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let started = Instant::now();
        let files = device.scan(source.id, &names);
        let scan = started.elapsed();
        let started = Instant::now();
        for round in 0..2_000u64 {
            let file = files[(round % 20) as usize];
            device
                .db
                .save_play_state(file, round, 600_000, false, 1_800_000_000)
                .expect("save");
        }
        let save = started.elapsed() / 2_000;
        eprintln!("triggers {triggers}: scan of {TITLES} files {scan:?}, one save {save:?}");
        drop(device);
        std::fs::remove_dir_all(&folder).expect("clean up");
    }
}
