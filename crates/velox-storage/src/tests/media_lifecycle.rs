use super::*;
use crate::StorageError;
use rusqlite::params;
use velox_model::library::*;

fn episode_id_by_number(db: &VeloxDatabase, show_id: u64, season: u32, number: u32) -> u64 {
    db.get_show_detail(show_id)
        .expect("show detail")
        .expect("show")
        .seasons
        .into_iter()
        .flat_map(|season| season.episodes.into_iter())
        .find(|item| item.episode.season_number == season && item.episode.episode_number == number)
        .expect("episode")
        .episode
        .id
}

fn file_match_state(db: &VeloxDatabase, file_id: u64) -> FileMatchState {
    db.get_play_state(file_id).ok();
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT match_state FROM files WHERE id = ?1",
            params![file_id as i64],
            |row| row.get::<_, String>(0),
        )
        .map(|raw| match raw.as_str() {
            "pending" => FileMatchState::Pending,
            "auto" => FileMatchState::Auto,
            "manual" => FileMatchState::Manual,
            other => panic!("unknown state {other}"),
        })
        .expect("match state")
}

#[test]
fn merge_movies_progress_follows_file_and_empty_movie_disappears() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "merge");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("a.mkv", file_meta(100)),
            scanned("b.mkv", file_meta(200)),
        ],
    );
    let file_a = batch.new_file_ids[0];
    let file_b = batch.new_file_ids[1];
    let movie_a = db
        .write_movie_match(
            &[file_a],
            &movie_scrape("Movie A", Some(2001)),
            MatchOrigin::Auto,
        )
        .expect("match a")
        .item
        .expect("movie a");
    let movie_b = db
        .write_movie_match(
            &[file_b],
            &movie_scrape("Movie B", Some(2002)),
            MatchOrigin::Auto,
        )
        .expect("match b")
        .item
        .expect("movie b");
    db.save_play_state(file_a, 120_000, 600_000, false, 100)
        .expect("state a");
    db.save_play_state(file_b, 300_000, 600_000, false, 200)
        .expect("state b");
    db.link_files(
        &[file_b],
        &FileTarget::Movie(movie_a.id),
        MatchOrigin::Manual,
    )
    .expect("merge b into a");
    assert!(db.get_movie(movie_b.id).expect("old movie").is_none());
    let progress = db
        .get_movie_progress(movie_a.id)
        .expect("progress")
        .expect("row");
    assert_eq!(progress.file_id, file_b);
    assert_eq!(progress.position_ms, 300_000);
    assert_eq!(progress.last_played_at_epoch_sec, Some(200));
    let detail = db
        .get_movie_detail(movie_a.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 2);
    assert!(detail
        .versions
        .iter()
        .any(|version| version.file.id == file_b && version.manual_link));
}

#[test]
fn episode_rematch_moves_progress_and_clears_old_association() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "episode-rematch");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("fx.mkv", file_meta(100)),
            scanned("fy.mkv", file_meta(100)),
        ],
    );
    let file_x = batch.new_file_ids[0];
    let file_y = batch.new_file_ids[1];
    let show_one = db
        .write_show_match(
            &[ShowFile {
                file_id: file_x,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Show One", Some(2101)),
            MatchOrigin::Auto,
        )
        .expect("show one")
        .item
        .expect("show one item");
    let old_episode = episode_id_by_number(db, show_one.id, 1, 1);
    let show_two = db
        .write_show_match(
            &[ShowFile {
                file_id: file_y,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Show Two", Some(2102)),
            MatchOrigin::Auto,
        )
        .expect("show two")
        .item
        .expect("show two item");
    db.save_play_state(file_x, 120_000, 2_400_000, false, 100)
        .expect("progress x");
    let outcome = db
        .write_show_match(
            &[ShowFile {
                file_id: file_x,
                season_number: 1,
                episode_numbers: vec![2],
            }],
            &show_scrape("Show Two", Some(2102)),
            MatchOrigin::Auto,
        )
        .expect("rematch auto");
    assert!(outcome.linked.contains(&file_x));
    assert!(db.get_show(show_one.id).expect("old show").is_none());
    assert!(db.get_episode(old_episode).expect("old ep").is_none());
    let episode_two = episode_id_by_number(db, show_two.id, 1, 2);
    let progress = db
        .get_episode_progress(episode_two)
        .expect("progress")
        .expect("row");
    assert_eq!(progress.position_ms, 120_000);
    assert_eq!(progress.file_id, file_x);
    assert_eq!(file_match_state(db, file_x), FileMatchState::Auto);
    assert!(db
        .get_episode_progress(old_episode)
        .expect("old progress")
        .is_none());

    // Manual rematch to a different episode clears the auto association.
    let episode_one = db
        .write_episode_scrape(show_two.id, 1, &episode_scrape(1, "Pilot", Some(2211)))
        .expect("metadata ep1");
    db.link_files(
        &[file_x],
        &FileTarget::Episodes(vec![episode_one.id]),
        MatchOrigin::Manual,
    )
    .expect("manual rematch");
    assert!(db
        .get_episode(episode_two)
        .expect("auto ep removed")
        .is_none());
    assert_eq!(
        db.get_episode_progress(episode_one.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    assert_eq!(file_match_state(db, file_x), FileMatchState::Manual);
}

#[test]
fn relink_updates_library_watched_and_last_played_immediately() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "relink-list");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("x.mkv", file_meta(100)),
            scanned("y.mkv", file_meta(100)),
        ],
    );
    let file_x = batch.new_file_ids[0];
    let file_y = batch.new_file_ids[1];
    let movie_x = db
        .write_movie_match(
            &[file_x],
            &movie_scrape("Movie X", Some(2301)),
            MatchOrigin::Auto,
        )
        .expect("x")
        .item
        .expect("x item");
    let movie_y = db
        .write_movie_match(
            &[file_y],
            &movie_scrape("Movie Y", Some(2302)),
            MatchOrigin::Auto,
        )
        .expect("y")
        .item
        .expect("y item");
    db.save_play_state(file_x, 570_000, 600_000, false, 100)
        .expect("watched x");
    db.save_play_state(file_y, 10_000, 600_000, false, 200)
        .expect("opened y");
    db.link_files(
        &[file_x],
        &FileTarget::Movie(movie_y.id),
        MatchOrigin::Manual,
    )
    .expect("move x to y");
    assert!(db.get_movie(movie_x.id).expect("x gone").is_none());
    let page = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(MediaType::Movie),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("page");
    let item = page
        .items
        .iter()
        .find(|item| item.id == movie_y.id)
        .expect("movie y");
    assert!(item.watched);
    assert_eq!(item.last_played_at_epoch_sec, Some(200));
    let detail = db
        .get_movie_detail(movie_y.id)
        .expect("detail")
        .expect("movie");
    let progress = detail.progress.expect("progress");
    assert_eq!(progress.file_id, file_y);
    assert_eq!(progress.position_ms, 10_000);
    assert!(progress.watched);

    db.mark_movie_watched(movie_y.id, false).expect("unwatch");
    let item = db
        .get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(MediaType::Movie),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("page after unwatch")
        .items
        .into_iter()
        .find(|item| item.id == movie_y.id)
        .expect("movie y after");
    assert!(!item.watched);
    assert_eq!(item.last_played_at_epoch_sec, None);
}

#[test]
fn saving_after_file_is_matched_shows_latest_movie_position() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "mid-play");
    let batch = scan_files(db, source.id, &[scanned("mid.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    assert!(db
        .save_play_state(file_id, 120_000, 600_000, false, 100)
        .expect("save before match"));
    let movie = db
        .write_movie_match(
            &[file_id],
            &movie_scrape("Mid Play", Some(2401)),
            MatchOrigin::Auto,
        )
        .expect("match")
        .item
        .expect("movie");
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("progress")
            .expect("row")
            .position_ms,
        120_000
    );
    assert!(db
        .save_play_state(file_id, 240_000, 600_000, false, 200)
        .expect("save after match"));
    let progress = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("row");
    assert_eq!(progress.position_ms, 240_000);
    assert_eq!(progress.last_played_at_epoch_sec, Some(200));
    assert_eq!(progress.file_id, file_id);
}

