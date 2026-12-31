use super::*;
use rusqlite::params;
use std::collections::HashMap;
use std::time::Instant;
use velox_model::library::{
    resolution_bucket, FolderKind, ImageKind, LibraryFolderRule, MediaRef, PlayActionKind,
    ResolutionBucket, TrackKind,
};

fn episode_id_by_number(db: &VeloxDatabase, show_id: u64, season: u32, number: u32) -> u64 {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT id FROM episodes
             WHERE show_id = ?1 AND season_number = ?2 AND episode_number = ?3",
            params![show_id as i64, season as i64, number as i64],
            |row| row.get::<_, i64>(0),
        )
        .expect("episode id") as u64
}

fn revision(db: &VeloxDatabase) -> u64 {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT revision FROM library_revision WHERE id = 0",
            [],
            |row| row.get(0),
        )
        .expect("revision")
}

fn check_revision(db: &VeloxDatabase, name: &str, expected: bool, f: impl FnOnce()) {
    let before = revision(db);
    f();
    let after = revision(db);
    let expected_after = before + u64::from(expected);
    assert_eq!(after, expected_after, "revision after {name}");
}

fn in_library(db: &VeloxDatabase, locator: &str) -> bool {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT in_library FROM files WHERE locator = ?1",
            params![locator],
            |row| row.get::<_, i64>(0),
        )
        .expect("in_library")
        != 0
}

#[test]
fn colon_paths_are_allowed_except_leading_drive_prefix() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "colon-paths");
    for good in [
        "Ko:Tide/Episode 1.mkv",
        "Harbor: Unlikely (1996).mkv",
        "Movies/Ko：从潮汐开始的海岛生活.mkv",
    ] {
        db.register_file(source.id, good)
            .expect("colon path allowed");
    }
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("Harbor: Unlikely (1996).mkv", file_meta(100)),
            scanned("Ko:Tide/s01e01.mkv", file_meta(100)),
        ],
    );
    assert_eq!(batch.new_file_ids.len(), 2);
    assert!(batch.skipped.is_empty());
    for bad in ["C:drive.mkv", "D:/drive.mkv", "z:relative.mkv"] {
        assert!(matches!(
            db.register_file(source.id, bad),
            Err(StorageError::InvalidData(_))
        ));
    }
    let files = db.list_folder(source.id, "Ko:Tide").expect("colon folder");
    assert_eq!(files.len(), 2);
}

#[test]
fn scan_batch_skips_invalid_paths_and_reports_them() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "skip-batch");
    let session = db.begin_scan(source.id).expect("scan");
    let result = db
        .write_scan_batch(
            session.id,
            &[
                scanned("good/a.mkv", file_meta(100)),
                ScannedFile {
                    locator: "/absolute/b.mkv".to_string(),
                    size_bytes: 1,
                    modified_at_epoch_sec: Some(1),
                    etag: None,
                },
                scanned("good/b.mkv", file_meta(100)),
                ScannedFile {
                    locator: "C:drive.mkv".to_string(),
                    size_bytes: 1,
                    modified_at_epoch_sec: Some(1),
                    etag: None,
                },
                ScannedFile {
                    locator: "../escape.mkv".to_string(),
                    size_bytes: 1,
                    modified_at_epoch_sec: Some(1),
                    etag: None,
                },
            ],
        )
        .expect("batch");
    assert_eq!(result.new_file_ids.len(), 2);
    assert_eq!(result.skipped.len(), 3);
    assert_eq!(result.skipped[0].locator, "/absolute/b.mkv");
    assert!(!result.skipped[0].reason.is_empty());
    assert!(result
        .skipped
        .iter()
        .any(|item| item.locator == "C:drive.mkv"));
    let finish = db.finish_scan(session.id, false, &[]).expect("finish");
    assert_eq!(finish.files_seen, 2);
    let files = db.list_folder(source.id, "good").expect("folder");
    assert_eq!(files.len(), 2);
}

#[test]
fn root_folder_uses_folder_column_index_and_is_fast() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "root-folder");
    {
        let mut conn = db.write_conn().expect("write");
        let tx = conn.transaction().expect("tx");
        tx.execute(
            "INSERT INTO sources (kind, name, address, options, sort_order, available, created_at_epoch_sec)
             VALUES ('local', 'direct', '/direct', '', 1, 1, 1)",
            [],
        )
        .expect("direct source");
        let direct_id = tx.last_insert_rowid();
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO files (
                        source_id, locator, folder, size_bytes, modified_at_epoch_sec, etag,
                        first_seen_at_epoch_sec, seen_in_scan, probed, in_library
                     ) VALUES (?1, ?2, ?3, 1, 1, ?4, 1, 1, 0, 1)",
                )
                .expect("stmt");
            for i in 0..20_000_i64 {
                stmt.execute(params![
                    direct_id,
                    format!("nested/dir/file_{i:05}.mkv"),
                    "nested/dir".to_string(),
                    format!("e{i}"),
                ])
                .expect("nested");
            }
            for i in 0..30_i64 {
                stmt.execute(params![
                    direct_id,
                    format!("root_{i:02}.mkv"),
                    "".to_string(),
                    format!("r{i}"),
                ])
                .expect("root");
            }
        }
        tx.commit().expect("commit");
    }
    let direct_id = source_id_by_name(db, "direct");
    let start = Instant::now();
    let files = db.list_folder(direct_id, "").expect("root");
    let ms = start.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(files.len(), 30);
    let limit = if std::env::var_os("CI").is_some() {
        50.0
    } else {
        10.0
    };
    assert!(ms <= limit, "root folder took {ms:.2} ms");
    let plan = explain_plan(
        db,
        crate::folder::FOLDER_FILES_SQL,
        &[
            rusqlite::types::Value::Integer(direct_id as i64),
            rusqlite::types::Value::Text(String::new()),
        ],
    );
    assert!(
        plan.iter().any(|line| line.contains("idx_files_folder")),
        "root folder plan: {plan:?}"
    );
    let _ = source;
}

