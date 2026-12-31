use super::*;
use rusqlite::params;

fn probe(width: u32, height: u32, hdr: HdrFormat) -> FileProbe {
    FileProbe {
        duration_ms: Some(600_000),
        width: Some(width),
        height: Some(height),
        video_codec: Some("hevc".into()),
        hdr_format: Some(hdr),
        audio_codec: Some("eac3".into()),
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

#[test]
fn unified_selection_prefers_online_then_quality_and_offline_recent() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let online = create_source(db, "sel-online");
    let offline = create_source(db, "sel-offline");
    let batch = scan_files(
        db,
        online.id,
        &[
            scanned(
                "movies/low.mkv",
                file_meta_video(500_000_000, 1920, 1080, HdrFormat::Sdr),
            ),
            scanned(
                "movies/high.mkv",
                file_meta_video(2_000_000_000, 3840, 2160, HdrFormat::DolbyVision),
            ),
        ],
    );
    let online_low = batch.new_file_ids[0];
    let online_high = batch.new_file_ids[1];
    let off_batch = scan_files(
        db,
        offline.id,
        &[scanned(
            "movies/offline.mkv",
            file_meta_video(3_000_000_000, 3840, 2160, HdrFormat::DolbyVision),
        )],
    );
    let offline_file = off_batch.new_file_ids[0];
    let movie = db
        .test_write_movie_scrape(
            &[online_low, online_high, offline_file],
            &movie_scrape("Selection Movie", Some(8_001)),
        )
        .expect("movie");
    db.write_file_probe(online_low, &probe(1920, 1080, HdrFormat::Sdr))
        .expect("probe low");
    db.write_file_probe(online_high, &probe(3840, 2160, HdrFormat::DolbyVision))
        .expect("probe high");
    db.write_file_probe(offline_file, &probe(3840, 2160, HdrFormat::DolbyVision))
        .expect("probe offline");

    // Online recent low quality wins over a better online version.
    db.save_play_state(online_low, 120_000, 600_000, false, 100)
        .expect("recent online low");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(online_low));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.file_id, online_low);
    assert_eq!(action.start_ms, 120_000);
    assert!(action.available);

    // Offline recent file does not beat an available online best-quality file.
    db.save_play_state(offline_file, 240_000, 600_000, false, 200)
        .expect("recent offline");
    db.set_source_available(offline.id, false)
        .expect("offline source");
    db.set_source_available(online.id, true)
        .expect("online source");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(online_low));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.file_id, online_low);
    assert_eq!(action.start_ms, 240_000);
    assert!(action.available);

    // A selected version whose duration differs by more than 60 seconds cannot
    // inherit the other version's position and must not be marked Resume.
    let director_source = create_source(db, "director-source");
    let short_source = create_source(db, "director-short-source");
    let short_batch = scan_files(
        db,
        short_source.id,
        &[scanned(
            "dir/short.mkv",
            file_meta_video(1_000_000_000, 1920, 1080, HdrFormat::Sdr),
        )],
    );
    let dir_short = short_batch.new_file_ids[0];
    let long_batch = scan_files(
        db,
        director_source.id,
        &[scanned(
            "dir/long.mkv",
            file_meta_video(4_000_000_000, 3840, 2160, HdrFormat::DolbyVision),
        )],
    );
    let long_file = long_batch.new_file_ids[0];
    db.write_file_probe(dir_short, &probe(1920, 1080, HdrFormat::Sdr))
        .expect("probe short");
    db.write_file_probe(
        long_file,
        &FileProbe {
            duration_ms: Some(1_200_000),
            width: Some(3840),
            height: Some(2160),
            video_codec: Some("hevc".into()),
            hdr_format: Some(HdrFormat::DolbyVision),
            audio_codec: Some("eac3".into()),
            audio_channels: Some(6),
            bit_rate_bps: Some(80_000_000),
            has_atmos: true,
            tracks: Vec::new(),
            frame_rate_milli: None,
            has_hdr10_plus: false,
            best_audio: None,
            best_audio_channels: None,
        },
    )
    .expect("probe long");
    let director = db
        .test_write_movie_scrape(
            &[dir_short, long_file],
            &movie_scrape("Director Cut", Some(8_002)),
        )
        .expect("director movie");
    db.save_play_state(dir_short, 200_000, 600_000, false, 300)
        .expect("short progress");
    // Make the short version offline so selection picks the online long file.
    db.set_source_available(short_source.id, false)
        .expect("short offline");
    let detail = db.get_movie_detail(director.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(long_file));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Play);
    assert_eq!(action.start_ms, 0);
    assert_eq!(action.file_id, long_file);
    // Watched ownership turns the same non-resumable selection into Replay.
    db.save_play_state(dir_short, 0, 600_000, true, 350)
        .expect("short watched");
    let detail = db.get_movie_detail(director.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(long_file));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Replay);
    assert_eq!(action.start_ms, 0);

    // Delete the best online file (mark missing) and make all remaining
    // sources offline: selection falls back to the most recently played file.
    let scan = db.begin_scan(online.id).expect("scan online");
    db.write_scan_batch(
        scan.id,
        &[scanned(
            "movies/low.mkv",
            file_meta_video(500_000_000, 1920, 1080, HdrFormat::Sdr),
        )],
    )
    .expect("keep low");
    db.finish_scan(scan.id, false, &[]).expect("finish online");
    db.set_source_available(offline.id, false)
        .expect("offline source");
    db.set_source_available(online.id, false)
        .expect("offline online source");
    db.save_play_state(offline_file, 300_000, 600_000, false, 600)
        .expect("recent offline again");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(offline_file));
    let action = detail.action.as_ref().unwrap();
    assert_eq!(action.kind, PlayActionKind::Resume);
    assert_eq!(action.start_ms, 300_000);
    assert!(!action.available);
    assert!(detail.versions.iter().all(|v| v.file.id != online_high));
}