#[test]
fn split_movie_separates_progress_and_rejects_all_files() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "split");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("one.mkv", file_meta(100)),
            scanned("two.mkv", file_meta(200)),
        ],
    );
    let file_one = batch.new_file_ids[0];
    let file_two = batch.new_file_ids[1];
    let mut scrape = movie_scrape("Original Split", Some(2501));
    scrape.overview = Some("Old overview".to_string());
    scrape.people = vec![CreditInput {
        name: "Credit Person".to_string(),
        tmdb_id: Some(2502),
        role: "cast".to_string(),
        department: None,
        character: None,
        order: 1,
    }];
    scrape.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/old.jpg".to_string()),
        local_path: None,
        width: Some(300),
        height: Some(450),
        size_bytes: 100,
        last_used_at_epoch_sec: None,
    }];
    let movie = db
        .write_movie_match(&[file_one, file_two], &scrape, MatchOrigin::Auto)
        .expect("movie")
        .item
        .expect("movie item");
    db.save_play_state(file_one, 100_000, 600_000, false, 100)
        .expect("state one");
    db.save_play_state(file_two, 300_000, 600_000, false, 200)
        .expect("state two");
    let split = db
        .split_movie(movie.id, &[file_two], "Separate Film", Some(2000))
        .expect("split");
    assert_ne!(split.id, movie.id);
    assert_eq!(split.title, "Separate Film");
    assert_eq!(split.year, Some(2000));
    assert_eq!(split.match_status, MatchStatus::Unmatched);
    assert_eq!(split.tmdb_id, None);
    assert_eq!(split.imdb_id, None);
    assert_eq!(split.overview, None);
    assert!(split.genres.is_empty());
    assert!(db
        .list_images(MediaRef::Movie(split.id))
        .expect("images")
        .is_empty());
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
    assert_eq!(
        db.get_movie_progress(movie.id)
            .expect("old progress")
            .expect("row")
            .position_ms,
        100_000
    );
    let new_progress = db
        .get_movie_progress(split.id)
        .expect("new progress")
        .expect("row");
    assert_eq!(new_progress.position_ms, 300_000);
    assert_eq!(new_progress.file_id, file_two);
    assert_eq!(file_match_state(db, file_two), FileMatchState::Manual);
    assert_eq!(file_match_state(db, file_one), FileMatchState::Auto);
    assert!(matches!(
        db.split_movie(movie.id, &[file_one], "Bad", None),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.split_movie(movie.id, &[], "Bad", None),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.split_movie(movie.id, &[file_two], "Bad", None),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.split_movie(split.id, &[file_two], "Bad", None),
        Err(StorageError::InvalidState(_))
    ));
}

#[test]
fn manual_mark_earlier_episode_does_not_change_continue_start() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "continue-mark");
    let scanned_files: Vec<ScannedFile> = (0..11)
        .map(|index| scanned(&format!("e{index}.mkv"), file_meta(100 + index)))
        .collect();
    let batch = scan_files(db, source.id, &scanned_files);
    let show_files: Vec<ShowFile> = batch
        .new_file_ids
        .iter()
        .enumerate()
        .map(|(index, file_id)| ShowFile {
            file_id: *file_id,
            season_number: 1,
            episode_numbers: vec![index as u32 + 1],
        })
        .collect();
    let show = db
        .write_show_match(
            &show_files,
            &show_scrape("Continue Show", Some(2601)),
            MatchOrigin::Auto,
        )
        .expect("show")
        .item
        .expect("show item");
    let episode_3 = episode_id_by_number(db, show.id, 1, 3);
    let file_10 = batch.new_file_ids[9];
    let file_11 = batch.new_file_ids[10];
    db.save_play_state(file_10, 2_280_000, 2_400_000, false, 100)
        .expect("finish ep10");
    db.mark_episode_watched_at(episode_3, true, 900)
        .expect("mark ep3");
    let items = db.get_continue_watching(10).expect("continue");
    let show_item = items
        .iter()
        .find(|item| item.show.as_ref().map(|s| s.id) == Some(show.id))
        .expect("show item");
    assert_eq!(show_item.episode.as_ref().expect("ep").episode_number, 11);
    assert_eq!(show_item.file_id, file_11);
    assert_eq!(show_item.last_activity_at_epoch_sec, 100);
    assert_eq!(show_item.position_ms, 0);
}