#[test]
fn revision_bumps_only_for_visible_library_writes() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let mut created_source = None;
    check_revision(db, "create_source", true, || {
        created_source = Some(create_source(db, "rev-a"));
    });
    let source_a = created_source.unwrap();
    let mut source_b = None;
    check_revision(db, "create_source b", true, || {
        source_b = Some(create_source(db, "rev-b"));
    });
    let source_b = source_b.unwrap();
    let same_input = SourceInput {
        kind: source_a.kind,
        name: source_a.name.clone(),
        address: source_a.address.clone(),
        options: source_a.options.clone(),
        credential_ref: source_a.credential_ref.clone(),
    };
    check_revision(db, "update_source same", false, || {
        db.update_source(source_a.id, &same_input)
            .expect("same update");
    });
    let mut changed_input = same_input.clone();
    changed_input.name = "rev-a-renamed".to_string();
    check_revision(db, "update_source changed", true, || {
        db.update_source(source_a.id, &changed_input)
            .expect("changed update");
    });
    check_revision(db, "reorder_sources same", false, || {
        db.reorder_sources(&[source_a.id, source_b.id])
            .expect("same");
    });
    check_revision(db, "reorder_sources changed", true, || {
        db.reorder_sources(&[source_b.id, source_a.id])
            .expect("changed");
    });
    check_revision(db, "set_source_available same", false, || {
        db.set_source_available(source_a.id, true).expect("same");
    });
    check_revision(db, "set_source_available changed", true, || {
        db.set_source_available(source_a.id, false).expect("off");
    });
    check_revision(db, "set_source_available restore", true, || {
        db.set_source_available(source_a.id, true).expect("on");
    });
    let existing_registered = db.register_file(source_a.id, "rev/registered.mkv").unwrap();
    check_revision(db, "register_file existing", false, || {
        db.register_file(source_a.id, "rev/registered.mkv").unwrap();
    });
    let mut new_registered = None;
    check_revision(db, "register_file new", true, || {
        new_registered = Some(db.register_file(source_a.id, "rev/new.mkv").unwrap());
    });
    let _ = (existing_registered, new_registered);

    let mut scan_a = None;
    check_revision(db, "begin_scan", false, || {
        scan_a = Some(db.begin_scan(source_a.id).expect("begin"));
    });
    let scan_a = scan_a.unwrap();
    let mut file1 = 0;
    check_revision(db, "write_scan_batch new", true, || {
        let result = db
            .write_scan_batch(scan_a.id, &[scanned("rev/movie.mkv", file_meta(1_000))])
            .expect("new batch");
        file1 = result.new_file_ids[0];
    });
    check_revision(db, "write_scan_batch unchanged", false, || {
        db.write_scan_batch(scan_a.id, &[scanned("rev/movie.mkv", file_meta(1_000))])
            .expect("unchanged");
    });
    check_revision(db, "write_scan_batch changed", true, || {
        db.write_scan_batch(scan_a.id, &[scanned("rev/movie.mkv", file_meta(2_000))])
            .expect("changed");
    });
    let mut file2 = 0;
    check_revision(db, "write_scan_batch new2", true, || {
        let result = db
            .write_scan_batch(scan_a.id, &[scanned("rev/episode.mkv", file_meta(1_000))])
            .expect("new2");
        file2 = result.new_file_ids[0];
    });
    let probe = probe_meta(1920, 1080, HdrFormat::Sdr);
    check_revision(db, "write_file_probe", true, || {
        db.write_file_probe(file1, &probe).expect("probe");
    });
    check_revision(db, "write_file_probe same", false, || {
        db.write_file_probe(file1, &probe).expect("probe same");
    });
    check_revision(db, "finish_scan", true, || {
        db.finish_scan(scan_a.id, false, &[]).expect("finish");
    });
    let abort_scan = db.begin_scan(source_b.id).expect("abort begin");
    check_revision(db, "abort_scan", true, || {
        db.abort_scan(abort_scan.id).expect("abort");
    });
    let cancel_scan = db.begin_scan(source_b.id).expect("cancel begin");
    check_revision(db, "cancel_scan", true, || {
        db.cancel_scan(cancel_scan.id).expect("cancel");
    });
    let fail_scan = db.begin_scan(source_b.id).expect("fail begin");
    check_revision(db, "fail_scan", true, || {
        db.fail_scan(fail_scan.id, "offline").expect("fail");
    });

    let movie = db
        .test_write_movie_scrape(&[file1], &movie_scrape("Rev Movie", Some(9_001)))
        .expect("movie");
    check_revision(db, "write_movie_match no item", false, || {
        let outcome = db
            .write_movie_match(
                &[],
                &movie_scrape("No Such Movie", Some(9_999_999)),
                MatchOrigin::Auto,
            )
            .expect("empty match");
        assert!(outcome.item.is_none());
    });
    // write_movie_match through the public API with a new file.
    let file_for_match = db.register_file(source_a.id, "rev/match.mkv").unwrap();
    check_revision(db, "write_movie_match", true, || {
        db.write_movie_match(
            &[file_for_match],
            &movie_scrape("Rev New Movie", Some(9_002)),
            MatchOrigin::Auto,
        )
        .expect("match movie");
    });
    let show = db
        .test_write_show_scrape(&show_scrape("Rev Show", Some(9_101)))
        .expect("show");
    check_revision(db, "write_show_match no item", false, || {
        let outcome = db
            .write_show_match(
                &[],
                &show_scrape("No Such Show", Some(9_999_998)),
                MatchOrigin::Auto,
            )
            .expect("empty show match");
        assert!(outcome.item.is_none());
    });
    check_revision(db, "write_show_match", true, || {
        db.write_show_match(
            &[ShowFile {
                file_id: file2,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Rev New Show", Some(9_102)),
            MatchOrigin::Auto,
        )
        .expect("match show");
    });
    check_revision(db, "write_season_scrape new", true, || {
        db.write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 2,
                title: Some("Two".to_string()),
                overview: None,
                images: Vec::new(),
            },
        )
        .expect("season");
    });
    check_revision(db, "write_season_scrape same", false, || {
        db.write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 2,
                title: Some("Two".to_string()),
                overview: None,
                images: Vec::new(),
            },
        )
        .expect("season same");
    });
    let episode = db
        .write_episode_scrape(show.id, 1, &episode_scrape(1, "Episode One", Some(9_201)))
        .expect("episode scrape");
    check_revision(db, "write_episode_scrape same", false, || {
        db.write_episode_scrape(show.id, 1, &episode_scrape(1, "Episode One", Some(9_201)))
            .expect("episode same");
    });
    db.link_files(
        &[file2],
        &FileTarget::Episodes(vec![episode.id]),
        MatchOrigin::Auto,
    )
    .expect("link rev episode");
    check_revision(db, "upsert_person new", true, || {
        db.upsert_person(&PersonInput {
            name: "Revision Person".to_string(),
            tmdb_id: Some(7_777),
            imdb_id: None,
        })
        .expect("person");
    });
    check_revision(db, "upsert_person same", false, || {
        db.upsert_person(&PersonInput {
            name: "Revision Person".to_string(),
            tmdb_id: Some(7_777),
            imdb_id: None,
        })
        .expect("person same");
    });

    check_revision(db, "link_files empty", false, || {
        db.link_files(&[], &FileTarget::Movie(movie.id), MatchOrigin::Manual)
            .expect("empty link");
    });
    let _ = db.register_file(source_a.id, "rev/link.mkv").unwrap();
    let link_file = db.register_file(source_a.id, "rev/link2.mkv").unwrap();
    check_revision(db, "link_files", true, || {
        db.link_files(
            &[link_file],
            &FileTarget::Movie(movie.id),
            MatchOrigin::Manual,
        )
        .expect("link");
    });
    check_revision(db, "link_files same", false, || {
        db.link_files(
            &[link_file],
            &FileTarget::Movie(movie.id),
            MatchOrigin::Manual,
        )
        .expect("link same");
    });
    check_revision(db, "split_movie", true, || {
        db.split_movie(movie.id, &[link_file], "Split Rev", Some(2020))
            .expect("split");
    });
    check_revision(db, "restore_auto_match empty", false, || {
        db.restore_auto_match(&[]).expect("restore empty");
    });
    check_revision(db, "restore_auto_match", true, || {
        db.restore_auto_match(&[link_file]).expect("restore");
    });
    check_revision(db, "restore_auto_match same", false, || {
        db.restore_auto_match(&[link_file]).expect("restore same");
    });
    let pending = db.register_file(source_a.id, "rev/pending.mkv").unwrap();
    check_revision(db, "mark_match_attempted", true, || {
        db.mark_match_attempted(&[pending]).expect("attempted");
    });
    check_revision(db, "mark_match_attempted same", false, || {
        db.mark_match_attempted(&[pending]).expect("attempted same");
    });

    let mut poster = None;
    check_revision(db, "save_image new", true, || {
        poster = Some(
            db.save_image(
                MediaRef::Movie(movie.id),
                &ImageInput {
                    kind: ImageKind::Poster,
                    remote_url: Some("https://example.invalid/rev-poster.jpg".to_string()),
                    local_path: None,
                    width: Some(300),
                    height: Some(450),
                    size_bytes: 100,
                    last_used_at_epoch_sec: Some(1),
                },
            )
            .expect("poster"),
        );
    });
    let poster = poster.unwrap();
    check_revision(db, "save_image same no local", false, || {
        db.save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/rev-poster.jpg".to_string()),
                local_path: None,
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(2),
            },
        )
        .expect("same image");
    });
    check_revision(db, "save_image local added", true, || {
        db.save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/rev-poster.jpg".to_string()),
                local_path: Some("cache/rev.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(3),
            },
        )
        .expect("local added");
    });
    check_revision(db, "save_image local changed", false, || {
        db.save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/rev-poster.jpg".to_string()),
                local_path: Some("cache/rev2.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 110,
                last_used_at_epoch_sec: Some(4),
            },
        )
        .expect("local changed");
    });
    check_revision(db, "touch_image", false, || {
        db.touch_image(poster.id, 500).expect("touch");
    });
    check_revision(db, "save_pause_frame", true, || {
        db.save_pause_frame(file1, "cache/rev-pause.jpg", Some(640), Some(360), 50)
            .expect("pause");
    });
    check_revision(db, "evict_images", false, || {
        db.evict_images(0).expect("evict");
    });

    check_revision(db, "save_play_state", true, || {
        db.save_play_state(file1, 120_000, 600_000, false, 100)
            .expect("play");
    });
    check_revision(db, "save_play_state same", false, || {
        db.save_play_state(file1, 120_000, 600_000, false, 100)
            .expect("play same");
    });
    check_revision(db, "save_track_preference", false, || {
        db.save_track_preference(&TrackPreference {
            scope_id: "rev-scope".to_string(),
            preferred_audio_lang: Some("eng".to_string()),
            preferred_audio_track_id: Some(1),
            preferred_subtitle_lang: None,
            preferred_subtitle_track_id: None,
            preferred_subtitle_lang_2: None,
            preferred_subtitle_track_id_2: None,
            subtitles_enabled: true,
        })
        .expect("pref");
    });
    check_revision(db, "delete_track_preference", false, || {
        assert!(db
            .delete_track_preference("rev-scope")
            .expect("delete pref"));
    });
    check_revision(db, "set_setting", false, || {
        db.set_setting("rev-key", "value").expect("setting");
    });
    check_revision(db, "delete_setting", false, || {
        assert!(db.delete_setting("rev-key").expect("delete setting"));
    });

    check_revision(db, "mark_file_watched", true, || {
        db.mark_file_watched(file1, true).expect("mark file");
    });
    check_revision(db, "mark_file_watched false", true, || {
        db.mark_file_watched(file1, false).expect("unmark file");
    });
    check_revision(db, "mark_file_watched false no state", false, || {
        db.mark_file_watched(file1, false).expect("unmark missing");
    });
    check_revision(db, "mark_movie_watched", true, || {
        db.mark_movie_watched(movie.id, true).expect("mark movie");
    });
    check_revision(db, "mark_movie_watched false", true, || {
        db.mark_movie_watched(movie.id, false)
            .expect("unmark movie");
    });
    let show_episode = episode_id_by_number(db, show.id, 1, 1);
    check_revision(db, "mark_episode_watched", true, || {
        db.mark_episode_watched(show_episode, true)
            .expect("mark ep");
    });
    check_revision(db, "mark_episode_watched false", true, || {
        db.mark_episode_watched(show_episode, false)
            .expect("unmark ep");
    });
    check_revision(db, "mark_season_watched", true, || {
        db.mark_season_watched(show.id, 1, true)
            .expect("mark season");
    });
    check_revision(db, "mark_season_watched false", true, || {
        db.mark_season_watched(show.id, 1, false)
            .expect("unmark season");
    });
    check_revision(db, "mark_show_watched", true, || {
        db.mark_show_watched(show.id, true).expect("mark show");
    });
    check_revision(db, "mark_show_watched false", true, || {
        db.mark_show_watched(show.id, false).expect("unmark show");
    });
    let ep2 = add_episode(db, show.id, 1, 2, "Second", &[pending]);
    let before_change = revision(db);
    let change = db
        .mark_episodes_before_watched(show.id, 1, 2)
        .expect("before watched");
    assert_eq!(
        revision(db),
        before_change + 1,
        "mark_episodes_before_watched"
    );
    check_revision(db, "mark_episodes_before_watched no-op", false, || {
        db.mark_episodes_before_watched(show.id, 1, 2)
            .expect("before watched again");
    });
    check_revision(db, "undo_watched_change", true, || {
        db.undo_watched_change(&change).expect("undo");
    });
    check_revision(db, "undo_watched_change same", false, || {
        db.undo_watched_change(&change).expect("undo same");
    });
    let _ = ep2;

    check_revision(db, "set_library_folders", true, || {
        db.set_library_folders(
            source_a.id,
            &[LibraryFolderRule {
                path: "rev".to_string(),
                included: false,
                kind: FolderKind::Movie,
            }],
        )
        .expect("rules");
    });
    check_revision(db, "set_library_folders same", false, || {
        db.set_library_folders(
            source_a.id,
            &[LibraryFolderRule {
                path: "rev".to_string(),
                included: false,
                kind: FolderKind::Movie,
            }],
        )
        .expect("rules same");
    });
    check_revision(db, "set_folder_in_library same", false, || {
        db.set_folder_in_library(source_a.id, "rev", false, FolderKind::Movie)
            .expect("folder same");
    });
    check_revision(db, "set_folder_in_library changed", true, || {
        db.set_folder_in_library(source_a.id, "rev", true, FolderKind::Movie)
            .expect("folder changed");
    });
    check_revision(db, "pin_folder", true, || {
        db.pin_folder(source_a.id, "rev").expect("pin");
    });
    check_revision(db, "pin_folder same", false, || {
        db.pin_folder(source_a.id, "rev").expect("pin same");
    });
    check_revision(db, "unpin_folder", true, || {
        assert!(db.unpin_folder(source_a.id, "rev").expect("unpin"));
    });
    check_revision(db, "unpin_folder missing", false, || {
        assert!(!db.unpin_folder(source_a.id, "rev").expect("unpin missing"));
    });

    check_revision(db, "remove_source", true, || {
        db.remove_source(source_b.id).expect("remove");
    });
    check_revision(db, "purge_source", true, || {
        assert!(db.purge_source(source_b.id).expect("purge"));
    });
}

#[test]
fn image_eviction_uses_latest_use_of_shared_path() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let shared_a = db
        .save_image(
            MediaRef::Movie(1),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/a.jpg".to_string()),
                local_path: Some("cache/shared.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(10),
            },
        )
        .expect("shared a");
    let shared_b = db
        .save_image(
            MediaRef::Movie(2),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/b.jpg".to_string()),
                local_path: Some("cache/shared.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(500),
            },
        )
        .expect("shared b");
    let older = db
        .save_image(
            MediaRef::Movie(3),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/c.jpg".to_string()),
                local_path: Some("cache/older.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 100,
                last_used_at_epoch_sec: Some(100),
            },
        )
        .expect("older");
    let result = db.evict_images(100).expect("evict");
    assert_eq!(result.evicted.len(), 1);
    assert_eq!(result.evicted[0].id, older.id);
    assert!(db
        .get_image(shared_a.id)
        .expect("a")
        .expect("a row")
        .local_path
        .is_some());
    assert!(db
        .get_image(shared_b.id)
        .expect("b")
        .expect("b row")
        .local_path
        .is_some());
}

#[test]
fn save_pause_frame_replaces_single_frame_and_returns_old_path() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "pause-replace");
    let batch = scan_files(db, source.id, &[scanned("p.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let rejected = db.save_image(
        MediaRef::File(file_id),
        &ImageInput {
            kind: ImageKind::PauseFrame,
            remote_url: None,
            local_path: Some("cache/direct.jpg".to_string()),
            width: None,
            height: None,
            size_bytes: 10,
            last_used_at_epoch_sec: None,
        },
    );
    assert!(matches!(rejected, Err(StorageError::InvalidData(_))));
    assert_eq!(
        db.save_pause_frame(file_id, "cache/first.jpg", Some(640), Some(360), 10)
            .expect("first"),
        None
    );
    assert_eq!(
        db.save_pause_frame(file_id, "cache/second.jpg", Some(640), Some(360), 20)
            .expect("second"),
        Some("cache/first.jpg".to_string())
    );
    assert_eq!(
        db.save_pause_frame(file_id, "cache/second.jpg", Some(640), Some(360), 20)
            .expect("same"),
        None
    );
    let images = db.list_images(MediaRef::File(file_id)).expect("images");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].local_path.as_deref(), Some("cache/second.jpg"));
    assert!(images[0].user_generated);
    let _ = db
        .save_pause_frame(file_id, "Ko:Tide/pause.jpg", Some(640), Some(360), 30)
        .expect("colon path pause");
}

