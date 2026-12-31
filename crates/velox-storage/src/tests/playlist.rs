//! Playlist rules: which entries a show and a movie make, and which file each
//! one plays.

use super::*;
use crate::{choose_playlist_file, PlaylistFile, PlaylistShow};

/// Sources 1 and 2, one show and one movie, filled by hand so that each test
/// states exactly which files exist.
fn library(sql: &str) -> TestDb {
    let t = TestDb::new();
    t.inner()
        .write_conn()
        .expect("write conn")
        .execute_batch(&format!(
            "BEGIN;
             INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
             VALUES (1, 'local', 'First', '/first', 1, 0), (2, 'local', 'Second', '/second', 1, 0);
             INSERT INTO shows (id, title, sort_title, sort_key, added_at_epoch_sec)
             VALUES (1, 'Harbour Lights', 'harbour lights', 'h harbour lights', 0);
             INSERT INTO seasons (id, show_id, season_number) VALUES (10, 1, 0), (11, 1, 1), (12, 1, 2);
             INSERT INTO movies (id, title, sort_title, sort_key, added_at_epoch_sec)
             VALUES (1, 'Paper Kite', 'paper kite', 'p paper kite', 0),
                    (2, 'Other Kite', 'other kite', 'o other kite', 0);
             {sql}
             COMMIT;"
        ))
        .expect("fill");
    t
}

fn file(id: u64, source: u64, folder: &str, height: u32) -> String {
    let path = if folder.is_empty() {
        format!("{id}.mkv")
    } else {
        format!("{folder}/{id}.mkv")
    };
    format!(
        "INSERT INTO files (id, source_id, locator, folder, size_bytes, duration_ms, width,
                            height, first_seen_at_epoch_sec, in_library)
         VALUES ({id}, {source}, '{path}', '{folder}', 1000, 600000, {}, {height}, 0, 1);",
        height * 16 / 9
    )
}

fn episode(id: u64, season: u32, number: u32, files: &[u64]) -> String {
    let mut sql = format!(
        "INSERT INTO episodes (id, show_id, season_id, season_number, episode_number,
                               title, added_at_epoch_sec)
         VALUES ({id}, 1, {}, {season}, {number}, 'Episode {id}', 0);",
        10 + season
    );
    for file in files {
        sql.push_str(&format!(
            "INSERT INTO episode_files (file_id, episode_id) VALUES ({file}, {id});"
        ));
    }
    sql
}

fn movie_file(file: u64, movie: u64, part: &str) -> String {
    format!(
        "INSERT INTO movie_files (file_id, movie_id, part, added_at_epoch_sec)
         VALUES ({file}, {movie}, {part}, 0);"
    )
}

fn numbers(show: &PlaylistShow, entries: &[Vec<usize>]) -> Vec<Vec<(u32, u32)>> {
    entries
        .iter()
        .map(|entry| {
            entry
                .iter()
                .map(|&index| {
                    let episode = &show.episodes[index];
                    (episode.season_number, episode.episode_number)
                })
                .collect()
        })
        .collect()
}

fn ids(files: &[&PlaylistFile]) -> Vec<u64> {
    files.iter().map(|file| file.file_id).collect()
}

#[test]
fn a_show_runs_across_seasons_and_keeps_specials_apart() {
    let _serial = serial_test_guard();
    let sql = [
        file(1, 1, "s", 1080),
        file(2, 1, "s", 1080),
        file(3, 1, "s", 1080),
        file(4, 1, "s", 1080),
        file(5, 1, "s", 1080),
        episode(100, 0, 1, &[5]),
        episode(101, 1, 1, &[1]),
        // Nothing to play: left out.
        episode(102, 1, 2, &[]),
        // One file holds two episodes.
        episode(103, 1, 3, &[2]),
        episode(104, 1, 4, &[2]),
        episode(201, 2, 1, &[3]),
        episode(202, 2, 3, &[4]),
    ]
    .concat();
    let t = library(&sql);

    let show = t.inner().playlist_show(101).unwrap().unwrap();
    let entries = show.entries(101, None);
    assert_eq!(
        numbers(&show, &entries),
        vec![
            vec![(1, 1)],
            vec![(1, 3), (1, 4)],
            vec![(2, 1)],
            vec![(2, 3)],
        ]
    );
    // Starting on the second half keeps the file one entry.
    let second_half = show.entries(104, Some(2));
    assert_eq!(second_half, entries);

    let specials = t.inner().playlist_show(100).unwrap().unwrap();
    assert_eq!(
        numbers(&specials, &specials.entries(100, None)),
        vec![vec![(0, 1)]]
    );
    assert!(t.inner().playlist_show(999).unwrap().is_none());
}