#[test]
fn show_survives_finishing_last_special_or_deleting_watched_file() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "show-survive");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("special.mkv", file_meta(100)),
            scanned("ep1.mkv", file_meta(200)),
            scanned("ep2.mkv", file_meta(300)),
        ],
    );
    let special_show = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[0],
                season_number: 0,
                episode_numbers: vec![1],
            }],
            &show_scrape("Special Show", Some(2701)),
            MatchOrigin::Auto,
        )
        .expect("special show")
        .item
        .expect("special show item");
    db.save_play_state(batch.new_file_ids[0], 2_280_000, 2_400_000, false, 100)
        .expect("finish special");
    assert!(db.get_show(special_show.id).expect("show").is_some());
    let page = db.get_library_page(&LibraryQuery::default()).expect("page");
    let item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Show && item.id == special_show.id)
        .expect("special show visible");
    assert!(item.watched);

    let show = db
        .write_show_match(
            &[
                ShowFile {
                    file_id: batch.new_file_ids[1],
                    season_number: 1,
                    episode_numbers: vec![1],
                },
                ShowFile {
                    file_id: batch.new_file_ids[2],
                    season_number: 1,
                    episode_numbers: vec![2],
                },
            ],
            &show_scrape("Regular Show", Some(2702)),
            MatchOrigin::Auto,
        )
        .expect("regular show")
        .item
        .expect("regular show item");
    let episode_one = episode_id_by_number(db, show.id, 1, 1);
    db.save_play_state(batch.new_file_ids[1], 2_280_000, 2_400_000, false, 100)
        .expect("finish ep1");
    db.write_conn()
        .expect("write")
        .execute(
            "DELETE FROM files WHERE id = ?1",
            params![batch.new_file_ids[1] as i64],
        )
        .expect("delete watched file");
    assert!(db.get_show(show.id).expect("show").is_some());
    assert!(db.get_episode(episode_one).expect("episode").is_some());
    let page = db
        .get_library_page(&LibraryQuery::default())
        .expect("page after delete");
    let item = page
        .items
        .iter()
        .find(|item| item.media_type == MediaType::Show && item.id == show.id)
        .expect("show still visible");
    assert!(!item.watched);
    let detail = db.get_show_detail(show.id).expect("detail").expect("show");
    let visible: Vec<u32> = detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .map(|item| item.episode.episode_number)
        .collect();
    assert_eq!(visible, vec![2]);
}

#[test]
fn show_rematch_creates_clean_placeholders_and_later_scrape_fills() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "show-placeholder");
    let batch = scan_files(db, source.id, &[scanned("show.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let old_show = db
        .write_show_match(
            &[ShowFile {
                file_id,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Old Show", Some(2801)),
            MatchOrigin::Auto,
        )
        .expect("old show")
        .item
        .expect("old show item");
    let old_episode = db
        .write_episode_scrape(old_show.id, 1, &episode_scrape(1, "Old Title", Some(2811)))
        .expect("old episode metadata")
        .id;
    let outcome = db
        .write_show_match(
            &[ShowFile {
                file_id,
                season_number: 1,
                episode_numbers: vec![1, 2],
            }],
            &show_scrape("New Show", Some(2802)),
            MatchOrigin::Auto,
        )
        .expect("new show");
    let new_show = outcome.item.expect("new show item");
    assert_ne!(new_show.id, old_show.id);
    assert!(db.get_show(old_show.id).expect("old show").is_none());
    assert!(db
        .get_episode(old_episode)
        .expect("old episode gone")
        .is_none());
    let detail = db
        .get_show_detail(new_show.id)
        .expect("detail")
        .expect("new show");
    let episodes: Vec<_> = detail
        .seasons
        .iter()
        .flat_map(|season| season.episodes.iter())
        .collect();
    assert_eq!(episodes.len(), 2);
    for item in &episodes {
        assert_eq!(item.episode.title, "");
        assert_eq!(item.episode.tmdb_id, None);
        assert_eq!(item.episode.match_status, MatchStatus::Unmatched);
        assert_eq!(item.episode.original_title, None);
        assert_eq!(item.episode.overview, None);
    }
    let episode_one = episode_id_by_number(db, new_show.id, 1, 1);
    let filled = db
        .write_episode_scrape(
            new_show.id,
            1,
            &episode_scrape(1, "Filled Title", Some(2821)),
        )
        .expect("fill");
    assert_eq!(filled.id, episode_one);
    assert_eq!(filled.title, "Filled Title");
    assert_eq!(filled.tmdb_id, Some(2821));
    assert_eq!(filled.match_status, MatchStatus::Auto);
}

#[test]
fn auto_match_skips_manual_files_for_movie_episode_and_none() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "auto-skip");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("m0.mkv", file_meta(100)),
            scanned("m1.mkv", file_meta(100)),
            scanned("e.mkv", file_meta(100)),
            scanned("n.mkv", file_meta(100)),
        ],
    );
    let file_m0 = batch.new_file_ids[0];
    let file_m1 = batch.new_file_ids[1];
    let file_ep = batch.new_file_ids[2];
    let file_none = batch.new_file_ids[3];
    let movie = db
        .write_movie_match(
            &[file_m0],
            &movie_scrape("Manual Movie", Some(2901)),
            MatchOrigin::Auto,
        )
        .expect("movie")
        .item
        .expect("movie item");
    db.link_files(
        &[file_m1],
        &FileTarget::Movie(movie.id),
        MatchOrigin::Manual,
    )
    .expect("manual movie link");
    let show = db
        .write_show_match(
            &[ShowFile {
                file_id: file_ep,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Manual Show", Some(2902)),
            MatchOrigin::Auto,
        )
        .expect("show")
        .item
        .expect("show item");
    let episode = episode_id_by_number(db, show.id, 1, 1);
    db.link_files(
        &[file_ep],
        &FileTarget::Episodes(vec![episode]),
        MatchOrigin::Manual,
    )
    .expect("manual episode link");
    db.link_files(&[file_none], &FileTarget::None, MatchOrigin::Manual)
        .expect("manual none");

    let before = (
        file_match_state(db, file_m1),
        file_match_state(db, file_ep),
        file_match_state(db, file_none),
    );
    assert_eq!(
        before,
        (
            FileMatchState::Manual,
            FileMatchState::Manual,
            FileMatchState::Manual
        )
    );

    let movie_out = db
        .write_movie_match(
            &[file_m1],
            &movie_scrape("Other Movie", Some(2991)),
            MatchOrigin::Auto,
        )
        .expect("auto movie");
    assert!(movie_out.item.is_none());
    assert!(movie_out.linked.is_empty());
    assert_eq!(movie_out.skipped, vec![file_m1]);
    let movie_links: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM movie_files WHERE file_id = ?1 AND movie_id = ?2",
            params![file_m1 as i64, movie.id as i64],
            |row| row.get(0),
        )
        .expect("movie links");
    assert_eq!(movie_links, 1);

    let show_out = db
        .write_show_match(
            &[ShowFile {
                file_id: file_ep,
                season_number: 1,
                episode_numbers: vec![9],
            }],
            &show_scrape("Other Show", Some(2992)),
            MatchOrigin::Auto,
        )
        .expect("auto show");
    assert!(show_out.item.is_none());
    assert!(show_out.linked.is_empty());
    assert_eq!(show_out.skipped, vec![file_ep]);
    let ep_links: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM episode_files WHERE file_id = ?1 AND episode_id = ?2",
            params![file_ep as i64, episode as i64],
            |row| row.get(0),
        )
        .expect("episode links");
    assert_eq!(ep_links, 1);
    let new_episodes: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM episodes WHERE show_id = ?1 AND episode_number = 9",
            params![show.id as i64],
            |row| row.get(0),
        )
        .expect("new episodes");
    assert_eq!(new_episodes, 0);

    let none_out = db
        .write_movie_match(
            &[file_none],
            &movie_scrape("None Movie", Some(2993)),
            MatchOrigin::Auto,
        )
        .expect("auto none");
    assert!(none_out.item.is_none());
    assert_eq!(none_out.skipped, vec![file_none]);
    let none_links: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT (SELECT COUNT(*) FROM movie_files WHERE file_id = ?1) + (SELECT COUNT(*) FROM episode_files WHERE file_id = ?1)",
            params![file_none as i64],
            |row| row.get(0),
        )
        .expect("none links");
    assert_eq!(none_links, 0);
    let none_show = db
        .write_show_match(
            &[ShowFile {
                file_id: file_none,
                season_number: 1,
                episode_numbers: Vec::new(),
            }],
            &show_scrape("Ignored Show", Some(2994)),
            MatchOrigin::Auto,
        )
        .expect("auto detach");
    assert!(none_show.item.is_none());
    assert_eq!(none_show.skipped, vec![file_none]);
    assert_eq!(
        (
            file_match_state(db, file_m1),
            file_match_state(db, file_ep),
            file_match_state(db, file_none)
        ),
        before
    );
}