#[test]
fn keyword_symbols_do_not_match_everything() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "keyword-symbols");
    for (index, title) in ["Alpha", "Beta", "!!!"].iter().enumerate() {
        let file = db
            .register_file(source.id, &format!("k/{index}.mkv"))
            .expect("file");
        db.link_files(&[file], &FileTarget::None, MatchOrigin::Manual)
            .expect("detach");
        let _ = file;
        db.test_write_movie_scrape(&[], &movie_scrape(title, Some(8_000 + index as u64)))
            .expect("movie");
    }
    for keyword in ["%", "_", "%%", "__"] {
        let page = db
            .get_library_page(&LibraryQuery {
                filter: LibraryFilter {
                    keyword: Some(keyword.to_string()),
                    ..Default::default()
                },
                ..Default::default()
            })
            .expect("page");
        assert_eq!(page.total, 0, "keyword {keyword:?} matched too much");
        let results = db.find(keyword, 10).expect("search");
        assert!(
            results.media.is_empty(),
            "search {keyword:?} matched too much"
        );
    }
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                keyword: Some("!!!".to_string()),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("symbol page");
    assert_eq!(page.total, 0);
}

#[test]
fn url_source_without_host_is_rejected_even_with_username() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    for (kind, address) in [
        (SourceKind::Smb, "smb://user@/share"),
        (SourceKind::Webdav, "webdav://user@/share"),
        (SourceKind::Jellyfin, "https://user@/server"),
        (SourceKind::Emby, "emby://user@/server"),
        (SourceKind::Plex, "https://user@/server"),
    ] {
        let input = SourceInput {
            kind,
            name: "no-host".to_string(),
            address: address.to_string(),
            options: String::new(),
            credential_ref: None,
        };
        assert!(
            matches!(db.create_source(&input), Err(StorageError::InvalidData(_))),
            "expected host rejection for {address}"
        );
    }
}

#[test]
fn save_play_state_completed_marks_watched_without_duration() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "completed");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("zero.mkv", file_meta(100)),
            scanned("long.mkv", file_meta(100)),
        ],
    );
    let zero = batch.new_file_ids[0];
    let long = batch.new_file_ids[1];
    assert!(db
        .save_play_state(zero, 10_000, 0, true, 50)
        .expect("completed zero"));
    let state = db.get_play_state(zero).expect("state").expect("row");
    assert!(state.watched);
    assert_eq!(state.position_ms, 0);
    assert_eq!(state.duration_ms, 0);
    assert_eq!(state.last_played_at_epoch_sec, Some(50));
    assert_eq!(state.updated_at_epoch_sec, 50);

    assert!(db
        .save_play_state(long, 300_000, 600_000, true, 60)
        .expect("completed long"));
    let state = db.get_play_state(long).expect("state").expect("row");
    assert!(state.watched);
    assert_eq!(state.position_ms, 0);
    assert_eq!(state.duration_ms, 600_000);
    assert_eq!(state.last_played_at_epoch_sec, Some(60));
    assert!(db
        .get_movie_progress(999_999)
        .expect("missing movie")
        .is_none());
}

#[test]
fn art_refs_are_selected_and_loaded_for_all_ui_views() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "art-source");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("art-movie.mkv", file_meta(100)),
            scanned("art-s01e01.mkv", file_meta(100)),
        ],
    );
    let movie_file = batch.new_file_ids[0];
    let episode_file = batch.new_file_ids[1];
    let mut movie_data = movie_scrape("Art Movie", Some(6_001));
    movie_data.people = vec![CreditInput {
        name: "Art Person".to_string(),
        tmdb_id: Some(6_101),
        role: "cast".to_string(),
        department: None,
        character: Some("Lead".to_string()),
        order: 1,
    }];
    let movie = db
        .test_write_movie_scrape(&[movie_file], &movie_data)
        .expect("movie");
    let local_poster = db
        .save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: None,
                local_path: Some("cache/art-local.jpg".to_string()),
                width: Some(300),
                height: Some(450),
                size_bytes: 10,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("local poster");
    let _early_remote = db
        .save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/art-remote-1.jpg".to_string()),
                local_path: None,
                width: Some(300),
                height: Some(450),
                size_bytes: 10,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("remote poster");
    let first_logo = db
        .save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Logo,
                remote_url: Some("https://example.invalid/logo-1.png".to_string()),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 5,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("logo 1");
    let _second_logo = db
        .save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Logo,
                remote_url: Some("https://example.invalid/logo-2.png".to_string()),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 5,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("logo 2");
    let _backdrop = db
        .save_image(
            MediaRef::Movie(movie.id),
            &ImageInput {
                kind: ImageKind::Backdrop,
                remote_url: Some("https://example.invalid/art-backdrop.jpg".to_string()),
                local_path: None,
                width: Some(1280),
                height: Some(720),
                size_bytes: 20,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("backdrop");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    let person_id = detail.people[0].person.id;
    let avatar = db
        .save_image(
            MediaRef::Person(person_id),
            &ImageInput {
                kind: ImageKind::Avatar,
                remote_url: None,
                local_path: Some("cache/art-avatar.jpg".to_string()),
                width: Some(100),
                height: Some(100),
                size_bytes: 3,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("avatar");
    db.save_pause_frame(
        movie_file,
        "cache/art-movie-pause.jpg",
        Some(640),
        Some(360),
        30,
    )
    .expect("movie pause");

    let show = db
        .test_write_show_scrape(&show_scrape("Art Show", Some(6_002)))
        .expect("show");
    let show_poster = db
        .save_image(
            MediaRef::Show(show.id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/show-poster.jpg".to_string()),
                local_path: None,
                width: Some(300),
                height: Some(450),
                size_bytes: 11,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("show poster");
    let _show_backdrop = db
        .save_image(
            MediaRef::Show(show.id),
            &ImageInput {
                kind: ImageKind::Backdrop,
                remote_url: Some("https://example.invalid/show-backdrop.jpg".to_string()),
                local_path: None,
                width: Some(1280),
                height: Some(720),
                size_bytes: 12,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("show backdrop");
    let _show_logo = db
        .save_image(
            MediaRef::Show(show.id),
            &ImageInput {
                kind: ImageKind::Logo,
                remote_url: Some("https://example.invalid/show-logo.png".to_string()),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 13,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("show logo");
    let episode = add_episode(db, show.id, 1, 1, "Art Episode", &[episode_file]);
    let season_id = episode.season_id;
    let season_poster = db
        .save_image(
            MediaRef::Season(season_id),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some("https://example.invalid/season-poster.jpg".to_string()),
                local_path: None,
                width: Some(300),
                height: Some(450),
                size_bytes: 14,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("season poster");
    let still = db
        .save_image(
            MediaRef::Episode(episode.id),
            &ImageInput {
                kind: ImageKind::Still,
                remote_url: Some("https://example.invalid/still.jpg".to_string()),
                local_path: None,
                width: Some(1280),
                height: Some(720),
                size_bytes: 15,
                last_used_at_epoch_sec: None,
            },
        )
        .expect("still");
    db.save_pause_frame(
        episode_file,
        "cache/art-ep-pause.jpg",
        Some(640),
        Some(360),
        31,
    )
    .expect("episode pause");
    db.set_movie_progress(movie.id, 120_000, 600_000, 10)
        .expect("movie progress");
    db.set_episode_progress(episode.id, 120_000, 2_400_000, 20)
        .expect("episode progress");

    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(
        detail.poster.as_ref().expect("poster").image_id,
        local_poster.id
    );
    assert!(detail.backdrop.is_some());
    assert_eq!(detail.logo.as_ref().expect("logo").image_id, first_logo.id);
    assert_eq!(
        detail.people[0]
            .avatar
            .as_ref()
            .expect("credit avatar")
            .image_id,
        avatar.id
    );
    assert_eq!(
        detail.people[0]
            .person
            .avatar
            .as_ref()
            .expect("person avatar")
            .image_id,
        avatar.id
    );

    let search = db.find("Art Person", 10).expect("search");
    assert!(!search.people.is_empty());
    assert_eq!(
        search.people[0]
            .avatar
            .as_ref()
            .expect("search avatar")
            .image_id,
        avatar.id
    );
    let hit = db.find("Art Movie", 10).expect("movie search");
    assert_eq!(
        hit.media[0].poster.as_ref().expect("hit poster").image_id,
        local_poster.id
    );

    let show_detail = db.get_show_detail(show.id).unwrap().unwrap();
    assert_eq!(
        show_detail.poster.as_ref().expect("show poster").image_id,
        show_poster.id
    );
    assert!(show_detail.backdrop.is_some());
    assert!(show_detail.logo.is_some());
    assert_eq!(
        show_detail.seasons[0]
            .poster
            .as_ref()
            .expect("season poster")
            .image_id,
        season_poster.id
    );
    assert_eq!(
        show_detail.seasons[0].episodes[0]
            .still
            .as_ref()
            .expect("episode still")
            .image_id,
        still.id
    );

    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page");
    let movie_item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Movie && item.id == movie.id)
        .expect("movie item");
    assert_eq!(
        movie_item.poster.as_ref().expect("card poster").image_id,
        local_poster.id
    );
    let show_item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Show && item.id == show.id)
        .expect("show item");
    assert_eq!(
        show_item
            .poster
            .as_ref()
            .expect("show card poster")
            .image_id,
        show_poster.id
    );

    let continue_items = db.get_continue_watching(10).expect("continue");
    let movie_continue = continue_items
        .iter()
        .find(|item| item.movie.as_ref().map(|m| m.id) == Some(movie.id))
        .expect("movie continue");
    assert_eq!(
        movie_continue
            .poster
            .as_ref()
            .expect("continue poster")
            .image_id,
        local_poster.id
    );
    assert!(movie_continue.backdrop.is_some());
    assert!(movie_continue.logo.is_some());
    assert!(movie_continue.still.is_none());
    assert!(movie_continue.pause_frame.is_some());
    let show_continue = continue_items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show continue");
    assert_eq!(
        show_continue
            .poster
            .as_ref()
            .expect("continue show poster")
            .image_id,
        show_poster.id
    );
    assert!(show_continue.backdrop.is_some());
    assert!(show_continue.logo.is_some());
    assert_eq!(
        show_continue
            .still
            .as_ref()
            .expect("continue still")
            .image_id,
        still.id
    );
    assert!(show_continue.pause_frame.is_some());
}

#[test]
fn library_cards_include_progress_seasons_and_unwatched() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "card-fields");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("cards/movie.mkv", file_meta(100)),
            scanned("cards/s0e1.mkv", file_meta(100)),
            scanned("cards/s1e1.mkv", file_meta(100)),
            scanned("cards/s1e2.mkv", file_meta(100)),
            scanned("cards/s2e1.mkv", file_meta(100)),
            scanned("cards/s2e2.mkv", file_meta(100)),
        ],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0]],
            &movie_scrape("Cards Movie", Some(6_501)),
        )
        .expect("movie");
    let show = db
        .test_write_show_scrape(&show_scrape("Cards Show", Some(6_502)))
        .expect("show");
    let s0e1 = add_episode(db, show.id, 0, 1, "Special", &[batch.new_file_ids[1]]);
    let s1e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[2]]);
    let s1e2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[3]]);
    let s2e1 = add_episode(db, show.id, 2, 1, "Three", &[batch.new_file_ids[4]]);
    let s2e2 = add_episode(db, show.id, 2, 2, "Four", &[batch.new_file_ids[5]]);
    let _ = (s0e1, s2e1, s2e2);
    db.set_movie_progress(movie.id, 120_000, 600_000, 10)
        .expect("movie progress");
    db.set_episode_progress(s1e1.id, 550_000, 600_000, 20)
        .expect("ep1 watched");
    db.set_episode_progress(s1e2.id, 120_000, 2_400_000, 30)
        .expect("ep2 current");

    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page");
    let movie_item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Movie && item.id == movie.id)
        .expect("movie item");
    assert_eq!(movie_item.progress_percent, Some(20));
    assert_eq!(movie_item.season_count, None);
    assert_eq!(movie_item.unwatched_episodes, None);
    let show_item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Show && item.id == show.id)
        .expect("show item");
    assert_eq!(show_item.progress_percent, Some(5));
    assert_eq!(show_item.season_count, Some(2));
    assert_eq!(show_item.unwatched_episodes, Some(3));

    db.set_movie_progress(movie.id, 0, 600_000, 40)
        .expect("reset movie");
    let page = db
        .get_library_page(&LibraryQuery {
            limit: 10,
            ..Default::default()
        })
        .expect("page");
    let movie_item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Movie && item.id == movie.id)
        .expect("movie item");
    assert_eq!(movie_item.progress_percent, None);
}