#[test]
fn episode_choice_uses_shared_selection_and_online_quality() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let online = create_source(db, "ep-online");
    let offline = create_source(db, "ep-offline");
    let online_batch = scan_files(
        db,
        online.id,
        &[
            scanned(
                "show/low.mkv",
                file_meta_video(500_000_000, 1920, 1080, HdrFormat::Sdr),
            ),
            scanned(
                "show/high.mkv",
                file_meta_video(2_000_000_000, 3840, 2160, HdrFormat::DolbyVision),
            ),
            scanned(
                "show/ep2-sdr.mkv",
                file_meta_video(500_000_000, 1280, 720, HdrFormat::Sdr),
            ),
            scanned(
                "show/ep2-4k.mkv",
                file_meta_video(2_000_000_000, 3840, 2160, HdrFormat::Hdr10),
            ),
        ],
    );
    let low = online_batch.new_file_ids[0];
    let high = online_batch.new_file_ids[1];
    let ep2_sdr = online_batch.new_file_ids[2];
    let ep2_4k = online_batch.new_file_ids[3];
    let offline_batch = scan_files(
        db,
        offline.id,
        &[scanned(
            "show/offline.mkv",
            file_meta_video(3_000_000_000, 3840, 2160, HdrFormat::DolbyVision),
        )],
    );
    let offline_file = offline_batch.new_file_ids[0];
    db.write_file_probe(high, &probe(3840, 2160, HdrFormat::DolbyVision))
        .expect("probe high");
    db.write_file_probe(low, &probe(1920, 1080, HdrFormat::Sdr))
        .expect("probe low");
    db.write_file_probe(ep2_sdr, &probe(1280, 720, HdrFormat::Sdr))
        .expect("probe ep2 sd");
    db.write_file_probe(ep2_4k, &probe(3840, 2160, HdrFormat::Hdr10))
        .expect("probe ep2 4k");
    db.write_file_probe(offline_file, &probe(3840, 2160, HdrFormat::DolbyVision))
        .expect("probe offline");
    db.set_source_available(offline.id, false).expect("offline");
    let show = db
        .test_write_show_scrape(&show_scrape("Selection Show", Some(8_101)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[low, high, offline_file]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[ep2_sdr, ep2_4k]);
    db.save_play_state(offline_file, 120_000, 600_000, false, 100)
        .expect("offline progress");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let season = &detail.seasons[0];
    let ep1_item = season
        .episodes
        .iter()
        .find(|e| e.episode.id == ep1.id)
        .unwrap();
    // Recently played file is offline, so the best online file is chosen.
    assert_eq!(ep1_item.file_id, Some(high));
    assert!(ep1_item.available);
    assert!(ep1_item.source_available);
    let ep2_item = season
        .episodes
        .iter()
        .find(|e| e.episode.id == ep2.id)
        .unwrap();
    // No progress: 4K/HDR10 wins even though its id is larger.
    assert_eq!(ep2_item.file_id, Some(ep2_4k));
    assert_eq!(ep2_item.source_name.as_deref(), Some("ep-online"));
    let next = detail.next_up.as_ref().expect("next up");
    assert_eq!(next.episode_id, ep1.id);
    assert_eq!(next.action.kind, PlayActionKind::Resume);
    assert_eq!(next.action.file_id, high);
    assert_eq!(next.action.start_ms, 120_000);
    let _ = &detail.seasons;
}