#[test]
fn later_entries_follow_the_started_version() {
    let _serial = serial_test_guard();
    let sql = [
        // Episode 1 in three versions; the last is the one started.
        file(1, 1, "a", 2160),
        file(2, 1, "a", 720),
        file(3, 2, "b", 720),
        episode(101, 1, 1, &[1, 2, 3]),
        // Same source, folder and resolution.
        file(10, 1, "a", 2160),
        file(11, 1, "a", 720),
        file(12, 2, "b", 720),
        episode(102, 1, 2, &[10, 11, 12]),
        // Same source and resolution.
        file(20, 1, "c", 2160),
        file(21, 1, "c", 720),
        file(22, 2, "b", 720),
        episode(103, 1, 3, &[20, 21, 22]),
        // Same source.
        file(30, 1, "c", 1080),
        file(31, 2, "b", 720),
        episode(104, 1, 4, &[30, 31]),
        // Nothing from that source: the usual choice, the sharpest.
        file(40, 2, "b", 720),
        file(41, 2, "b", 2160),
        episode(105, 1, 5, &[40, 41]),
    ]
    .concat();
    let t = library(&sql);
    let db = t.inner();

    let show = db.playlist_show(101).unwrap().unwrap();
    let like = show.episodes[0]
        .files
        .iter()
        .find(|file| file.file_id == 3)
        .unwrap()
        .profile();
    let chosen: Vec<u64> = (101..=105)
        .map(|id| {
            choose_playlist_file(&show.entry_files(&[id]), Some(&like))
                .unwrap()
                .file_id
        })
        .collect();
    assert_eq!(chosen, vec![3, 12, 22, 31, 40]);

    let started_in_a = show.episodes[0]
        .files
        .iter()
        .find(|file| file.file_id == 2)
        .unwrap()
        .profile();
    let chosen: Vec<u64> = (101..=105)
        .map(|id| {
            choose_playlist_file(&show.entry_files(&[id]), Some(&started_in_a))
                .unwrap()
                .file_id
        })
        .collect();
    assert_eq!(chosen, vec![2, 11, 21, 30, 41]);

    // The started source going offline moves to a version that is online.
    db.write_conn()
        .unwrap()
        .execute("UPDATE sources SET available = 0 WHERE id = 1", [])
        .unwrap();
    let show = db.playlist_show(101).unwrap().unwrap();
    let file = choose_playlist_file(&show.entry_files(&[102]), Some(&started_in_a)).unwrap();
    assert_eq!(file.file_id, 12);
    assert!(file.source_available());
}

#[test]
fn an_entry_plays_only_files_that_hold_the_same_episodes() {
    let _serial = serial_test_guard();
    let sql = [
        file(1, 1, "s", 1080),
        file(2, 1, "s", 720),
        file(3, 1, "s", 720),
        episode(101, 1, 1, &[1, 2]),
        episode(102, 1, 2, &[1, 3]),
    ]
    .concat();
    let t = library(&sql);
    let show = t.inner().playlist_show(101).unwrap().unwrap();
    assert_eq!(ids(&show.entry_files(&[101, 102])), vec![1]);
    assert_eq!(ids(&show.entry_files(&[101])), vec![2]);
    assert_eq!(ids(&show.entry_files(&[102])), vec![3]);
    // Started on the single-episode versions, the episodes stay apart.
    assert_eq!(show.entries(101, Some(2)), vec![vec![0], vec![1]]);
    assert_eq!(show.entries(101, Some(1)), vec![vec![0, 1]]);
}