#[test]
fn scrape_missing_ids_and_overview_keeps_existing_metadata() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "metadata-keep");
    let batch = scan_files(db, source.id, &[scanned("keep.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let mut full = movie_scrape("Full Movie", Some(3001));
    full.original_title = Some("Original Title".to_string());
    full.overview = Some("Original overview".to_string());
    full.runtime_ms = Some(620_000);
    full.rating = Some(8.4);
    full.genres = vec!["Drama".to_string()];
    full.people = vec![CreditInput {
        name: "Kept Person".to_string(),
        tmdb_id: Some(3002),
        role: "cast".to_string(),
        department: None,
        character: None,
        order: 1,
    }];
    full.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/kept.jpg".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 10,
        last_used_at_epoch_sec: None,
    }];
    let movie = db
        .write_movie_match(&[file_id], &full, MatchOrigin::Auto)
        .expect("full")
        .item
        .expect("movie");
    let mut bare = movie_scrape("Full Movie", None);
    bare.imdb_id = Some("tt003001".to_string());
    bare.overview = None;
    bare.original_title = None;
    bare.runtime_ms = None;
    bare.rating = None;
    bare.genres = Vec::new();
    bare.people = Vec::new();
    bare.images = Vec::new();
    let after = db
        .write_movie_match(&[file_id], &bare, MatchOrigin::Auto)
        .expect("bare")
        .item
        .expect("same movie");
    assert_eq!(after.id, movie.id);
    assert_eq!(after.tmdb_id, Some(3001));
    assert_eq!(after.imdb_id.as_deref(), Some("tt003001"));
    assert_eq!(after.original_title.as_deref(), Some("Original Title"));
    assert_eq!(after.overview.as_deref(), Some("Original overview"));
    assert_eq!(after.runtime_ms, Some(620_000));
    assert_eq!(after.rating, Some(8.4));
    assert_eq!(after.genres, vec!["Drama".to_string()]);
    assert_eq!(
        db.list_images(MediaRef::Movie(movie.id))
            .expect("images")
            .len(),
        1
    );
    assert_eq!(
        db.get_movie_detail(movie.id)
            .expect("detail")
            .expect("movie")
            .people
            .len(),
        1
    );
}