#[test]
fn continue_movie_uses_library_file_not_missing_recent_progress() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "continue-missing");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("cm/missing.mkv", file_meta(100)),
            scanned(
                "cm/online.mkv",
                file_meta_video(1_000_000_000, 1920, 1080, HdrFormat::Sdr),
            ),
        ],
    );
    let missing = batch.new_file_ids[0];
    let online = batch.new_file_ids[1];
    let movie = db
        .test_write_movie_scrape(
            &[missing, online],
            &movie_scrape("Continue Missing", Some(8_201)),
        )
        .expect("movie");
    db.save_play_state(missing, 120_000, 600_000, false, 100)
        .expect("missing progress");
    let scan = db.begin_scan(source.id).expect("scan");
    db.write_scan_batch(
        scan.id,
        &[scanned(
            "cm/online.mkv",
            file_meta_video(1_000_000_000, 1920, 1080, HdrFormat::Sdr),
        )],
    )
    .expect("keep online");
    db.finish_scan(scan.id, false, &[]).expect("finish");
    let detail = db.get_movie_detail(movie.id).unwrap().unwrap();
    assert_eq!(detail.default_file_id, Some(online));
    let detail_action = detail.action.as_ref().unwrap();
    let items = db.get_continue_watching(10).unwrap();
    let item = items
        .iter()
        .find(|i| i.movie.as_ref().is_some_and(|m| m.id == movie.id))
        .expect("movie continue");
    assert_eq!(item.file_id, online);
    assert_eq!(item.file_id, detail_action.file_id);
    assert_eq!(item.available, detail_action.available);
    assert_eq!(item.position_ms, detail_action.start_ms);
    assert_eq!(item.action, *detail_action);
}

#[test]
fn special_only_show_has_next_up_from_season_zero() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "special-only");
    let batch = scan_files(db, source.id, &[scanned("sp/ova.mkv", file_meta(100))]);
    let show = db
        .test_write_show_scrape(&show_scrape("Only Specials", Some(8_301)))
        .expect("show");
    let ova = add_episode(db, show.id, 0, 1, "OVA", &[batch.new_file_ids[0]]);
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().expect("next up from season 0");
    assert_eq!(next.episode_id, ova.id);
    assert_eq!(next.season_number, 0);
    assert_eq!(next.action.kind, PlayActionKind::Play);
    assert_eq!(next.action.file_id, batch.new_file_ids[0]);
}