#[test]
fn movie_versions_default_selection_action_and_fields() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "versions");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned(
                "movies/a.mkv",
                file_meta_video(1_000_000_000, 1920, 1080, HdrFormat::Hdr10),
            ),
            scanned(
                "movies/b.mkv",
                file_meta_video(1_000_000_000, 3840, 2160, HdrFormat::Sdr),
            ),
            scanned(
                "movies/c.mkv",
                file_meta_video(2_000_000_000, 3840, 2160, HdrFormat::DolbyVision),
            ),
        ],
    );
    let a = batch.new_file_ids[0];
    let b = batch.new_file_ids[1];
    let c = batch.new_file_ids[2];
    let movie = db
        .test_write_movie_scrape(&[a, b, c], &movie_scrape("Versions Movie", Some(6_601)))
        .expect("movie");
    db.write_file_probe(
        a,
        &FileProbe {
            duration_ms: Some(600_000),
            width: Some(1920),
            height: Some(1080),
            video_codec: Some("hevc".to_string()),
            hdr_format: Some(HdrFormat::Hdr10),
            audio_codec: Some("aac".to_string()),
            audio_channels: Some(2),
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe a");
    db.write_file_probe(
        b,
        &FileProbe {
            duration_ms: Some(600_000),
            width: Some(3840),
            height: Some(2160),
            video_codec: Some("hevc".to_string()),
            hdr_format: Some(HdrFormat::Sdr),
            audio_codec: Some("aac".to_string()),
            audio_channels: Some(2),
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe b");
    let tracks = vec![velox_model::library::FileTrack {
        kind: TrackKind::Audio,
        order: 1,
        stream_index: 1,
        language: Some("eng".to_string()),
        title: Some("Atmos".to_string()),
        codec: Some("eac3".to_string()),
        profile: Some("Atmos".to_string()),
        channels: Some(6),
        is_default: true,
        is_forced: false,
        is_external: false,
        external_path: None,
    }];
    db.write_file_probe(
        c,
        &FileProbe {
            duration_ms: Some(600_000),
            width: Some(3840),
            height: Some(2160),
            video_codec: Some("hevc".to_string()),
            hdr_format: Some(HdrFormat::DolbyVision),
            audio_codec: Some("eac3".to_string()),
            audio_channels: Some(6),
            bit_rate_bps: Some(50_000_000),
            has_atmos: true,
            tracks: tracks.clone(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe c");

    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.versions.len(), 3);
    let version_a = detail.versions.iter().find(|v| v.file.id == a).unwrap();
    let version_b = detail.versions.iter().find(|v| v.file.id == b).unwrap();
    let version_c = detail.versions.iter().find(|v| v.file.id == c).unwrap();
    assert_eq!(version_a.file_name, "a.mkv");
    assert_eq!(version_a.folder, "movies");
    assert_eq!(version_a.resolution, Some(ResolutionBucket::FullHd1080));
    assert_eq!(version_b.resolution, Some(ResolutionBucket::Uhd4k));
    assert_eq!(
        version_b.bit_rate_bps,
        Some(1_000_000_000u64 * 8 * 1000 / 600_000)
    );
    assert!(!version_b.has_atmos);
    assert_eq!(version_c.resolution, Some(ResolutionBucket::Uhd4k));
    assert_eq!(
        version_c.resolution,
        resolution_bucket(Some(3840), Some(2160))
    );
    assert_eq!(version_c.bit_rate_bps, Some(50_000_000));
    assert!(version_c.has_atmos);
    assert_eq!(version_c.tracks, tracks);
    assert_eq!(detail.default_file_id, Some(c));
    let action = detail.action.as_ref().expect("action");
    assert_eq!(action.kind, PlayActionKind::Play);
    assert_eq!(action.file_id, c);
    assert_eq!(action.start_ms, 0);
    assert!(action.available);

    db.save_play_state(a, 120_000, 600_000, false, 100)
        .expect("progress a");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(a));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.file_id, a);
    assert_eq!(action.start_ms, 120_000);
    assert_eq!(
        detail
            .versions
            .iter()
            .find(|v| v.file.id == a)
            .unwrap()
            .resume_position_ms,
        Some(120_000)
    );
    assert_eq!(
        detail
            .versions
            .iter()
            .find(|v| v.file.id == b)
            .unwrap()
            .resume_position_ms,
        Some(120_000)
    );

    db.save_play_state(a, 0, 600_000, true, 200)
        .expect("complete a");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Replay);
    assert_eq!(action.start_ms, 0);

    db.save_play_state(a, 180_000, 600_000, false, 300)
        .expect("rewatch a");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.start_ms, 180_000);

    db.set_source_available(source.id, false).expect("offline");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(a));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.file_id, a);
    assert!(!action.available);
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.start_ms, 180_000);
    assert!(detail.versions.iter().all(|v| !v.available));

    let (_, zero_duration_movie) = add_movie(
        db,
        source.id,
        "movies/zero.mkv",
        "Zero Duration",
        Some(6_602),
    );
    let zero_file = db
        .get_movie_detail(zero_duration_movie.id)
        .unwrap()
        .unwrap()
        .versions[0]
        .file
        .id;
    db.save_play_state(zero_file, 120_000, 0, false, 10)
        .expect("zero duration play");
    let detail = db
        .get_movie_detail(zero_duration_movie.id)
        .unwrap()
        .unwrap();
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.start_ms, 120_000);
}

#[test]
fn probe_tracks_atmos_and_second_subtitle_preferences() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "tracks");
    let batch = scan_files(
        db,
        source.id,
        &[scanned("tracks/movie.mkv", file_meta(1_000))],
    );
    let file_id = batch.new_file_ids[0];
    let movie = db
        .test_write_movie_scrape(&[file_id], &movie_scrape("Tracks Movie", Some(6_701)))
        .expect("movie");
    let tracks = vec![
        velox_model::library::FileTrack {
            kind: TrackKind::Audio,
            order: 1,
            stream_index: 2,
            language: Some("jpn".to_string()),
            title: Some("Japanese 5.1".to_string()),
            codec: Some("eac3".to_string()),
            profile: Some("Atmos".to_string()),
            channels: Some(6),
            is_default: true,
            is_forced: false,
            is_external: false,
            external_path: None,
        },
        velox_model::library::FileTrack {
            kind: TrackKind::Subtitle,
            order: 2,
            stream_index: 3,
            language: Some("eng".to_string()),
            title: Some("English".to_string()),
            codec: Some("subrip".to_string()),
            profile: None,
            channels: None,
            is_default: false,
            is_forced: false,
            is_external: true,
            external_path: Some("subs/English: SDH.srt".to_string()),
        },
        velox_model::library::FileTrack {
            kind: TrackKind::Video,
            order: 0,
            stream_index: 0,
            language: None,
            title: None,
            codec: Some("hevc".to_string()),
            profile: Some("Main 10".to_string()),
            channels: None,
            is_default: true,
            is_forced: false,
            is_external: false,
            external_path: None,
        },
    ];
    db.write_file_probe(
        file_id,
        &FileProbe {
            duration_ms: Some(600_000),
            width: Some(3840),
            height: Some(2160),
            video_codec: Some("hevc".to_string()),
            hdr_format: Some(HdrFormat::Hdr10),
            audio_codec: Some("eac3".to_string()),
            audio_channels: Some(6),
            bit_rate_bps: Some(18_000_000),
            has_atmos: true,
            tracks: tracks.clone(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    let version = &detail.versions[0];
    assert_eq!(version.bit_rate_bps, Some(18_000_000));
    assert!(version.has_atmos);
    assert_eq!(version.tracks.len(), 3);
    assert_eq!(version.tracks[0].kind, TrackKind::Video);
    assert_eq!(version.tracks[1].kind, TrackKind::Audio);
    assert_eq!(version.tracks[2].kind, TrackKind::Subtitle);
    assert_eq!(
        version.tracks[2].external_path.as_deref(),
        Some("subs/English: SDH.srt")
    );
    assert!(version.tracks[2].is_external);

    let pref = TrackPreference {
        scope_id: "movie:tracks".to_string(),
        preferred_audio_lang: Some("jpn".to_string()),
        preferred_audio_track_id: Some(2),
        preferred_subtitle_lang: Some("eng".to_string()),
        preferred_subtitle_track_id: Some(3),
        preferred_subtitle_lang_2: Some("chi".to_string()),
        preferred_subtitle_track_id_2: Some(4),
        subtitles_enabled: true,
    };
    db.save_track_preference(&pref).expect("save pref");
    assert_eq!(db.get_track_preference("movie:tracks").unwrap(), Some(pref));

    let bad_tracks = vec![velox_model::library::FileTrack {
        kind: TrackKind::Subtitle,
        order: 0,
        stream_index: 0,
        language: None,
        title: None,
        codec: None,
        profile: None,
        channels: None,
        is_default: false,
        is_forced: false,
        is_external: true,
        external_path: Some("../bad.srt".to_string()),
    }];
    assert!(matches!(
        db.write_file_probe(
            file_id,
            &FileProbe {
                duration_ms: Some(600_000),
                width: Some(3840),
                height: Some(2160),
                video_codec: Some("hevc".to_string()),
                hdr_format: Some(HdrFormat::Hdr10),
                audio_codec: Some("eac3".to_string()),
                audio_channels: Some(6),
                bit_rate_bps: Some(18_000_000),
                has_atmos: true,
                tracks: bad_tracks,
                frame_rate_milli: None,
                has_hdr10_plus: false,
                best_audio: None,
                best_audio_channels: None,
            },
        ),
        Err(StorageError::InvalidData(_))
    ));
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.versions[0].tracks.len(), 3);

    let scan = db.begin_scan(source.id).expect("rescan");
    db.write_scan_batch(scan.id, &[scanned("tracks/movie.mkv", file_meta(1_000))])
        .expect("unchanged");
    db.finish_scan(scan.id, false, &[])
        .expect("finish unchanged");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.versions[0].tracks.len(), 3);
    assert!(detail.versions[0].has_atmos);

    let scan = db.begin_scan(source.id).expect("rescan changed");
    db.write_scan_batch(scan.id, &[scanned("tracks/movie.mkv", file_meta(2_000))])
        .expect("changed");
    db.finish_scan(scan.id, false, &[]).expect("finish changed");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert!(!detail.versions[0].has_atmos);
    assert_eq!(detail.versions[0].bit_rate_bps, None);
    assert!(detail.versions[0].tracks.is_empty());
}