#[test]
fn manual_title_without_ids_is_not_swallowed_and_restore_allows_auto_update() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "custom-title");
    let batch = scan_files(db, source.id, &[scanned("custom.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    let original = db
        .write_movie_match(
            &[file_id],
            &movie_scrape("Original Film", Some(3101)),
            MatchOrigin::Auto,
        )
        .expect("original")
        .item
        .expect("original item");
    let mut custom = movie_scrape("My Custom Cut", None);
    custom.year = Some(2020);
    custom.overview = Some("User description".to_string());
    let manual = db
        .write_movie_match(&[file_id], &custom, MatchOrigin::Manual)
        .expect("manual")
        .item
        .expect("manual item");
    assert_ne!(manual.id, original.id);
    assert_eq!(manual.title, "My Custom Cut");
    assert_eq!(manual.tmdb_id, None);
    assert_eq!(manual.match_status, MatchStatus::Manual);
    assert_eq!(file_match_state(db, file_id), FileMatchState::Manual);
    assert!(db.get_movie(original.id).expect("old movie").is_none());

    let skipped = db
        .write_movie_match(
            &[file_id],
            &movie_scrape("Auto Attempt", Some(3102)),
            MatchOrigin::Auto,
        )
        .expect("auto skipped");
    assert!(skipped.item.is_none());
    assert_eq!(skipped.skipped, vec![file_id]);
    assert_eq!(
        db.get_movie(manual.id)
            .expect("manual movie")
            .expect("row")
            .title,
        "My Custom Cut"
    );

    db.restore_auto_match(&[file_id]).expect("restore");
    assert_eq!(file_match_state(db, file_id), FileMatchState::Pending);
    let restored = db.get_movie(manual.id).expect("movie").expect("row");
    assert_eq!(restored.match_status, MatchStatus::Unmatched);
    let mut auto_result = movie_scrape("My Custom Cut", None);
    auto_result.year = Some(2020);
    auto_result.overview = Some("Auto description".to_string());
    let updated = db
        .write_movie_match(&[file_id], &auto_result, MatchOrigin::Auto)
        .expect("auto update")
        .item
        .expect("updated movie");
    assert_eq!(updated.id, manual.id);
    assert_eq!(updated.overview.as_deref(), Some("Auto description"));
    assert_eq!(file_match_state(db, file_id), FileMatchState::Auto);
}

#[test]
fn remove_and_readd_source_keeps_progress_links_and_manual_match() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "remove-src");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie.mkv", file_meta(100)),
            scanned("ep.mkv", file_meta(200)),
        ],
    );
    let movie_file = batch.new_file_ids[0];
    let episode_file = batch.new_file_ids[1];
    let movie = db
        .write_movie_match(
            &[movie_file],
            &movie_scrape("Kept Movie", Some(3201)),
            MatchOrigin::Manual,
        )
        .expect("movie")
        .item
        .expect("movie item");
    let show = db
        .write_show_match(
            &[ShowFile {
                file_id: episode_file,
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Kept Show", Some(3202)),
            MatchOrigin::Manual,
        )
        .expect("show")
        .item
        .expect("show item");
    let episode = episode_id_by_number(db, show.id, 1, 1);
    db.save_play_state(movie_file, 120_000, 600_000, false, 100)
        .expect("movie state");
    db.save_play_state(episode_file, 500_000, 2_400_000, false, 150)
        .expect("episode state");

    let removed = db.remove_source(source.id).expect("remove");
    assert_eq!(
        removed.expect("removed").credential_ref.as_deref(),
        Some("keychain:remove-src")
    );
    assert!(db.get_source(source.id).expect("get").is_none());
    assert!(db
        .list_sources()
        .expect("list")
        .iter()
        .all(|item| item.id != source.id));
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        0
    );
    let counts: (i64, i64, i64, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM files),
                (SELECT COUNT(*) FROM movie_files),
                (SELECT COUNT(*) FROM episode_files),
                (SELECT COUNT(*) FROM play_states)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("counts");
    assert_eq!(counts, (2, 1, 1, 2));

    let restored = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "restored-name".to_string(),
            address: "/fictional/remove-src".to_string(),
            options: "read_only=false".to_string(),
            credential_ref: Some("keychain:restored".to_string()),
        })
        .expect("restore");
    assert_eq!(restored.id, source.id);
    assert_eq!(restored.name, "restored-name");
    assert_eq!(restored.options, "read_only=false");
    assert_eq!(
        restored.credential_ref.as_deref(),
        Some("keychain:restored")
    );
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page restored")
            .total,
        2
    );
    assert_eq!(
        db.get_movie(movie.id)
            .expect("movie")
            .expect("row")
            .match_status,
        MatchStatus::Manual
    );
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    assert_eq!(detail.versions.len(), 1);
    assert!(detail.versions[0].manual_link);
    assert_eq!(detail.progress.expect("progress").position_ms, 120_000);
    assert_eq!(
        db.get_show(show.id)
            .expect("show")
            .expect("row")
            .match_status,
        MatchStatus::Manual
    );
    assert_eq!(
        db.get_episode_progress(episode)
            .expect("episode progress")
            .expect("row")
            .position_ms,
        500_000
    );
    assert_eq!(file_match_state(db, movie_file), FileMatchState::Manual);
    assert_eq!(file_match_state(db, episode_file), FileMatchState::Manual);
}

#[test]
fn writes_to_link_tables_live_only_in_links_module() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    fn visit(dir: &std::path::Path, name: &str, files: &mut Vec<std::path::PathBuf>) {
        if name == "tests" {
            return;
        }
        for entry in std::fs::read_dir(dir).expect("read src dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                let dir_name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
                if dir_name == "tests" {
                    continue;
                }
                visit(&path, dir_name, files);
            } else if path.extension().and_then(|v| v.to_str()) == Some("rs") {
                files.push(path);
            }
        }
    }
    let mut files = Vec::new();
    visit(&src, "", &mut files);
    let forbidden = [
        "insert into movie_files",
        "insert or ignore into movie_files",
        "update movie_files",
        "delete from movie_files",
        "insert into episode_files",
        "insert or ignore into episode_files",
        "update episode_files",
        "delete from episode_files",
    ];
    for path in files {
        let name = path.file_name().and_then(|v| v.to_str()).unwrap_or("");
        if name == "links.rs" || name == "schema.rs" {
            continue;
        }
        let content = std::fs::read_to_string(&path).expect("read source");
        let collapsed = content
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        for pattern in forbidden {
            assert!(
                !collapsed.contains(pattern),
                "{} contains forbidden write SQL: {pattern}",
                path.display()
            );
        }
        let mut search_from = 0;
        while let Some(index) = collapsed[search_from..].find("update files set") {
            let start = search_from + index;
            let end = collapsed[start..]
                .find(';')
                .map(|offset| start + offset)
                .unwrap_or_else(|| (start + 400).min(collapsed.len()));
            let statement = &collapsed[start..end];
            assert!(
                !statement.contains("match_state"),
                "{} updates files.match_state outside links.rs: {statement}",
                path.display()
            );
            search_from = start + "update files set".len();
        }
    }
}