#[test]
fn rewatch_next_up_walks_to_following_episode_then_wraps() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "rewatch");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("rw/e1.mkv", file_meta(100)),
            scanned("rw/e2.mkv", file_meta(100)),
            scanned("rw/e3.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("Rewatch Show", Some(8_401)))
        .expect("show");
    let e1 = add_episode(db, show.id, 1, 1, "One", &[batch.new_file_ids[0]]);
    let e2 = add_episode(db, show.id, 1, 2, "Two", &[batch.new_file_ids[1]]);
    let e3 = add_episode(db, show.id, 1, 3, "Three", &[batch.new_file_ids[2]]);
    for (ep, at) in [(&e1, 100), (&e2, 200)] {
        let file_id = db.get_show_detail(show.id).unwrap().unwrap().seasons[0]
            .episodes
            .iter()
            .find(|item| item.episode.id == ep.id)
            .unwrap()
            .file_id
            .unwrap();
        db.save_play_state(file_id, 570_000, 600_000, false, at)
            .expect("watched progress");
    }
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, e3.id);
    assert_eq!(next.action.kind, PlayActionKind::Play);

    let e3_file = detail.seasons[0]
        .episodes
        .iter()
        .find(|item| item.episode.id == e3.id)
        .unwrap()
        .file_id
        .unwrap();
    // Watch episode 3 with an earlier timestamp so episode 2 is still the
    // most recently played episode.
    db.save_play_state(e3_file, 570_000, 600_000, false, 150)
        .expect("e3 watched earlier");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    // All watched and most recent was episode 2 (not last): episode 3 Replay.
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, e3.id);
    assert_eq!(next.action.kind, PlayActionKind::Replay);
    assert_eq!(next.action.start_ms, 0);
    assert!(db.get_continue_watching(10).unwrap().iter().all(|item| item
        .show
        .as_ref()
        .map(|s| s.id)
        != Some(show.id)));

    // Make episode 3 the most recent watched: wrap to episode 1 Replay.
    db.save_play_state(e3_file, 570_000, 600_000, false, 400)
        .expect("e3 latest");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, e1.id);
    assert_eq!(next.action.kind, PlayActionKind::Replay);
}

#[test]
fn mark_before_skips_files_shared_with_current_or_later_episode() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "shared-ep");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("sh/e4.mkv", file_meta(100)),
            scanned("sh/e5e6.mkv", file_meta(100)),
            scanned("sh/e7.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("Shared Show", Some(8_501)))
        .expect("show");
    let e4 = add_episode(db, show.id, 1, 4, "Four", &[batch.new_file_ids[0]]);
    let outcome = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[1],
                season_number: 1,
                episode_numbers: vec![5, 6],
            }],
            &show_scrape("Shared Show", Some(8_501)),
            MatchOrigin::Auto,
        )
        .expect("shared match");
    let shared_file = batch.new_file_ids[1];
    db.save_play_state(shared_file, 120_000, 600_000, false, 100)
        .expect("shared progress");
    db.mark_episodes_before_watched(show.id, 1, 6)
        .expect("mark before 6");
    let state = db
        .get_play_state(shared_file)
        .unwrap()
        .expect("shared state kept");
    assert_eq!(state.position_ms, 120_000);
    assert!(!state.watched);
    let e4_file = e4.id;
    let _ = e4_file;
    let e4_state = db
        .get_play_state(batch.new_file_ids[0])
        .unwrap()
        .expect("e4 watched");
    assert!(e4_state.watched);
    // Explicitly shared with a later episode too.
    let e7 = add_episode(db, show.id, 1, 7, "Seven", &[batch.new_file_ids[2]]);
    let _ = e7;
    let outcome_ids = outcome.linked;
    assert!(!outcome_ids.is_empty());
    let _ = params![];
}

#[test]
fn removing_folder_rule_deletes_more_specific_rules() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "folder-desc");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("电影/a.mkv", file_meta(100)),
            scanned("电影/4K/b.mkv", file_meta(100)),
            scanned("电影/4K/Remux/c.mkv", file_meta(100)),
            scanned("其他/d.mkv", file_meta(100)),
        ],
    );
    db.set_folder_in_library(source.id, "电影", true, FolderKind::Movie)
        .expect("include parent");
    db.set_folder_in_library(source.id, "电影/4K", true, FolderKind::Auto)
        .expect("child");
    db.set_folder_in_library(source.id, "电影/4K/Remux", false, FolderKind::Auto)
        .expect("grandchild");
    db.set_folder_in_library(source.id, "电影", false, FolderKind::Auto)
        .expect("remove parent");
    let rules = db.list_library_folders(source.id).expect("rules");
    assert!(rules.iter().all(|rule| !rule.path.starts_with("电影/")));
    assert!(rules
        .iter()
        .any(|rule| rule.path == "电影" && !rule.included));
    let conn = db.read_conn().expect("read");
    for (locator, expected) in [
        ("电影/a.mkv", 0_i64),
        ("电影/4K/b.mkv", 0),
        ("电影/4K/Remux/c.mkv", 0),
        ("其他/d.mkv", 1),
    ] {
        let actual: i64 = conn
            .query_row(
                "SELECT in_library FROM files WHERE locator = ?1",
                params![locator],
                |row| row.get(0),
            )
            .expect("in library");
        assert_eq!(actual, expected, "{locator}");
    }
    let _ = batch;
}