#[test]
fn show_next_up_matches_continue_and_season_progress() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "next-a");
    let source_b = create_source(db, "next-b");
    let batch_a = scan_files(
        db,
        source_a.id,
        &[
            scanned("show/s0e1.mkv", file_meta(100)),
            scanned("show/s1e1.mkv", file_meta(100)),
            scanned("show/s1e2.mkv", file_meta(100)),
            scanned("show/s1e3.mkv", file_meta(100)),
            scanned("show/other.mkv", file_meta(100)),
        ],
    );
    let batch_b = scan_files(db, source_b.id, &[scanned("show/ep4.mkv", file_meta(100))]);
    let show = db
        .test_write_show_scrape(&show_scrape("Next Show", Some(6_801)))
        .expect("show");
    let s0e1 = add_episode(db, show.id, 0, 1, "Special", &[batch_a.new_file_ids[0]]);
    let s1e1 = add_episode(db, show.id, 1, 1, "One", &[batch_a.new_file_ids[1]]);
    let s1e2 = add_episode(db, show.id, 1, 2, "Two", &[batch_a.new_file_ids[2]]);
    let s1e3 = add_episode(db, show.id, 1, 3, "Three", &[batch_a.new_file_ids[3]]);
    let batch_other = scan_files(
        db,
        source_b.id,
        &[scanned("show/unavailable.mkv", file_meta(100))],
    );
    let show_b = db
        .test_write_show_scrape(&show_scrape("Unavailable Show", Some(6_802)))
        .expect("show b");
    let _unavailable_ep = add_episode(
        db,
        show_b.id,
        1,
        1,
        "Offline Episode",
        &[batch_other.new_file_ids[0]],
    );
    let abort = db.begin_scan(source_b.id).expect("abort begin");
    db.abort_scan(abort.id).expect("abort source b");
    let _ = batch_b;

    db.write_file_probe(
        batch_a.new_file_ids[2],
        &FileProbe {
            duration_ms: Some(1_800_000),
            width: Some(1920),
            height: Some(1080),
            video_codec: Some("hevc".to_string()),
            hdr_format: Some(HdrFormat::Sdr),
            audio_codec: Some("aac".to_string()),
            audio_channels: Some(2),
            bit_rate_bps: None,
            has_atmos: false,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe ep2");

    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().expect("next up");
    assert_eq!(next.episode_id, s1e1.id);
    assert_eq!(next.season_number, 1);
    assert_eq!(next.episode_number, 1);
    assert_eq!(next.action.kind, PlayActionKind::Play);
    assert_eq!(next.action.start_ms, 0);
    assert_eq!(next.action.file_id, batch_a.new_file_ids[1]);
    let season_one = detail
        .seasons
        .iter()
        .find(|season| season.season.season_number == 1)
        .expect("season 1");
    assert_eq!(season_one.episode_count, 3);
    assert_eq!(season_one.watched_count, 0);
    assert_eq!(season_one.current_episode_number, None);
    let ep2_detail = season_one
        .episodes
        .iter()
        .find(|item| item.episode.id == s1e2.id)
        .expect("ep2 detail");
    assert_eq!(ep2_detail.file_id, Some(batch_a.new_file_ids[2]));
    assert_eq!(ep2_detail.file_name.as_deref(), Some("s1e2.mkv"));
    assert_eq!(ep2_detail.folder.as_deref(), Some("show"));
    assert_eq!(ep2_detail.source_name.as_deref(), Some("next-a"));
    assert!(ep2_detail.source_available);
    assert_eq!(ep2_detail.duration_ms, Some(1_800_000));
    let ep1_detail = season_one
        .episodes
        .iter()
        .find(|item| item.episode.id == s1e1.id)
        .expect("ep1 detail");
    assert_eq!(ep1_detail.duration_ms, Some(2_400_000));
    let show_b_detail = db.get_show_detail(show_b.id).unwrap().unwrap();
    let offline_ep = &show_b_detail.seasons[0].episodes[0];
    assert!(!offline_ep.available);
    assert!(!offline_ep.source_available);
    assert_eq!(offline_ep.source_name.as_deref(), Some("next-b"));
    assert!(db.get_continue_watching(10).unwrap().iter().all(|item| {
        item.show.as_ref().map(|s| s.id) != Some(show.id)
            && item.show.as_ref().map(|s| s.id) != Some(show_b.id)
    }));

    db.set_episode_progress(s1e1.id, 120_000, 2_400_000, 10)
        .expect("ep1 progress");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, s1e1.id);
    assert_eq!(next.action.kind, PlayActionKind::Resume);
    assert_eq!(next.action.start_ms, 120_000);
    let season_one = detail
        .seasons
        .iter()
        .find(|season| season.season.season_number == 1)
        .unwrap();
    assert_eq!(season_one.current_episode_number, Some(1));
    let continue_items = db.get_continue_watching(10).unwrap();
    let show_continue = continue_items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show continue");
    assert_eq!(show_continue.episode.as_ref().unwrap().id, next.episode_id);
    assert_eq!(show_continue.file_id, next.action.file_id);
    assert_eq!(show_continue.position_ms, next.action.start_ms);

    db.set_episode_progress(s1e1.id, 2_280_000, 2_400_000, 20)
        .expect("finish ep1");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, s1e2.id);
    assert_eq!(next.action.kind, PlayActionKind::Play);
    assert_eq!(next.action.start_ms, 0);
    let season_one = detail
        .seasons
        .iter()
        .find(|season| season.season.season_number == 1)
        .unwrap();
    assert_eq!(season_one.watched_count, 1);
    assert_eq!(season_one.current_episode_number, None);
    let continue_items = db.get_continue_watching(10).unwrap();
    let show_continue = continue_items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show continue next");
    assert_eq!(show_continue.episode.as_ref().unwrap().id, next.episode_id);
    assert_eq!(show_continue.file_id, next.action.file_id);
    assert_eq!(show_continue.position_ms, 0);

    db.set_episode_progress(s1e2.id, 2_280_000, 2_400_000, 30)
        .expect("finish ep2");
    db.set_episode_progress(s1e3.id, 2_280_000, 2_400_000, 40)
        .expect("finish ep3");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, s1e1.id);
    assert_eq!(next.action.kind, PlayActionKind::Replay);
    assert_eq!(next.action.start_ms, 0);
    assert_eq!(next.action.file_id, batch_a.new_file_ids[1]);
    let season_one = detail
        .seasons
        .iter()
        .find(|season| season.season.season_number == 1)
        .unwrap();
    assert_eq!(season_one.watched_count, 3);
    assert!(db.get_continue_watching(10).unwrap().iter().all(|item| item
        .show
        .as_ref()
        .map(|s| s.id)
        != Some(show.id)));

    db.set_episode_progress(s0e1.id, 120_000, 2_400_000, 50)
        .expect("special progress");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.season_number, 0);
    assert_eq!(next.episode_id, s0e1.id);
    assert_eq!(next.action.kind, PlayActionKind::Resume);
}

#[test]
fn watched_marks_undo_and_mark_episodes_before() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "watched-undo");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("w/a.mkv", file_meta(100)),
            scanned("w/b.mkv", file_meta(100)),
            scanned("w/s0e1.mkv", file_meta(100)),
            scanned("w/s1e1.mkv", file_meta(100)),
            scanned("w/s1e2.mkv", file_meta(100)),
            scanned("w/s1e3.mkv", file_meta(100)),
        ],
    );
    let movie = db
        .test_write_movie_scrape(
            &[batch.new_file_ids[0], batch.new_file_ids[1]],
            &movie_scrape("Undo Movie", Some(6_901)),
        )
        .expect("movie");
    db.save_play_state(batch.new_file_ids[0], 120_000, 600_000, false, 10)
        .expect("state a");
    let before_a = db.get_play_state(batch.new_file_ids[0]).unwrap().unwrap();
    let change = db.mark_movie_watched(movie.id, true).expect("mark movie");
    assert_eq!(change.previous.len(), 2);
    assert_eq!(
        change
            .previous
            .iter()
            .find(|entry| entry.file_id == batch.new_file_ids[0])
            .unwrap()
            .state
            .as_ref(),
        Some(&before_a)
    );
    assert!(change
        .previous
        .iter()
        .find(|entry| entry.file_id == batch.new_file_ids[1])
        .unwrap()
        .state
        .is_none());
    assert!(
        db.get_play_state(batch.new_file_ids[0])
            .unwrap()
            .unwrap()
            .watched
    );
    assert!(
        db.get_play_state(batch.new_file_ids[1])
            .unwrap()
            .unwrap()
            .watched
    );
    db.undo_watched_change(&change).expect("undo movie");
    assert_eq!(
        db.get_play_state(batch.new_file_ids[0]).unwrap(),
        Some(before_a.clone())
    );
    assert_eq!(db.get_play_state(batch.new_file_ids[1]).unwrap(), None);
    db.save_play_state(batch.new_file_ids[1], 200_000, 600_000, false, 20)
        .expect("state b");
    let before_b = db.get_play_state(batch.new_file_ids[1]).unwrap().unwrap();
    let clear_change = db.mark_movie_watched(movie.id, false).expect("clear movie");
    assert_eq!(clear_change.previous.len(), 2);
    assert!(db.get_play_state(batch.new_file_ids[0]).unwrap().is_none());
    assert!(db.get_play_state(batch.new_file_ids[1]).unwrap().is_none());
    db.undo_watched_change(&clear_change).expect("undo clear");
    assert_eq!(
        db.get_play_state(batch.new_file_ids[1]).unwrap(),
        Some(before_b)
    );
    assert_eq!(
        db.get_play_state(batch.new_file_ids[0]).unwrap(),
        Some(before_a)
    );

    let show = db
        .test_write_show_scrape(&show_scrape("Undo Show", Some(6_902)))
        .expect("show");
    let special = add_episode(db, show.id, 0, 1, "Special", &[batch.new_file_ids[2]]);
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[3]]);
    let e2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[4]]);
    let e3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[5]]);
    db.save_play_state(batch.new_file_ids[3], 570_000, 600_000, false, 100)
        .expect("watched e1");
    let e1_before = db.get_play_state(batch.new_file_ids[3]).unwrap().unwrap();
    db.save_play_state(batch.new_file_ids[4], 120_000, 600_000, false, 110)
        .expect("progress e2");
    let e2_before = db.get_play_state(batch.new_file_ids[4]).unwrap().unwrap();
    let before = db.mark_episodes_before_watched(show.id, 1, 3).unwrap();
    assert_eq!(before.previous.len(), 1);
    assert_eq!(before.previous[0].state.as_ref(), Some(&e2_before));
    assert_eq!(
        db.get_play_state(batch.new_file_ids[3]).unwrap(),
        Some(e1_before.clone())
    );
    assert!(
        db.get_play_state(batch.new_file_ids[4])
            .unwrap()
            .unwrap()
            .watched
    );
    assert!(db.get_play_state(batch.new_file_ids[5]).unwrap().is_none());
    assert!(db.get_play_state(batch.new_file_ids[2]).unwrap().is_none());
    db.undo_watched_change(&before).expect("undo before");
    assert_eq!(
        db.get_play_state(batch.new_file_ids[4]).unwrap(),
        Some(e2_before)
    );
    let _ = (special, e1, e2, e3);
}