#[test]
fn deleting_media_cleans_genres_credits_images_including_cascade() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "trigger-clean");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("movie.mkv", file_meta(100)),
            scanned("ep.mkv", file_meta(200)),
        ],
    );
    let mut movie_scrape_data = movie_scrape("Trigger Movie", Some(3301));
    movie_scrape_data.people = vec![CreditInput {
        name: "Movie Person".to_string(),
        tmdb_id: Some(3302),
        role: "cast".to_string(),
        department: None,
        character: None,
        order: 1,
    }];
    movie_scrape_data.images = vec![ImageInput {
        kind: ImageKind::Poster,
        remote_url: Some("https://example.invalid/m.jpg".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 10,
        last_used_at_epoch_sec: None,
    }];
    let movie = db
        .write_movie_match(
            &[batch.new_file_ids[0]],
            &movie_scrape_data,
            MatchOrigin::Auto,
        )
        .expect("movie")
        .item
        .expect("movie item");
    let mut show_scrape_data = show_scrape("Trigger Show", Some(3311));
    show_scrape_data.people = vec![CreditInput {
        name: "Show Person".to_string(),
        tmdb_id: Some(3312),
        role: "cast".to_string(),
        department: None,
        character: None,
        order: 1,
    }];
    show_scrape_data.images = vec![ImageInput {
        kind: ImageKind::Backdrop,
        remote_url: Some("https://example.invalid/s.jpg".to_string()),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 10,
        last_used_at_epoch_sec: None,
    }];
    let show = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[1],
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape_data,
            MatchOrigin::Auto,
        )
        .expect("show")
        .item
        .expect("show item");
    let season = db
        .write_season_scrape(
            show.id,
            &SeasonScrape {
                season_number: 1,
                title: Some("Season".to_string()),
                overview: None,
                images: vec![ImageInput {
                    kind: ImageKind::Poster,
                    remote_url: Some("https://example.invalid/season.jpg".to_string()),
                    local_path: None,
                    width: None,
                    height: None,
                    size_bytes: 10,
                    last_used_at_epoch_sec: None,
                }],
            },
        )
        .expect("season");
    let episode = episode_id_by_number(db, show.id, 1, 1);
    db.write_episode_scrape(
        show.id,
        1,
        &EpisodeScrape {
            episode_number: 1,
            title: "Episode".to_string(),
            original_title: None,
            overview: None,
            runtime_ms: None,
            rating: None,
            tmdb_id: Some(3321),
            people: vec![CreditInput {
                name: "Episode Person".to_string(),
                tmdb_id: Some(3322),
                role: "cast".to_string(),
                department: None,
                character: None,
                order: 1,
            }],
            images: vec![ImageInput {
                kind: ImageKind::Still,
                remote_url: Some("https://example.invalid/e.jpg".to_string()),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 10,
                last_used_at_epoch_sec: None,
            }],
        },
    )
    .expect("episode scrape");

    db.write_conn()
        .expect("write")
        .execute("DELETE FROM shows WHERE id = ?1", params![show.id as i64])
        .expect("delete show");
    db.write_conn()
        .expect("write")
        .execute("DELETE FROM movies WHERE id = ?1", params![movie.id as i64])
        .expect("delete movie");
    let counts: (i64, i64, i64, i64, i64, i64) = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM movie_genres WHERE movie_id = ?1),
                (SELECT COUNT(*) FROM show_genres WHERE show_id = ?1),
                (SELECT COUNT(*) FROM credits WHERE media_type = 'movie' AND media_id = ?1),
                (SELECT COUNT(*) FROM credits WHERE media_type IN ('show', 'episode') AND (media_id = ?2 OR media_id = ?3)),
                (SELECT COUNT(*) FROM images WHERE owner_type IN ('movie', 'show', 'season', 'episode') AND owner_id IN (?1, ?2, ?3, ?4)),
                (SELECT COUNT(*) FROM seasons WHERE id = ?4)",
            params![
                movie.id as i64,
                show.id as i64,
                episode as i64,
                season.id as i64
            ],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .expect("counts");
    assert_eq!(counts, (0, 0, 0, 0, 0, 0));
}

#[test]
fn deleting_movie_or_show_transfers_track_preferences_to_target() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "prefs");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("p1.mkv", file_meta(100)),
            scanned("p2.mkv", file_meta(200)),
            scanned("p3.mkv", file_meta(300)),
            scanned("s1.mkv", file_meta(400)),
            scanned("s2.mkv", file_meta(500)),
        ],
    );
    let movie_a = db
        .write_movie_match(
            &[batch.new_file_ids[0]],
            &movie_scrape("Pref Movie A", Some(3401)),
            MatchOrigin::Auto,
        )
        .expect("a")
        .item
        .expect("a item");
    let movie_b = db
        .write_movie_match(
            &[batch.new_file_ids[1]],
            &movie_scrape("Pref Movie B", Some(3402)),
            MatchOrigin::Auto,
        )
        .expect("b")
        .item
        .expect("b item");
    let movie_c = db
        .write_movie_match(
            &[batch.new_file_ids[2]],
            &movie_scrape("Pref Movie C", Some(3403)),
            MatchOrigin::Auto,
        )
        .expect("c")
        .item
        .expect("c item");
    let pref_a = TrackPreference {
        scope_id: format!("movie:{}", movie_a.id),
        preferred_audio_lang: Some("jpn".to_string()),
        preferred_audio_track_id: Some(1),
        preferred_subtitle_lang: Some("eng".to_string()),
        preferred_subtitle_track_id: Some(2),
        subtitles_enabled: true,
        preferred_subtitle_lang_2: None,
        preferred_subtitle_track_id_2: None,
    };
    db.save_track_preference(&pref_a).expect("pref a");
    db.link_files(
        &[batch.new_file_ids[0]],
        &FileTarget::Movie(movie_b.id),
        MatchOrigin::Manual,
    )
    .expect("move a to b");
    assert!(db.get_movie(movie_a.id).expect("a gone").is_none());
    let moved = db
        .get_track_preference(&format!("movie:{}", movie_b.id))
        .expect("pref b")
        .expect("moved pref");
    assert_eq!(moved.preferred_audio_lang.as_deref(), Some("jpn"));
    assert!(db
        .get_track_preference(&format!("movie:{}", movie_a.id))
        .expect("old pref")
        .is_none());

    let pref_b = TrackPreference {
        scope_id: format!("movie:{}", movie_b.id),
        preferred_audio_lang: Some("fra".to_string()),
        preferred_audio_track_id: Some(3),
        preferred_subtitle_lang: None,
        preferred_subtitle_track_id: None,
        subtitles_enabled: false,
        preferred_subtitle_lang_2: None,
        preferred_subtitle_track_id_2: None,
    };
    db.save_track_preference(&pref_b).expect("pref b replace");
    let pref_c = TrackPreference {
        scope_id: format!("movie:{}", movie_c.id),
        preferred_audio_lang: Some("spa".to_string()),
        preferred_audio_track_id: Some(4),
        preferred_subtitle_lang: None,
        preferred_subtitle_track_id: None,
        subtitles_enabled: true,
        preferred_subtitle_lang_2: None,
        preferred_subtitle_track_id_2: None,
    };
    db.save_track_preference(&pref_c).expect("pref c");
    db.link_files(
        &[batch.new_file_ids[2]],
        &FileTarget::Movie(movie_b.id),
        MatchOrigin::Manual,
    )
    .expect("move c to b");
    assert!(db.get_movie(movie_c.id).expect("c gone").is_none());
    let kept = db
        .get_track_preference(&format!("movie:{}", movie_b.id))
        .expect("pref b kept")
        .expect("pref b exists");
    assert_eq!(kept.preferred_audio_lang.as_deref(), Some("fra"));
    assert!(db
        .get_track_preference(&format!("movie:{}", movie_c.id))
        .expect("pref c gone")
        .is_none());

    let show_a = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[3],
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Pref Show A", Some(3411)),
            MatchOrigin::Auto,
        )
        .expect("show a")
        .item
        .expect("show a item");
    let show_b = db
        .write_show_match(
            &[ShowFile {
                file_id: batch.new_file_ids[4],
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Pref Show B", Some(3412)),
            MatchOrigin::Auto,
        )
        .expect("show b")
        .item
        .expect("show b item");
    db.save_track_preference(&TrackPreference {
        scope_id: format!("show:{}", show_a.id),
        preferred_audio_lang: Some("deu".to_string()),
        preferred_audio_track_id: Some(5),
        preferred_subtitle_lang: None,
        preferred_subtitle_track_id: None,
        subtitles_enabled: true,
        preferred_subtitle_lang_2: None,
        preferred_subtitle_track_id_2: None,
    })
    .expect("pref show a");
    db.write_show_match(
        &[ShowFile {
            file_id: batch.new_file_ids[3],
            season_number: 1,
            episode_numbers: vec![1],
        }],
        &show_scrape("Pref Show B", Some(3412)),
        MatchOrigin::Manual,
    )
    .expect("move show a to b");
    assert!(db.get_show(show_a.id).expect("show a").is_none());
    assert_eq!(
        db.get_track_preference(&format!("show:{}", show_b.id))
            .expect("show pref")
            .expect("moved")
            .preferred_audio_lang
            .as_deref(),
        Some("deu")
    );
}

#[test]
fn match_queue_tracks_pending_and_unmatched_auto_files() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "queue");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("q1.mkv", file_meta(100)),
            scanned("q2.mkv", file_meta(200)),
            scanned("q3.mkv", file_meta(300)),
        ],
    );
    let registered = db
        .register_file(source.id, "registered.mkv")
        .expect("registered");
    let pending = db.list_files_to_match(10).expect("pending");
    assert_eq!(pending.len(), 3);
    assert_eq!(
        pending.iter().map(|file| file.id).collect::<Vec<_>>(),
        batch.new_file_ids
    );
    assert!(pending.iter().all(|file| file.in_library));
    assert_eq!(pending[0].match_state, FileMatchState::Pending);
    assert!(pending.iter().all(|file| file.id != registered));

    db.mark_match_attempted(&batch.new_file_ids[0..2])
        .expect("attempt");
    let pending = db.list_files_to_match(10).expect("pending after");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, batch.new_file_ids[2]);
    let unmatched = db.get_unmatched_media().expect("unmatched");
    let mut auto_ids: Vec<u64> = unmatched.files.iter().map(|file| file.id).collect();
    auto_ids.sort_unstable();
    assert_eq!(auto_ids, vec![batch.new_file_ids[0], batch.new_file_ids[1]]);

    let movie = db
        .write_movie_match(
            &[batch.new_file_ids[0]],
            &movie_scrape("Queued Movie", Some(3501)),
            MatchOrigin::Auto,
        )
        .expect("match q1")
        .item
        .expect("movie");
    let unmatched = db.get_unmatched_media().expect("unmatched after link");
    assert_eq!(
        unmatched
            .files
            .iter()
            .map(|file| file.id)
            .collect::<Vec<_>>(),
        vec![batch.new_file_ids[1]]
    );
    assert_eq!(db.list_files_to_match(0).expect("zero limit").len(), 0);
    assert_eq!(
        db.get_movie(movie.id).expect("movie").expect("row").title,
        "Queued Movie"
    );
}