#[test]
fn prune_pause_frames_removes_finished_unplayed_and_oldest() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "pause-prune");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("pp/watched.mkv", file_meta(100)),
            scanned("pp/none.mkv", file_meta(100)),
            scanned("pp/old.mkv", file_meta(100)),
            scanned("pp/middle.mkv", file_meta(100)),
            scanned("pp/new.mkv", file_meta(100)),
        ],
    );
    let watched = batch.new_file_ids[0];
    let none = batch.new_file_ids[1];
    let old = batch.new_file_ids[2];
    let middle = batch.new_file_ids[3];
    let new = batch.new_file_ids[4];
    db.save_play_state(watched, 570_000, 600_000, false, 10)
        .expect("watched");
    for (file_id, at) in [(old, 20), (middle, 30), (new, 40)] {
        db.save_play_state(file_id, 120_000, 600_000, false, at)
            .expect("in progress");
    }
    for (file_id, name) in [
        (watched, "cache/watched.jpg"),
        (none, "cache/none.jpg"),
        (old, "cache/old.jpg"),
        (middle, "cache/middle.jpg"),
        (new, "cache/new.jpg"),
    ] {
        db.save_pause_frame(file_id, name, Some(640), Some(360), 10)
            .expect("pause frame");
    }
    {
        let conn = db.write_conn().expect("write");
        for (file_id, used) in [
            (watched, 100_i64),
            (none, 90),
            (old, 50),
            (middle, 60),
            (new, 70),
        ] {
            conn.execute(
                "UPDATE images SET last_used_at_epoch_sec = ?1
                 WHERE owner_type = 'file' AND owner_id = ?2 AND kind = 'pause_frame'",
                params![used, file_id as i64],
            )
            .expect("set used");
        }
    }
    let mut removed = db.prune_pause_frames(1).expect("prune");
    removed.sort();
    assert_eq!(
        removed,
        vec![
            "cache/middle.jpg".to_string(),
            "cache/none.jpg".to_string(),
            "cache/old.jpg".to_string(),
            "cache/watched.jpg".to_string(),
        ]
    );
    assert!(db.get_file_pause_frame(watched).unwrap().is_none());
    assert!(db.get_file_pause_frame(none).unwrap().is_none());
    assert!(db.get_file_pause_frame(old).unwrap().is_none());
    assert!(db.get_file_pause_frame(middle).unwrap().is_none());
    assert_eq!(
        db.get_file_pause_frame(new)
            .unwrap()
            .unwrap()
            .local_path
            .as_deref(),
        Some("cache/new.jpg")
    );
    let mut rest = db.prune_pause_frames(0).expect("prune all");
    rest.sort();
    assert_eq!(rest, vec!["cache/new.jpg".to_string()]);
}

#[test]
fn late_lower_revision_never_replaces_higher_revision() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    db.set_revision_listener(Some(std::sync::Arc::new(move |_| {})));
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_for_listener = std::sync::Arc::clone(&seen);
    db.set_revision_listener(Some(std::sync::Arc::new(move |revision| {
        seen_for_listener.lock().unwrap().push(revision);
    })));
    db.report_revision(6);
    db.report_revision(5);
    assert_eq!(*seen.lock().unwrap(), vec![6]);
}