#[test]
fn a_split_movie_lists_its_parts_and_the_extras_beside_it() {
    let _serial = serial_test_guard();
    let sql = [
        file(1, 1, "kite", 1080),
        file(2, 1, "kite", 1080),
        file(3, 1, "kite2", 720),
        file(4, 1, "kite2", 720),
        // A whole cut of the same film.
        file(5, 1, "whole", 2160),
        movie_file(2, 1, "2"),
        movie_file(1, 1, "1"),
        movie_file(3, 1, "1"),
        movie_file(4, 1, "2"),
        movie_file(5, 1, "NULL"),
        file(8, 1, "kite", 720),
        file(9, 1, "kite", 720),
        "UPDATE files SET locator = 'kite/making of 10.mkv' WHERE id = 8;
         UPDATE files SET locator = 'kite/making of 2.mkv' WHERE id = 9;"
            .to_string(),
    ]
    .concat();
    let t = library(&sql);
    let db = t.inner();

    let movie = db.playlist_movie(1).unwrap().unwrap();
    assert_eq!(movie.parts(2), vec![Some(1), Some(2)]);
    assert_eq!(movie.parts(5), vec![None]);
    assert_eq!(ids(&movie.part_files(Some(2))), vec![2, 4]);
    assert_eq!(ids(&movie.part_files(None)), vec![5]);

    let extras = db.playlist_extras(1, 1, "kite").unwrap();
    let listed = |extras: &[(PlaylistFile, Option<u64>)]| {
        let ids = extras.iter().map(|(file, movie)| (file.file_id, *movie));
        ids.collect::<Vec<_>>()
    };
    assert_eq!(
        listed(&extras),
        [(9, None), (8, None)],
        "natural order of names"
    );

    // Another film in the folder is listed with its movie.
    db.write_conn()
        .unwrap()
        .execute_batch(&movie_file(9, 2, "NULL"))
        .unwrap();
    let extras = db.playlist_extras(1, 1, "kite").unwrap();
    assert_eq!(listed(&extras), [(9, Some(2)), (8, None)]);
}

#[test]
fn parts_of_equal_length_keep_their_own_resume_positions() {
    let _serial = serial_test_guard();
    let sql = [
        file(1, 1, "kite", 1080),
        file(2, 1, "kite", 1080),
        file(3, 1, "other", 720),
        movie_file(1, 1, "1"),
        movie_file(2, 1, "2"),
        movie_file(3, 1, "1"),
    ]
    .concat();
    let t = library(&sql);
    let db = t.inner();
    db.save_play_state(1, 200_000, 600_000, false, 5).unwrap();
    let positions = db.playlist_positions(&[1, 2, 3]).unwrap();
    assert_eq!(positions.get(&1), Some(&200_000));
    assert_eq!(positions.get(&2), None);
    // The other version of the same part still follows.
    assert_eq!(positions.get(&3), Some(&200_000));
}

#[test]
fn a_show_of_1200_episodes_is_listed_within_50ms() {
    let _serial = serial_test_guard();
    let t = library(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 1199)
         INSERT INTO files (id, source_id, locator, folder, size_bytes, duration_ms, width,
                            height, first_seen_at_epoch_sec, in_library)
         SELECT i + 1, 1, 'show/' || (i + 1) || '.mkv', 'show', 1000, 1500000, 1920, 1080, 0, 1
         FROM n;
         INSERT INTO episodes (id, show_id, season_id, season_number, episode_number,
                               title, added_at_epoch_sec)
         SELECT id, 1, 11, 1, id, 'episode', 0 FROM files;
         INSERT INTO episode_files (file_id, episode_id) SELECT id, id FROM files;",
    );
    // CPU time of this thread ignores a busy machine.
    let start = velox_test_support::thread_cpu_time();
    let show = t.inner().playlist_show(600).unwrap().unwrap();
    let entries = show.entries(600, Some(600));
    let ms = (velox_test_support::thread_cpu_time() - start).as_secs_f64() * 1_000.0;
    println!("playlist of 1200 episodes: {ms:.1} ms");
    assert_eq!(entries.len(), 1200);
    assert!(ms < 50.0, "{ms:.1} ms");
}