#[test]
fn resume_position_uses_same_ownership_and_duration_guard() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "resume");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("r1.mkv", file_meta(100)),
            scanned("r2.mkv", file_meta(100)),
            scanned("d1.mkv", file_meta(100)),
            scanned("d2.mkv", file_meta(100)),
        ],
    );
    let files = batch.new_file_ids;
    let movie = db
        .write_movie_match(
            &[files[0], files[1]],
            &movie_scrape("Resume Movie", Some(3601)),
            MatchOrigin::Auto,
        )
        .expect("movie")
        .item
        .expect("movie item");
    assert_eq!(movie.id, movie.id);
    db.save_play_state(files[0], 120_000, 600_000, false, 100)
        .expect("r1 progress");
    let resume = db
        .resume_position(files[1])
        .expect("resume")
        .expect("from other version");
    assert_eq!(resume.position_ms, 120_000);
    assert_eq!(resume.from_file_id, files[0]);
    db.save_play_state(files[0], 570_000, 600_000, false, 200)
        .expect("r1 watched");
    assert!(db.resume_position(files[1]).expect("watched").is_none());
    db.save_play_state(files[1], 180_000, 600_000, false, 300)
        .expect("r2 progress");
    let own = db
        .resume_position(files[1])
        .expect("own")
        .expect("own progress");
    assert_eq!(own.position_ms, 180_000);
    assert_eq!(own.from_file_id, files[1]);

    let movie_duration = db
        .write_movie_match(
            &[files[2], files[3]],
            &movie_scrape("Duration Movie", Some(3602)),
            MatchOrigin::Auto,
        )
        .expect("movie 2")
        .item
        .expect("movie 2 item");
    assert_eq!(movie_duration.id, movie_duration.id);
    db.write_file_probe(
        files[3],
        &FileProbe {
            duration_ms: Some(900_000),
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
    )
    .expect("probe d2 duration");
    db.save_play_state(files[2], 120_000, 600_000, false, 100)
        .expect("d1 progress");
    assert!(db
        .resume_position(files[3])
        .expect("no own state")
        .is_none());
    db.save_play_state(files[3], 200_000, 900_000, false, 150)
        .expect("d2 progress");
    let own = db
        .resume_position(files[2])
        .expect("own duration guard")
        .expect("own state");
    assert_eq!(own.position_ms, 120_000);
    assert_eq!(own.from_file_id, files[2]);
}

#[test]
fn save_play_state_preserves_duration_and_threshold_and_missing_file() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "save-rules");
    let batch = scan_files(db, source.id, &[scanned("save.mkv", file_meta(100))]);
    let file_id = batch.new_file_ids[0];
    assert!(db
        .save_play_state(file_id, 100_000, 600_000, false, 10)
        .expect("first save"));
    assert!(db
        .save_play_state(file_id, 540_000, 0, false, 20)
        .expect("zero duration keeps old"));
    let state = db.get_play_state(file_id).expect("state").expect("row");
    assert_eq!(state.duration_ms, 600_000);
    assert!(state.watched);
    assert_eq!(state.last_played_at_epoch_sec, Some(20));
    assert!(db
        .save_play_state(file_id, 1_000, 600_000, false, 30)
        .expect("rewatch"));
    let state = db.get_play_state(file_id).expect("state").expect("row");
    assert!(state.watched);
    assert_eq!(state.position_ms, 1_000);
    assert_eq!(state.last_played_at_epoch_sec, Some(30));
    assert!(!db
        .save_play_state(999_999, 10_000, 600_000, false, 40)
        .expect("missing file"));
}