#[test]
fn library_folder_rules_update_membership_and_preserve_data() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "folder-rules");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("电影/a.mkv", file_meta(100)),
            scanned("电影/old/old.mkv", file_meta(100)),
            scanned("电影/new/new.mkv", file_meta(100)),
            scanned("电影2/b.mkv", file_meta(100)),
            scanned("电影/子/c.mkv", file_meta(100)),
            scanned("剧集/d.mkv", file_meta(100)),
            scanned("root.mkv", file_meta(100)),
        ],
    );
    for i in 0..7 {
        assert!(in_library(
            db,
            [
                "电影/a.mkv",
                "电影/old/old.mkv",
                "电影/new/new.mkv",
                "电影2/b.mkv",
                "电影/子/c.mkv",
                "剧集/d.mkv",
                "root.mkv"
            ][i]
        ));
    }
    let movie = db
        .write_movie_match(
            &[batch.new_file_ids[0]],
            &movie_scrape("Folder Movie", Some(7_001)),
            MatchOrigin::Manual,
        )
        .expect("movie")
        .item
        .unwrap();
    db.save_play_state(batch.new_file_ids[0], 120_000, 600_000, false, 10)
        .expect("progress");
    let time_movie = db
        .write_movie_match(
            &[batch.new_file_ids[1], batch.new_file_ids[2]],
            &movie_scrape("Time Movie", Some(7_002)),
            MatchOrigin::Auto,
        )
        .expect("time movie")
        .item
        .unwrap();
    {
        let conn = db.write_conn().unwrap();
        conn.execute(
            "UPDATE files SET first_seen_at_epoch_sec = 100 WHERE id = ?1",
            params![batch.new_file_ids[1] as i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE files SET first_seen_at_epoch_sec = 200 WHERE id = ?1",
            params![batch.new_file_ids[2] as i64],
        )
        .unwrap();
    }
    // Re-apply matching to recompute added time from explicit first_seen.
    db.set_library_folders(
        source.id,
        &[LibraryFolderRule {
            path: "电影/old".to_string(),
            included: false,
            kind: FolderKind::Auto,
        }],
    )
    .expect("exclude old");
    assert!(!in_library(db, "电影/old/old.mkv"));
    assert!(in_library(db, "电影/new/new.mkv"));
    let added: i64 = db
        .read_conn()
        .unwrap()
        .query_row(
            "SELECT added_at_epoch_sec FROM movies WHERE id = ?1",
            params![time_movie.id as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(added, 200);
    db.set_folder_in_library(source.id, "电影/old", true, FolderKind::Auto)
        .expect("include old");
    let added: i64 = db
        .read_conn()
        .unwrap()
        .query_row(
            "SELECT added_at_epoch_sec FROM movies WHERE id = ?1",
            params![time_movie.id as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(added, 100);

    let rules = vec![
        LibraryFolderRule {
            path: "电影".to_string(),
            included: false,
            kind: FolderKind::Auto,
        },
        LibraryFolderRule {
            path: "电影/子".to_string(),
            included: true,
            kind: FolderKind::Show,
        },
    ];
    db.set_library_folders(source.id, &rules).expect("rules");
    assert_eq!(db.list_library_folders(source.id).unwrap(), rules);
    assert!(!in_library(db, "电影/a.mkv"));
    assert!(in_library(db, "电影2/b.mkv"));
    assert!(in_library(db, "电影/子/c.mkv"));
    assert!(in_library(db, "剧集/d.mkv"));
    assert!(in_library(db, "root.mkv"));
    let rule = db.effective_folder_rule(source.id, "电影2").unwrap();
    assert!(rule.included);
    assert_eq!(rule.kind, FolderKind::Auto);
    let rule = db.effective_folder_rule(source.id, "电影/子").unwrap();
    assert!(rule.included);
    assert_eq!(rule.kind, FolderKind::Show);
    let rule = db.effective_folder_rule(source.id, "电影/子/深层").unwrap();
    assert!(rule.included);
    assert_eq!(rule.kind, FolderKind::Show);
    let rule = db.effective_folder_rule(source.id, "电影/a").unwrap();
    assert!(!rule.included);

    // Removing a folder from the library keeps files, progress and manual links.
    assert!(db.get_movie(movie.id).unwrap().is_some());
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(MediaType::Movie),
                ..Default::default()
            },
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert!(page.items.iter().all(|item| item.id != movie.id));
    let folder = db.list_folder(source.id, "电影").unwrap();
    let file_row = folder
        .iter()
        .find(|item| item.locator == "电影/a.mkv")
        .expect("file listed");
    assert!(file_row.movie_id.is_none());
    let counts: (i64, i64, i64) = db
        .read_conn()
        .unwrap()
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM files WHERE id = ?1),
                (SELECT COUNT(*) FROM play_states WHERE file_id = ?1),
                (SELECT COUNT(*) FROM movie_files WHERE file_id = ?1 AND movie_id = ?2)",
            params![batch.new_file_ids[0] as i64, movie.id as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(counts, (1, 1, 1));
    let state: String = db
        .read_conn()
        .unwrap()
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![batch.new_file_ids[0] as i64],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "manual");
    db.set_folder_in_library(source.id, "电影", true, FolderKind::Movie)
        .expect("include movie folder");
    assert!(in_library(db, "电影/a.mkv"));
    let restored = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(restored.progress.as_ref().unwrap().position_ms, 120_000);
    assert_eq!(restored.versions.len(), 1);
    assert!(restored.versions[0].manual_link);

    // Scan batches obey folder rules and added time follows library membership.
    db.set_library_folders(
        source.id,
        &[LibraryFolderRule {
            path: "剧集".to_string(),
            included: false,
            kind: FolderKind::Auto,
        }],
    )
    .unwrap();
    let scan = db.begin_scan(source.id).unwrap();
    let result = db
        .write_scan_batch(scan.id, &[scanned("剧集/new.mkv", file_meta(100))])
        .unwrap();
    db.finish_scan(scan.id, false, &[]).unwrap();
    assert!(!result.new_file_ids.is_empty());
    assert!(!in_library(db, "剧集/new.mkv"));
    db.set_folder_in_library(source.id, "剧集", true, FolderKind::Auto)
        .unwrap();
    assert!(in_library(db, "剧集/new.mkv"));

    db.set_library_folders(source.id, &[]).unwrap();
    for locator in [
        "电影/a.mkv",
        "电影/old/old.mkv",
        "电影/new/new.mkv",
        "电影2/b.mkv",
        "电影/子/c.mkv",
        "剧集/d.mkv",
        "root.mkv",
    ] {
        assert!(in_library(db, locator), "{locator} should be included");
    }
    let default_rule = db.effective_folder_rule(source.id, "电影").unwrap();
    assert!(default_rule.included);
    assert_eq!(default_rule.kind, FolderKind::Auto);
}

#[test]
fn new_source_without_rules_includes_whole_source() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = db
        .create_source_with_library_folders(
            &source_input("default-included", SourceKind::Local),
            &[],
        )
        .expect("create source");
    assert!(db
        .list_library_folders(source.id)
        .expect("rules")
        .is_empty());
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("root.mkv", file_meta(100)),
            scanned("nested/in.mkv", file_meta(200)),
        ],
    );
    assert_eq!(batch.new_file_ids.len(), 2);
    assert!(in_library(db, "root.mkv"));
    assert!(in_library(db, "nested/in.mkv"));
    let rule = db.effective_folder_rule(source.id, "nested").expect("rule");
    assert!(rule.included);
    assert_eq!(rule.kind, FolderKind::Auto);
}

#[test]
fn remove_and_readd_source_without_rules_preserves_folder_rules() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "rules-keep");
    let rules = vec![
        LibraryFolderRule {
            path: String::new(),
            included: false,
            kind: FolderKind::Auto,
        },
        LibraryFolderRule {
            path: "电影".to_string(),
            included: true,
            kind: FolderKind::Movie,
        },
    ];
    db.set_library_folders(source.id, &rules)
        .expect("set rules");
    scan_files(
        db,
        source.id,
        &[
            scanned("root.mkv", file_meta(100)),
            scanned("电影/in.mkv", file_meta(200)),
        ],
    );
    assert!(!in_library(db, "root.mkv"));
    assert!(in_library(db, "电影/in.mkv"));

    let removed = db.remove_source(source.id).expect("remove");
    assert!(removed.is_some());
    let restored = db
        .create_source(&source_input("rules-keep", SourceKind::Local))
        .expect("restore");
    assert_eq!(restored.id, source.id);
    assert_eq!(db.list_library_folders(source.id).unwrap(), rules);
    assert!(!in_library(db, "root.mkv"));
    assert!(in_library(db, "电影/in.mkv"));
}

#[test]
fn pinned_folders_follow_active_sources() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source_a = create_source(db, "pins-a");
    let source_b = create_source(db, "pins-b");
    db.pin_folder(source_a.id, "电影/").expect("pin a1");
    db.pin_folder(source_a.id, "电影").expect("pin a1 dup");
    db.pin_folder(source_b.id, "剧集").expect("pin b1");
    let pins = db.list_pinned_folders().expect("pins");
    assert_eq!(pins.len(), 2);
    assert_eq!(pins[0].source_id, source_a.id);
    assert_eq!(pins[0].path, "电影");
    assert_eq!(pins[1].source_id, source_b.id);
    db.remove_source(source_a.id).expect("remove a");
    let pins = db.list_pinned_folders().expect("pins after remove");
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].source_id, source_b.id);
    assert!(db.unpin_folder(source_b.id, "剧集").expect("unpin"));
    assert!(!db.unpin_folder(source_b.id, "剧集").expect("unpin again"));
    assert!(db.list_pinned_folders().unwrap().is_empty());
}

#[test]
fn unused_indexes_are_removed_and_old_aliases_are_gone() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let conn = db.read_conn().unwrap();
    let removed = [
        "idx_movies_sort_title",
        "idx_shows_sort_title",
        "idx_movies_title_search",
        "idx_shows_title_search",
        "idx_movies_sort_key",
        "idx_shows_sort_key",
        "idx_files_in_library",
        "idx_files_facet_cover",
        "idx_episodes_facet_cover",
        "idx_play_states_activity",
        "idx_images_lru",
        "idx_movie_genres_genre",
        "idx_show_genres_genre",
    ];
    for index in removed {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                params![index],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "{index} should be removed");
    }
    for index in [
        "idx_files_folder",
        "idx_movies_added",
        "idx_movies_year",
        "idx_shows_added",
        "idx_shows_year",
        "idx_play_states_last_played",
        "idx_episode_files_show_cover",
    ] {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                params![index],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "{index} should exist");
    }
}

struct TestRng(u64);
impl TestRng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(6364136223846793005).wrapping_add(1) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn bool(&mut self) -> bool {
        self.next() & 1 == 0
    }
}

fn expected_rule(rules: &[LibraryFolderRule], folder: &str) -> LibraryFolderRule {
    let mut best: Option<&LibraryFolderRule> = None;
    for rule in rules {
        let matches = rule.path.is_empty()
            || folder == rule.path
            || folder
                .strip_prefix(&rule.path)
                .is_some_and(|rest| rest.starts_with('/'));
        if matches && best.is_none_or(|current| rule.path.len() > current.path.len()) {
            best = Some(rule);
        }
    }
    best.cloned().unwrap_or(LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    })
}