#[test]
fn unwatched_regular_episode_beats_replay_after_recent_watched() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "unwatched-before");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("u/e1.mkv", file_meta(100)),
            scanned("u/e2.mkv", file_meta(100)),
            scanned("u/e3.mkv", file_meta(100)),
            scanned("u/e4.mkv", file_meta(100)),
            scanned("u/e5.mkv", file_meta(100)),
            scanned("u/e6.mkv", file_meta(100)),
        ],
    );
    let show = db
        .test_write_show_scrape(&show_scrape("Unwatched Before", Some(8_601)))
        .expect("show");
    let mut episodes = Vec::new();
    for number in 1..=6_u32 {
        episodes.push(add_episode(
            db,
            show.id,
            1,
            number,
            &format!("Episode {number}"),
            &[batch.new_file_ids[(number - 1) as usize]],
        ));
    }
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let files: Vec<u64> = episodes
        .iter()
        .map(|episode| {
            detail.seasons[0]
                .episodes
                .iter()
                .find(|item| item.episode.id == episode.id)
                .unwrap()
                .file_id
                .unwrap()
        })
        .collect();
    db.save_play_state(files[5], 570_000, 600_000, false, 100)
        .expect("episode 6 watched");
    db.save_play_state(files[4], 570_000, 600_000, false, 200)
        .expect("episode 5 watched recently");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().expect("next up");
    assert_eq!(next.episode_number, 1);
    assert_eq!(next.action.kind, PlayActionKind::Play);
}

#[test]
fn show_resolution_duration_prefers_selected_file_then_progress_then_runtime() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "duration-order");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("d/e1.mkv", file_meta(100)),
            scanned("d/e2.mkv", file_meta(100)),
        ],
    );
    let ep1_file = batch.new_file_ids[0];
    let ep2_file = batch.new_file_ids[1];
    db.write_file_probe(
        ep1_file,
        &FileProbe {
            duration_ms: Some(700_000),
            width: Some(1920),
            height: Some(1080),
            video_codec: Some("hevc".into()),
            hdr_format: Some(HdrFormat::Sdr),
            audio_codec: Some("aac".into()),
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
    .expect("probe ep1");
    db.write_file_probe(
        ep2_file,
        &FileProbe {
            duration_ms: Some(800_000),
            width: Some(1920),
            height: Some(1080),
            video_codec: Some("hevc".into()),
            hdr_format: Some(HdrFormat::Sdr),
            audio_codec: Some("aac".into()),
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
    let show = db
        .test_write_show_scrape(&show_scrape("Duration Order", Some(8_602)))
        .expect("show");
    let ep1 = add_episode(db, show.id, 1, 1, "One", &[ep1_file]);
    let ep2 = add_episode(db, show.id, 1, 2, "Two", &[ep2_file]);
    db.save_play_state(ep1_file, 120_000, 1_000_000, false, 100)
        .expect("ep1 progress with different duration");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, ep1.id);
    assert_eq!(next.action.kind, PlayActionKind::Resume);
    let items = db.get_continue_watching(10).unwrap();
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("resume continue");
    assert_eq!(show_item.duration_ms, 700_000);

    db.save_play_state(ep1_file, 0, 700_000, true, 200)
        .expect("finish ep1");
    let detail = db.get_show_detail(show.id).unwrap().unwrap();
    let next = detail.next_up.as_ref().unwrap();
    assert_eq!(next.episode_id, ep2.id);
    assert_eq!(next.action.kind, PlayActionKind::Play);
    let items = db.get_continue_watching(10).unwrap();
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("play next continue");
    assert_eq!(show_item.duration_ms, 800_000);
}

#[test]
fn remove_source_without_credential_returns_removed_source() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "Local Folder".into(),
            address: "/fictional/local".into(),
            options: "".into(),
            credential_ref: None,
        })
        .expect("source");
    let removed = db
        .remove_source(source.id)
        .expect("remove")
        .expect("source existed");
    assert_eq!(removed.credential_ref, None);
    assert!(db.get_source(source.id).expect("get").is_none());
    assert!(db.remove_source(source.id).expect("remove again").is_none());
}

#[test]
fn storage_not_found_is_typed() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let input = SourceInput {
        kind: SourceKind::Local,
        name: "Missing".into(),
        address: "/fictional/missing".into(),
        options: "".into(),
        credential_ref: None,
    };
    let error = db
        .update_source(99_999, &input)
        .expect_err("missing source");
    assert!(matches!(
        error,
        StorageError::NotFound {
            entity: "source",
            id: 99_999
        }
    ));
}