fn build_show_state_fixture(shows: usize, episodes_per_show: usize) -> VeloxDatabase {
    let db = VeloxDatabase::open(":memory:").expect("open memory");
    let mut conn = db.write_conn().expect("write");
    let tx = conn.transaction().expect("tx");
    tx.execute(
        "INSERT INTO sources (kind, name, address, sort_order, available, created_at_epoch_sec)
         VALUES ('local', 'scale', '/scale', 0, 1, 1)",
        [],
    )
    .expect("source");
    let source_id = tx.last_insert_rowid();
    for show in 0..shows {
        tx.execute(
            "INSERT INTO shows (title, sort_title, added_at_epoch_sec)
             VALUES (?1, ?1, 1)",
            params![format!("Show {show}")],
        )
        .expect("show");
        let show_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO seasons (show_id, season_number) VALUES (?1, 1)",
            params![show_id],
        )
        .expect("season");
        let season_id = tx.last_insert_rowid();
        for episode in 0..episodes_per_show {
            tx.execute(
                "INSERT INTO episodes (
                    show_id, season_id, season_number, episode_number, title, added_at_epoch_sec
                 ) VALUES (?1, ?2, 1, ?3, ?4, 1)",
                params![
                    show_id,
                    season_id,
                    (episode + 1) as i64,
                    format!("Episode {}", episode + 1),
                ],
            )
            .expect("episode");
            let episode_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO files (
                    source_id, locator, first_seen_at_epoch_sec, in_library
                 ) VALUES (?1, ?2, 1, 1)",
                params![source_id, format!("show-{show}-ep-{episode}.mkv")],
            )
            .expect("file");
            let file_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO episode_files (file_id, episode_id) VALUES (?1, ?2)",
                params![file_id, episode_id],
            )
            .expect("link");
            let watched = if (show + episode) % 2 == 0 { 1 } else { 0 };
            tx.execute(
                "INSERT INTO play_states (
                    file_id, position_ms, duration_ms, watched,
                    last_played_at_epoch_sec, updated_at_epoch_sec
                 ) VALUES (?1, 0, 600000, ?2, 100, 100)",
                params![file_id, watched],
            )
            .expect("state");
        }
    }
    tx.commit().expect("commit");
    drop(conn);
    db
}

/// SQLite virtual machine steps of the query: the work done, whatever else the
/// machine is busy with.
fn show_state_steps(db: &VeloxDatabase) -> i32 {
    let sql = format!(
        "WITH {} SELECT COUNT(*) FROM show_state",
        crate::visibility::show_state_cte(None)
    );
    let conn = db.read_conn().expect("read");
    let mut stmt = conn.prepare(&sql).expect("prepare");
    let count: i64 = stmt.query_row([], |row| row.get(0)).expect("count");
    std::hint::black_box(count);
    stmt.get_status(rusqlite::StatementStatus::VmStep)
}

#[test]
fn show_state_query_scales_linearly_when_data_doubles() {
    let _serial = serial_test_guard();
    let small = build_show_state_fixture(60, 12);
    let large = build_show_state_fixture(120, 12);
    let small_steps = show_state_steps(&small);
    let large_steps = show_state_steps(&large);
    assert!(
        large_steps <= small_steps * 3,
        "show_state query doubled data: {small_steps} -> {large_steps} steps"
    );
}

#[test]
fn save_play_state_query_plan_has_no_table_scan() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let plan = super::explain_plan(
        db,
        &crate::progress::save_play_state_sql(),
        &[
            rusqlite::types::Value::Integer(1),
            rusqlite::types::Value::Integer(120_000),
            rusqlite::types::Value::Integer(600_000),
            rusqlite::types::Value::Integer(10),
            rusqlite::types::Value::Integer(0),
        ],
    );
    for line in &plan {
        if line.starts_with("SCAN ") {
            assert!(
                line.contains("USING INDEX") || line.contains("USING COVERING INDEX"),
                "save_play_state full scan: {line}"
            );
        }
    }
    assert!(plan.iter().any(|line| line.contains("INTEGER PRIMARY KEY")));
}

#[test]
fn folder_and_lists_hide_registered_file_until_scan_enters_library() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "folder-lib");
    let file_id = db
        .register_file(source.id, "Movies/Action/home.mkv")
        .expect("register");
    let movie = db
        .write_movie_match(
            &[file_id],
            &movie_scrape("Registered Movie", Some(3701)),
            MatchOrigin::Manual,
        )
        .expect("match")
        .item
        .expect("movie");
    assert_eq!(
        db.get_library_page(&LibraryQuery::default())
            .expect("page")
            .total,
        0
    );
    let folder = db.list_folder(source.id, "Movies/Action").expect("folder");
    assert_eq!(folder.len(), 1);
    assert_eq!(folder[0].movie_id, None);
    assert_eq!(folder[0].movie_title, None);
    db.save_play_state(file_id, 120_000, 600_000, false, 100)
        .expect("state");
    let folder = db
        .list_folder(source.id, "Movies/Action")
        .expect("folder after progress");
    assert_eq!(
        folder[0].progress.as_ref().expect("progress").position_ms,
        120_000
    );

    scan_files(
        db,
        source.id,
        &[scanned("Movies/Action/home.mkv", file_meta(100))],
    );
    let page = db
        .get_library_page(&LibraryQuery::default())
        .expect("page after scan");
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, movie.id);
    let folder = db
        .list_folder(source.id, "Movies/Action")
        .expect("folder after scan");
    assert_eq!(folder[0].movie_id, Some(movie.id));
    assert_eq!(folder[0].movie_title.as_deref(), Some("Registered Movie"));
}

#[test]
fn remove_source_invalidates_running_scan() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "removed-scan");
    let scan = db.begin_scan(source.id).expect("begin");
    db.write_scan_batch(scan.id, &[scanned("a.mkv", file_meta(100))])
        .expect("batch");
    let removed = db.remove_source(source.id).expect("remove");
    assert!(removed.is_some());
    assert!(matches!(
        db.write_scan_batch(scan.id, &[scanned("b.mkv", file_meta(100))]),
        Err(StorageError::InvalidState(_))
    ));
    assert!(matches!(
        db.finish_scan(scan.id, false, &[]),
        Err(StorageError::InvalidState(_))
    ));
}