#[test]
fn randomized_folder_rules_and_ui_fields_match_model() {
    let _serial = serial_test_guard();
    let folders = ["", "A", "A/B", "A/B/C", "A2", "D"];
    for seed in 0..10_u64 {
        let mut rng = TestRng::new(seed + 11);
        let t = TestDb::new();
        let db = t.inner();
        let source = create_source(db, &format!("rand-fields-{seed}"));
        let locators: Vec<String> = (0..12)
            .map(|i| {
                let folder = folders[i % folders.len()];
                if folder.is_empty() {
                    format!("file_{i}.mkv")
                } else {
                    format!("{folder}/file_{i}.mkv")
                }
            })
            .collect();
        let scanned_files: Vec<ScannedFile> = locators
            .iter()
            .enumerate()
            .map(|(i, locator)| {
                let mut meta = file_meta(1_000_000_000 + i as u64 * 100);
                meta.etag = Some(format!("etag-{seed}-{i}"));
                scanned(locator, meta)
            })
            .collect();
        let batch = scan_files(db, source.id, &scanned_files);
        let file_ids = batch.new_file_ids.clone();
        let mut title = "Random Fields Movie".to_string().to_string();
        title.push_str(&seed.to_string());
        let movie = db
            .write_movie_match(
                &[file_ids[0], file_ids[1]],
                &movie_scrape(&title, Some(9_000 + seed)),
                MatchOrigin::Auto,
            )
            .expect("movie")
            .item
            .unwrap();
        let show = db
            .test_write_show_scrape(&show_scrape(
                &format!("Random Fields Show {seed}"),
                Some(9_100 + seed),
            ))
            .expect("show");
        let special = add_episode(db, show.id, 0, 1, "Special", &[file_ids[5]]);
        let ep1 = add_episode(db, show.id, 1, 1, "One", &[file_ids[2]]);
        let ep2 = add_episode(db, show.id, 1, 2, "Two", &[file_ids[3]]);
        let ep3 = add_episode(db, show.id, 1, 3, "Three", &[file_ids[4]]);

        #[derive(Clone)]
        struct ProbeModel {
            width: Option<u32>,
            height: Option<u32>,
            bit_rate: Option<u64>,
            has_atmos: bool,
            tracks: Vec<velox_model::library::FileTrack>,
        }
        let mut probes: HashMap<u64, ProbeModel> = HashMap::new();
        let hdr_choices = [
            None,
            Some(HdrFormat::Sdr),
            Some(HdrFormat::Hdr10),
            Some(HdrFormat::Hdr10Plus),
            Some(HdrFormat::Hlg),
            Some(HdrFormat::DolbyVision),
        ];
        let dims = [
            (None, None),
            (Some(1280), Some(720)),
            (Some(1920), Some(1080)),
            (Some(3840), Some(2160)),
        ];
        for (i, file_id) in file_ids.iter().enumerate() {
            let (width, height) = dims[rng.below(dims.len())];
            let hdr = hdr_choices[rng.below(hdr_choices.len())];
            let bit_rate = if rng.bool() {
                Some(5_000_000 * (1 + rng.below(5) as u64))
            } else {
                None
            };
            let has_atmos = rng.bool();
            let mut tracks = Vec::new();
            for order in 0..rng.below(3) {
                tracks.push(velox_model::library::FileTrack {
                    kind: if rng.bool() {
                        TrackKind::Audio
                    } else {
                        TrackKind::Subtitle
                    },
                    order: order as u32,
                    stream_index: order as u32 + 1,
                    language: Some(["eng", "jpn", "chi"][rng.below(3)].to_string().to_string()),
                    title: None,
                    codec: Some("eac3".to_string().to_string()),
                    profile: None,
                    channels: Some(2 + rng.below(5) as u32),
                    is_default: rng.bool(),
                    is_forced: rng.bool(),
                    is_external: false,
                    external_path: None,
                });
            }
            let probe = FileProbe {
                duration_ms: Some(600_000),
                width,
                height,
                video_codec: Some("hevc".to_string().to_string()),
                hdr_format: hdr,
                audio_codec: Some("eac3".to_string().to_string()),
                audio_channels: Some(6),
                bit_rate_bps: bit_rate,
                has_atmos,
                tracks: tracks.clone(),
                frame_rate_milli: None,
                has_hdr10_plus: false,
                best_audio: None,
                best_audio_channels: None,
            };
            db.write_file_probe(*file_id, &probe).expect("probe");
            probes.insert(
                *file_id,
                ProbeModel {
                    width,
                    height,
                    bit_rate,
                    has_atmos,
                    tracks,
                },
            );
            let _ = i;
        }

        #[derive(Clone, Debug)]
        struct PlayModel {
            position: u64,
            duration: u64,
            watched: bool,
            last_played: Option<i64>,
            updated: i64,
        }
        let mut play: HashMap<u64, PlayModel> = HashMap::new();
        let mut now = 1000_i64;
        let ids_to_play = [
            file_ids[0],
            file_ids[1],
            file_ids[5],
            file_ids[2],
            file_ids[3],
            file_ids[4],
        ];
        for file_id in ids_to_play {
            if rng.below(4) == 0 {
                continue;
            }
            let position = [0_u64, 30_000, 120_000, 300_000, 560_000][rng.below(5)];
            let duration = if file_id == file_ids[0] || file_id == file_ids[1] {
                600_000
            } else {
                [600_000_u64, 2_400_000][rng.below(2)]
            };
            now += 10;
            db.save_play_state(file_id, position, duration, false, now)
                .expect("play");
            let previous = play.get(&file_id).cloned();
            let effective_duration = if duration > 0 {
                duration
            } else {
                previous.as_ref().map(|state| state.duration).unwrap_or(0)
            };
            let watched = previous.as_ref().is_some_and(|state| state.watched)
                || (effective_duration > 0 && position * 100 >= effective_duration * 90);
            play.insert(
                file_id,
                PlayModel {
                    position,
                    duration: effective_duration,
                    watched,
                    last_played: Some(now),
                    updated: now,
                },
            );
        }

        #[derive(Clone)]
        struct SavedImage {
            owner: MediaRef,
            kind: ImageKind,
            id: u64,
            remote_present: bool,
        }
        let mut images: Vec<SavedImage> = Vec::new();
        let movie_file_ids = [file_ids[0], file_ids[1]];
        for kind in [ImageKind::Poster, ImageKind::Backdrop, ImageKind::Logo] {
            for attempt in 0..rng.below(4) {
                let remote_present = rng.bool() && attempt > 0;
                let input = ImageInput {
                    kind,
                    remote_url: if remote_present {
                        Some(format!(
                            "https://example.invalid/{seed}-{kind:?}-{attempt}.jpg"
                        ))
                    } else {
                        None
                    },
                    local_path: Some(format!("cache/{seed}-{kind:?}-{attempt}.jpg")),
                    width: Some(300),
                    height: Some(450),
                    size_bytes: 100 + attempt as u64,
                    last_used_at_epoch_sec: Some(now),
                };
                let record = db
                    .save_image(MediaRef::Movie(movie.id), &input)
                    .expect("movie image");
                images.push(SavedImage {
                    owner: MediaRef::Movie(movie.id),
                    kind,
                    id: record.id,
                    remote_present,
                });
            }
        }
        for kind in [ImageKind::Poster, ImageKind::Backdrop] {
            if rng.bool() {
                let input = ImageInput {
                    kind,
                    remote_url: Some(format!("https://example.invalid/show-{seed}-{kind:?}.jpg")),
                    local_path: None,
                    width: Some(300),
                    height: Some(450),
                    size_bytes: 50,
                    last_used_at_epoch_sec: Some(now),
                };
                let record = db
                    .save_image(MediaRef::Show(show.id), &input)
                    .expect("show image");
                images.push(SavedImage {
                    owner: MediaRef::Show(show.id),
                    kind,
                    id: record.id,
                    remote_present: true,
                });
            }
        }
        for episode in [&special, &ep1, &ep2, &ep3] {
            if rng.bool() {
                let input = ImageInput {
                    kind: ImageKind::Still,
                    remote_url: Some(format!(
                        "https://example.invalid/still-{seed}-{}.jpg",
                        episode.id
                    )),
                    local_path: None,
                    width: Some(1280),
                    height: Some(720),
                    size_bytes: 80,
                    last_used_at_epoch_sec: Some(now),
                };
                let record = db
                    .save_image(MediaRef::Episode(episode.id), &input)
                    .expect("episode still");
                images.push(SavedImage {
                    owner: MediaRef::Episode(episode.id),
                    kind: ImageKind::Still,
                    id: record.id,
                    remote_present: true,
                });
            }
        }

        let best_image = |owner: MediaRef, kind: ImageKind| -> Option<u64> {
            images
                .iter()
                .filter(|image| image.owner == owner && image.kind == kind)
                .min_by_key(|image| (u8::from(image.remote_present), image.id))
                .map(|image| image.id)
        };

        let mut rules: Vec<LibraryFolderRule> = Vec::new();
        let rule_count = rng.below(4);
        for _ in 0..rule_count {
            let path = folders[rng.below(folders.len())].to_string().to_string();
            let rule = LibraryFolderRule {
                path: path.clone(),
                included: rng.bool(),
                kind: [FolderKind::Auto, FolderKind::Movie, FolderKind::Show][rng.below(3)],
            };
            if let Some(existing) = rules.iter_mut().find(|item| item.path == path) {
                *existing = rule;
            } else {
                rules.push(rule);
            }
        }
        rules.sort_by(|a, b| a.path.cmp(&b.path));
        db.set_library_folders(source.id, &rules).expect("rules");
        let check_rules = |rules: &[LibraryFolderRule]| {
            for (index, locator) in locators.iter().enumerate() {
                let folder = match locator.rfind('/') {
                    Some(pos) => &locator[..pos],
                    None => "",
                };
                let expected = expected_rule(rules, folder);
                let actual = db.effective_folder_rule(source.id, folder).unwrap();
                assert_eq!(
                    actual.included, expected.included,
                    "seed {seed} rule {folder}"
                );
                assert_eq!(actual.kind, expected.kind, "seed {seed} kind {folder}");
                assert_eq!(
                    in_library(db, locator),
                    expected.included,
                    "seed {seed} membership {locator}"
                );
                let _ = index;
            }
            let mut expected_rules = rules.to_vec();
            expected_rules.sort_by(|a, b| a.path.cmp(&b.path));
            assert_eq!(db.list_library_folders(source.id).unwrap(), expected_rules);
        };
        check_rules(&rules);
        let path = folders[rng.below(folders.len())].to_string().to_string();
        let included = rng.bool();
        let kind = [FolderKind::Auto, FolderKind::Movie, FolderKind::Show][rng.below(3)];
        db.set_folder_in_library(source.id, &path, included, kind)
            .expect("single rule");
        let new_rule = LibraryFolderRule {
            path: path.clone(),
            included,
            kind,
        };
        rules.retain(|rule| {
            let more_specific = if path.is_empty() {
                !rule.path.is_empty()
            } else {
                rule.path
                    .strip_prefix(&path)
                    .is_some_and(|rest| rest.starts_with('/'))
            };
            !more_specific
        });
        if let Some(existing) = rules.iter_mut().find(|item| item.path == path) {
            *existing = new_rule;
        } else {
            rules.push(new_rule);
            rules.sort_by(|a, b| a.path.cmp(&b.path));
        }
        check_rules(&rules);

        let percent_for = |position: u64, duration: u64| -> Option<u8> {
            if duration == 0 || !velox_model::library::is_in_progress(position, duration) {
                None
            } else {
                Some(((position as u128 * 100) / duration as u128).min(100) as u8)
            }
        };
        let latest_play = |file_list: &[u64]| -> Option<(u64, PlayModel)> {
            let mut best: Option<(u64, PlayModel)> = None;
            for file_id in file_list {
                let Some(state) = play.get(file_id) else {
                    continue;
                };
                let replace = match &best {
                    None => true,
                    Some((_, existing)) => {
                        let left = (state.last_played, state.updated, *file_id);
                        let right = (
                            existing.last_played,
                            existing.updated,
                            best.as_ref().unwrap().0,
                        );
                        match (left.0, right.0) {
                            (Some(a), Some(b)) if a != b => a > b,
                            (Some(_), None) => true,
                            (None, Some(_)) => false,
                            _ => match left.1.cmp(&right.1) {
                                std::cmp::Ordering::Greater => true,
                                std::cmp::Ordering::Less => false,
                                std::cmp::Ordering::Equal => left.2 > right.2,
                            },
                        }
                    }
                };
                if replace {
                    best = Some((*file_id, state.clone()));
                }
            }
            best
        };
        let files_in_library = |file_id: u64| -> bool {
            let locator = &locators[file_ids.iter().position(|id| *id == file_id).unwrap()];
            in_library(db, locator)
        };

        let page = db
            .get_library_page(&LibraryQuery {
                limit: 100,
                ..Default::default()
            })
            .expect("page");
        let movie_visible = movie_file_ids.iter().any(|id| files_in_library(*id));
        let show_episode_ids = [special.id, ep1.id, ep2.id, ep3.id];
        let show_files = [file_ids[5], file_ids[2], file_ids[3], file_ids[4]];
        let show_visible = show_files.iter().any(|id| files_in_library(*id));
        let movie_item = page
            .items
            .iter()
            .find(|item| item.media_type == MediaType::Movie && item.id == movie.id);
        let show_item = page
            .items
            .iter()
            .find(|item| item.media_type == MediaType::Show && item.id == show.id);
        if movie_visible {
            let item = movie_item.unwrap_or_else(|| panic!("seed {seed} movie card missing"));
            assert_eq!(
                item.poster.as_ref().map(|poster| poster.image_id),
                best_image(MediaRef::Movie(movie.id), ImageKind::Poster),
                "seed {seed} movie poster"
            );
            let expected_percent = latest_play(&movie_file_ids)
                .and_then(|(_, state)| percent_for(state.position, state.duration));
            assert_eq!(
                item.progress_percent, expected_percent,
                "seed {seed} movie percent"
            );
            assert_eq!(item.season_count, None);
            assert_eq!(item.unwatched_episodes, None);
        } else {
            assert!(movie_item.is_none());
        }
        if show_visible {
            let item = show_item.unwrap_or_else(|| panic!("seed {seed} show card missing"));
            assert_eq!(
                item.poster.as_ref().map(|poster| poster.image_id),
                best_image(MediaRef::Show(show.id), ImageKind::Poster),
                "seed {seed} show poster"
            );
            type ShowPercentKey = (Option<i64>, i64, u32, u32, u64);
            let mut best_percent: Option<(ShowPercentKey, u8)> = None;
            let show_seasons = [0_u32, 1, 1, 1];
            let show_numbers = [1_u32, 1, 2, 3];
            for idx in 0..show_episode_ids.len() {
                let file_id = &show_files[idx];
                if !files_in_library(*file_id) {
                    continue;
                }
                let Some(state) = play.get(file_id) else {
                    continue;
                };
                let Some(percent) = percent_for(state.position, state.duration) else {
                    continue;
                };
                let key = (
                    state.last_played,
                    state.updated,
                    show_seasons[idx],
                    show_numbers[idx],
                    *file_id,
                );
                if best_percent
                    .as_ref()
                    .is_none_or(|(existing, _)| key > *existing)
                {
                    best_percent = Some((key, percent));
                }
            }
            assert_eq!(
                item.progress_percent,
                best_percent.map(|(_, percent)| percent),
                "seed {seed} show percent"
            );
            let mut seasons: Vec<u32> = Vec::new();
            let mut unwatched = 0_u32;
            for (index, (&episode, &file_id)) in
                show_episode_ids.iter().zip(show_files.iter()).enumerate()
            {
                if !files_in_library(file_id) {
                    continue;
                }
                let season = if index == 0 { 0 } else { 1 };
                if season != 0 && !seasons.contains(&season) {
                    seasons.push(season);
                }
                if season != 0 {
                    let watched = play.get(&file_id).is_some_and(|state| state.watched);
                    if !watched {
                        unwatched += 1;
                    }
                }
                let _ = episode;
            }
            assert_eq!(
                item.season_count,
                Some(seasons.len() as u32),
                "seed {seed} seasons"
            );
            assert_eq!(
                item.unwatched_episodes,
                Some(unwatched),
                "seed {seed} unwatched"
            );

            let detail = db.get_show_detail(show.id).unwrap().unwrap();
            assert_eq!(
                detail.poster.as_ref().map(|image| image.image_id),
                best_image(MediaRef::Show(show.id), ImageKind::Poster)
            );
            for (index, _episode) in show_episode_ids.iter().enumerate() {
                let season = if index == 0 { 0 } else { 1 };
                let Some(season_detail) = detail
                    .seasons
                    .iter()
                    .find(|season_detail| season_detail.season.season_number == season)
                else {
                    continue;
                };
                let expected_count = show_episode_ids
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| {
                        let season_number = if *idx == 0 { 0 } else { 1 };
                        season_number == season && files_in_library(show_files[*idx])
                    })
                    .count() as u32;
                assert_eq!(season_detail.episode_count, expected_count);
                let expected_watched = show_episode_ids
                    .iter()
                    .enumerate()
                    .filter(|(idx, _)| {
                        let season_number = if *idx == 0 { 0 } else { 1 };
                        season_number == season
                            && files_in_library(show_files[*idx])
                            && play
                                .get(&show_files[*idx])
                                .is_some_and(|state| state.watched)
                    })
                    .count() as u32;
                assert_eq!(season_detail.watched_count, expected_watched);
                let mut current: Option<(i64, u32)> = None;
                for (idx, episode_ref) in show_episode_ids.iter().enumerate() {
                    let season_number = if idx == 0 { 0 } else { 1 };
                    if season_number != season || !files_in_library(show_files[idx]) {
                        continue;
                    }
                    let Some(state) = play.get(&show_files[idx]) else {
                        continue;
                    };
                    let number = if idx == 0 { 1 } else { idx as u32 };
                    let is_current =
                        velox_model::library::is_in_progress(state.position, state.duration)
                            || (!state.watched && state.last_played.is_some());
                    if let (true, Some(last_played)) = (is_current, state.last_played) {
                        let key = (last_played, number);
                        if current.is_none_or(|existing| key > existing) {
                            current = Some(key);
                        }
                    }
                    let _ = episode_ref;
                }
                assert_eq!(
                    season_detail.current_episode_number,
                    current.map(|(_, number)| number)
                );
                for item in &season_detail.episodes {
                    let idx = show_episode_ids
                        .iter()
                        .position(|id| *id == item.episode.id)
                        .unwrap();
                    let file_id = show_files[idx];
                    if files_in_library(file_id) {
                        assert_eq!(item.file_id, Some(file_id));
                        assert_eq!(
                            item.folder.as_deref(),
                            Some(
                                locators[file_ids.iter().position(|id| *id == file_id).unwrap()]
                                    .rsplit_once('/')
                                    .map(|(folder, _)| folder)
                                    .unwrap_or("")
                            )
                        );
                        assert_eq!(
                            item.still.as_ref().map(|still| still.image_id),
                            best_image(MediaRef::Episode(item.episode.id), ImageKind::Still)
                        );
                    }
                }
            }
        } else {
            assert!(show_item.is_none());
        }

        let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
        let expected_versions: Vec<u64> = movie_file_ids
            .iter()
            .copied()
            .filter(|id| files_in_library(*id))
            .collect();
        assert_eq!(
            detail.versions.len(),
            expected_versions.len(),
            "seed {seed} versions"
        );
        for version in &detail.versions {
            let expected = probes.get(&version.file.id).unwrap();
            assert_eq!(
                version.resolution,
                resolution_bucket(expected.width, expected.height)
            );
            assert_eq!(version.has_atmos, expected.has_atmos);
            let mut expected_tracks = expected.tracks.clone();
            expected_tracks.sort_by_key(|track| {
                (
                    match track.kind {
                        TrackKind::Video => 0_u8,
                        TrackKind::Audio => 1,
                        TrackKind::Subtitle => 2,
                    },
                    track.order,
                    track.stream_index,
                )
            });
            assert_eq!(version.tracks, expected_tracks);
            let duration = 600_000_u64;
            let expected_bit_rate = expected.bit_rate.or_else(|| {
                let index = file_ids
                    .iter()
                    .position(|id| *id == version.file.id)
                    .unwrap();
                let size = 1_000_000_000_u64 + index as u64 * 100;
                Some(size * 8 * 1000 / duration)
            });
            assert_eq!(version.bit_rate_bps, expected_bit_rate);
        }
        assert_eq!(
            detail.poster.as_ref().map(|image| image.image_id),
            best_image(MediaRef::Movie(movie.id), ImageKind::Poster)
        );
        assert_eq!(
            detail.backdrop.as_ref().map(|image| image.image_id),
            best_image(MediaRef::Movie(movie.id), ImageKind::Backdrop)
        );
        assert_eq!(
            detail.logo.as_ref().map(|image| image.image_id),
            best_image(MediaRef::Movie(movie.id), ImageKind::Logo)
        );
        let expected_default = if detail.versions.is_empty() {
            None
        } else {
            let recent = detail
                .versions
                .iter()
                .filter_map(|version| {
                    let state = play.get(&version.file.id)?;
                    let last_played = state.last_played?;
                    Some((last_played, state.updated, version.file.id))
                })
                .max_by_key(|(last_played, updated, file_id)| (*last_played, *updated, *file_id));
            if let Some((_, _, file_id)) = recent {
                Some(file_id)
            } else {
                let res_rank = |bucket: Option<ResolutionBucket>| match bucket {
                    None => 0,
                    Some(ResolutionBucket::Sd) => 1,
                    Some(ResolutionBucket::Hd720) => 2,
                    Some(ResolutionBucket::FullHd1080) => 3,
                    Some(ResolutionBucket::Qhd1440) => 4,
                    Some(ResolutionBucket::Uhd4k) => 5,
                };
                let hdr_rank = |hdr: Option<HdrFormat>| match hdr {
                    None => 0,
                    Some(HdrFormat::Sdr) => 1,
                    Some(HdrFormat::Hlg) => 2,
                    Some(HdrFormat::Hdr10) => 3,
                    Some(HdrFormat::Hdr10Plus) => 4,
                    Some(HdrFormat::DolbyVision) => 5,
                };
                detail
                    .versions
                    .iter()
                    .max_by_key(|version| {
                        (
                            res_rank(version.resolution),
                            hdr_rank(version.file.metadata.hdr_format),
                            version.bit_rate_bps.unwrap_or(0),
                            version.file.id,
                        )
                    })
                    .map(|version| version.file.id)
            }
        };
        assert_eq!(
            detail.default_file_id, expected_default,
            "seed {seed} default"
        );
        let (_, latest) = latest_play(&movie_file_ids).unzip();
        let any_watched = movie_file_ids.iter().any(|file_id| {
            play.get(file_id).is_some_and(|state| {
                state.watched || (state.duration > 0 && state.position * 100 >= state.duration * 90)
            })
        });
        let expected_kind = match &latest {
            Some(state) if velox_model::library::is_in_progress(state.position, state.duration) => {
                PlayActionKind::Resume
            }
            _ if any_watched => PlayActionKind::Replay,
            _ => PlayActionKind::Play,
        };
        if let Some(action) = &detail.action {
            assert_eq!(action.kind, expected_kind, "seed {seed} action kind");
            assert_eq!(action.file_id, expected_default.unwrap());
            if expected_kind == PlayActionKind::Resume {
                assert_eq!(action.start_ms, latest.as_ref().unwrap().position);
            } else {
                assert_eq!(action.start_ms, 0);
            }
            assert!(action.available);
        } else {
            assert!(expected_default.is_none());
        }
        let continue_items = db.get_continue_watching(10).unwrap();
        for item in &continue_items {
            assert_eq!(
                item.file_id, item.action.file_id,
                "seed {seed} continue file"
            );
            assert_eq!(
                item.available, item.action.available,
                "seed {seed} continue available"
            );
            assert_eq!(
                item.position_ms, item.action.start_ms,
                "seed {seed} continue position"
            );
            assert_ne!(
                item.action.kind,
                PlayActionKind::Replay,
                "seed {seed} continue never replay"
            );
            if let Some(movie) = &item.movie {
                let movie_detail = db.get_movie_detail(movie.id).unwrap().unwrap();
                let detail_action = movie_detail.action.as_ref().unwrap();
                assert_eq!(&item.action, detail_action, "seed {seed} movie action");
                assert_eq!(item.file_id, detail_action.file_id);
                assert_eq!(item.available, detail_action.available);
                assert_eq!(item.position_ms, detail_action.start_ms);
            }
            if let Some(show) = &item.show {
                let show_detail = db.get_show_detail(show.id).unwrap().unwrap();
                let next_action = &show_detail.next_up.as_ref().unwrap().action;
                assert_eq!(&item.action, next_action, "seed {seed} show action");
                assert_eq!(item.file_id, next_action.file_id);
                assert_eq!(item.available, next_action.available);
                assert_eq!(item.position_ms, next_action.start_ms);
            }
        }
    }
}
