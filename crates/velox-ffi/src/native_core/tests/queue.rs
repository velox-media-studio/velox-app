//! The list a movie or an episode opens with, through the calls the UI makes.

use std::time::Instant;

use tokio::task::block_in_place;
use velox_model::library::{
    EpisodeScrape, FileProbe, FolderKind, LibraryFolderRule, MatchOrigin, MovieScrape, ScannedFile,
    ShowFile, ShowScrape,
};
use velox_model::HdrFormat;

use super::playback::{add_phone, Clips, Screen};
use super::*;
use crate::native_core::{
    FfiAfterPlayback, FfiPlayTarget, FfiQueueContents, FfiQueueItemKind, FfiQueueMode,
    FfiSleepTimer,
};
use crate::{FfiPlayerEvent, FfiPropertyValue, FfiStartAt};

/// Puts files in the database as a scan would, without reading them.
fn register(core: &FfiCore, source_id: u64, files: &[&str]) -> Vec<u64> {
    let db = core.inner.db();
    let whole_source = LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    };
    db.set_library_folders(source_id, &[whole_source])
        .expect("library folder");
    let scan = db.begin_scan(source_id).expect("scan");
    let found: Vec<ScannedFile> = files
        .iter()
        .map(|locator| ScannedFile {
            locator: (*locator).into(),
            size_bytes: 1_000_000,
            modified_at_epoch_sec: Some(1),
            etag: None,
        })
        .collect();
    db.write_scan_batch(scan.id, &found).expect("batch");
    db.finish_scan(scan.id, false, &[]).expect("finish");
    files
        .iter()
        .map(|locator| {
            db.find_file(source_id, locator)
                .expect("find")
                .expect("file")
        })
        .collect()
}

fn probe(core: &FfiCore, file_id: u64, height: u32) {
    let probe = FileProbe {
        duration_ms: Some(600_000),
        width: Some(height * 16 / 9),
        height: Some(height),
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
    };
    core.inner
        .db()
        .write_file_probe(file_id, &probe)
        .expect("probe");
}

fn make_show(core: &FfiCore, files: &[(u64, u32, &[u32])]) -> u64 {
    let files: Vec<ShowFile> = files
        .iter()
        .map(|&(file_id, season_number, episodes)| ShowFile {
            file_id,
            season_number,
            episode_numbers: episodes.to_vec(),
        })
        .collect();
    let scrape = ShowScrape {
        title: "Harbour Lights".into(),
        original_title: None,
        sort_title: None,
        year: Some(2020),
        overview: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(9_001),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    };
    core.inner
        .db()
        .write_show_match(&files, &scrape, MatchOrigin::Auto)
        .expect("show")
        .item
        .expect("show item")
        .id
}

/// Titles an episode and returns its id.
fn name_episode(core: &FfiCore, show: u64, season: u32, number: u32, title: &str) -> u64 {
    let scrape = EpisodeScrape {
        episode_number: number,
        title: title.into(),
        original_title: None,
        overview: None,
        runtime_ms: None,
        rating: None,
        tmdb_id: Some(u64::from(season * 10_000 + number)),
        people: Vec::new(),
        images: Vec::new(),
    };
    core.inner
        .db()
        .write_episode_scrape(show, season, &scrape)
        .expect("episode")
        .id
}

fn saved(core: &FfiCore, file_id: u64, position_ms: u64, completed: bool) {
    core.inner
        .db()
        .save_play_state(file_id, position_ms, 600_000, completed, 100)
        .expect("save");
}

async fn open(
    screen: &Screen,
    core: &Arc<FfiCore>,
    target: FfiPlayTarget,
) -> Result<u64, FfiSourceError> {
    screen
        .session
        .play_target(Arc::clone(core), target, FfiStartAt::Resume, false)
        .await
}

async fn contents(screen: &Screen, core: &Arc<FfiCore>) -> FfiQueueContents {
    screen
        .session
        .queue_contents(Arc::clone(core))
        .await
        .expect("contents")
}

async fn loads(screen: &Screen, count: usize) -> String {
    until(&format!("load {count}"), || {
        screen.player.urls().len() == count
    })
    .await;
    screen.player.urls().pop().expect("a load")
}

/// Plays the last load to its end.
fn finish(screen: &Screen) {
    let entry_id = screen.player.urls().len() as i64;
    block_in_place(|| {
        let session = &screen.session;
        session
            .on_event(FfiPlayerEvent::StartFile { entry_id })
            .unwrap();
        session.on_event(FfiPlayerEvent::FileLoaded).unwrap();
        session.on_event(FfiPlayerEvent::PlaybackRestart).unwrap();
        let report = |name: &str, value: FfiPropertyValue| {
            session.on_property_changed(name.into(), value).unwrap();
        };
        // The fake player answers 120 s when asked where it is.
        report("duration", FfiPropertyValue::Double(120.0));
        report("time-pos", FfiPropertyValue::Double(120.0));
        screen.player.ended.store(true, Ordering::SeqCst);
        report("eof-reached", FfiPropertyValue::Flag(true));
    });
}

fn queue(screen: &Screen) -> crate::FfiQueueState {
    screen.session.state().queue.expect("a queue")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_opens_the_whole_show_and_keeps_the_picked_version() {
    let app = App::new();
    let clips = Clips::serving(vec![0; 1024]).await;
    let core = app.open().await;
    let names = [
        "S/e1-1080.mkv",
        "S/e1-2160.mkv",
        "S/e2-1080.mkv",
        "S/e2-2160.mkv",
        "S/s2e1-1080.mkv",
        "S/s2e1-2160.mkv",
        "S/s2e23-1080.mkv",
        "S/s2e23-2160.mkv",
        "S/special.mkv",
    ];
    let phone = add_phone(&app, &core, &names).await;
    let ids = register(&core, phone, &names);
    for (&id, name) in ids.iter().zip(names) {
        probe(&core, id, if name.contains("2160") { 2160 } else { 1080 });
    }
    let server = clips.add_to(&core).await;
    let other = register(&core, server, &["Clips/a.mkv"])[0];
    probe(&core, other, 720);
    let show = make_show(
        &core,
        &[
            (ids[0], 1, &[1]),
            (ids[1], 1, &[1]),
            (ids[2], 1, &[2]),
            (ids[3], 1, &[2]),
            (ids[4], 2, &[1]),
            (ids[5], 2, &[1]),
            (ids[6], 2, &[2, 3]),
            (ids[7], 2, &[2, 3]),
            (other, 2, &[2, 3]),
            (ids[8], 0, &[1]),
        ],
    );
    name_episode(&core, show, 1, 1, "One");
    let second = name_episode(&core, show, 1, 2, "Two");
    name_episode(&core, show, 2, 1, "Three");
    name_episode(&core, show, 2, 2, "Four");
    saved(&core, ids[0], 0, true);
    // Left part way in the 2160p version: the list still plays 1080p, and
    // resumes there. Left to itself the choice would be the version played.
    saved(&core, ids[5], 200_000, false);
    let screen = Screen::new(&app, &core);
    let on_phone = |name: &str| app.dir.join("phone").join(name).display().to_string();

    let target = FfiPlayTarget::Episode {
        episode_id: second,
        file_id: Some(ids[2]),
    };
    open(&screen, &core, target).await.unwrap();
    assert_eq!(loads(&screen, 1).await, on_phone("S/e2-1080.mkv"));

    let list = contents(&screen, &core).await;
    let described: Vec<_> = list
        .items
        .iter()
        .map(|item| match &item.kind {
            FfiQueueItemKind::Episode {
                show_title,
                season_number,
                episode_number,
                end_episode_number,
                title,
            } => {
                assert_eq!(show_title, "Harbour Lights");
                (
                    *season_number,
                    *episode_number,
                    *end_episode_number,
                    title.clone(),
                )
            }
            other => panic!("not an episode: {other:?}"),
        })
        .collect();
    assert_eq!(
        described,
        [
            (1, 1, None, "One".to_string()),
            (1, 2, None, "Two".to_string()),
            (2, 1, None, "Three".to_string()),
            (2, 2, Some(3), "Four".to_string()),
        ]
    );
    assert_eq!(queue(&screen).index, Some(1));
    let watched: Vec<bool> = list.items.iter().map(|item| item.watched).collect();
    assert_eq!(watched, [true, false, false, false]);
    assert_eq!(list.items[2].file_id, Some(ids[4]));
    assert_eq!(list.items[2].position_ms, Some(200_000));

    screen.session.next().unwrap();
    assert_eq!(loads(&screen, 2).await, on_phone("S/s2e1-1080.mkv"));
    assert!(screen.player.last_options().contains("start=200"));

    core.inner.db().set_source_available(phone, false).unwrap();
    screen.session.next().unwrap();
    assert!(loads(&screen, 3).await.starts_with("http://127.0.0.1:"));
    let list = contents(&screen, &core).await;
    assert_eq!(list.items[3].source_id, Some(server));
    assert_eq!(list.items[3].file_id, Some(other));
    assert!(list.items[3].source_available);
    assert!(!list.items[0].source_available);
}

/// Records `files` as copies of one film.
fn make_movie(core: &FfiCore, files: &[u64], title: &str, tmdb_id: u64) -> u64 {
    let scrape = MovieScrape {
        title: title.into(),
        original_title: None,
        sort_title: None,
        year: Some(2021),
        overview: None,
        runtime_ms: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(tmdb_id),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    };
    core.inner
        .db()
        .write_movie_match(files, &scrape, MatchOrigin::Auto)
        .expect("movie")
        .item
        .expect("movie item")
        .id
}

/// A film in two parts with one more video beside it.
async fn split_film(app: &App, core: &Arc<FfiCore>) -> (u64, Vec<u64>) {
    let names = ["K/part1.mkv", "K/part2.mkv", "K/making of.mkv"];
    let phone = add_phone(app, core, &names).await;
    let ids = register(core, phone, &names);
    for &id in &ids {
        probe(core, id, 1080);
    }
    let movie = make_movie(core, &ids[..2], "Paper Kite", 9_002);
    let db = core.inner.db();
    db.set_movie_file_part(ids[0], movie, 1).expect("part 1");
    db.set_movie_file_part(ids[1], movie, 2).expect("part 2");
    (movie, ids)
}

#[tokio::test(flavor = "multi_thread")]
async fn parts_follow_each_other_and_an_extra_waits_to_be_picked() {
    let app = App::new();
    let core = app.open().await;
    let (movie, _) = split_film(&app, &core).await;
    let screen = Screen::new(&app, &core);

    let target = FfiPlayTarget::Movie {
        movie_id: movie,
        file_id: None,
    };
    open(&screen, &core, target).await.unwrap();
    assert!(loads(&screen, 1).await.ends_with("part1.mkv"));
    let list = contents(&screen, &core).await;
    let own: Vec<_> = list.items.iter().map(|i| i.plays_on_its_own).collect();
    use FfiPlaysOnItsOwn::{Always, Never};
    assert_eq!(own, [Always, Always, Never]);
    let part = |number| FfiQueueItemKind::Movie {
        title: "Paper Kite".into(),
        part: Some(number),
    };
    assert_eq!(list.items[0].kind, part(1));
    assert_eq!(list.items[1].kind, part(2));
    assert_eq!(
        list.items[2].kind,
        FfiQueueItemKind::File {
            name: "making of.mkv".into()
        }
    );

    finish(&screen);
    assert!(loads(&screen, 2).await.ends_with("part2.mkv"));
    finish(&screen);
    until("the film finished", || queue(&screen).finished).await;
    assert!(queue(&screen).has_next);
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(screen.player.urls().len(), 2, "the extra started by itself");

    screen.session.next().unwrap();
    assert!(loads(&screen, 3).await.ends_with("making of.mkv"));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_film_in_the_folder_waits_for_repeat_or_shuffle_and_extras_wait_to_be_picked() {
    let app = App::new();
    let core = app.open().await;
    let names = [
        "K/alpha.mkv",
        "K/alpha-trailer.mkv",
        "K/behind the scenes.mkv",
        "K/harbor.mkv",
        "K/loose clip.mkv",
    ];
    let phone = add_phone(&app, &core, &names).await;
    let ids = register(&core, phone, &names);
    for &id in &ids {
        probe(&core, id, 1080);
    }
    let movie = make_movie(&core, &ids[..1], "Paper Kite", 9_002);
    make_movie(&core, &ids[3..4], "Glass Harbor", 9_003);
    let screen = Screen::new(&app, &core);
    let target = FfiPlayTarget::Movie {
        movie_id: movie,
        file_id: None,
    };

    open(&screen, &core, target.clone()).await.unwrap();
    assert!(loads(&screen, 1).await.ends_with("alpha.mkv"));
    let list = contents(&screen, &core).await;
    let own: Vec<_> = list.items.iter().map(|i| i.plays_on_its_own).collect();
    use FfiPlaysOnItsOwn::{Always, Never, WhenRepeatingOrShuffling as Rounds};
    assert_eq!(own, [Always, Never, Never, Rounds, Rounds]);
    assert_eq!(
        list.items[3].kind,
        FfiQueueItemKind::Movie {
            title: "Glass Harbor".into(),
            part: None
        }
    );
    finish(&screen);
    until("playing in order stops", || queue(&screen).finished).await;
    assert!(queue(&screen).has_next);

    screen
        .session
        .set_queue_mode(FfiQueueMode::RepeatAll)
        .unwrap();
    open(&screen, &core, target).await.unwrap();
    for (count, name) in [
        (2, "alpha.mkv"),
        (3, "harbor.mkv"),
        (4, "loose clip.mkv"),
        (5, "alpha.mkv"),
    ] {
        let url = loads(&screen, count).await.replace("%20", " ");
        assert!(url.ends_with(name), "load {count}: {url}");
        if count < 5 {
            finish(&screen);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_operations_and_the_sleep_timer_work_through_the_session() {
    let app = App::new();
    let core = app.open().await;
    let (movie, _) = split_film(&app, &core).await;
    let screen = Screen::new(&app, &core);
    let target = FfiPlayTarget::Movie {
        movie_id: movie,
        file_id: None,
    };
    open(&screen, &core, target).await.unwrap();
    loads(&screen, 1).await;
    let keys: Vec<String> = contents(&screen, &core)
        .await
        .items
        .into_iter()
        .map(|item| item.key)
        .collect();

    screen.session.jump_to(keys[2].clone()).unwrap();
    assert!(loads(&screen, 2).await.ends_with("making of.mkv"));
    screen.session.previous().unwrap();
    assert!(loads(&screen, 3).await.ends_with("part2.mkv"));

    let revision = queue(&screen).revision;
    screen.session.move_queue_item(keys[2].clone(), 0).unwrap();
    until("moved", || queue(&screen).revision > revision).await;
    let moved: Vec<String> = contents(&screen, &core)
        .await
        .items
        .into_iter()
        .map(|item| item.key)
        .collect();
    assert_eq!(moved, [keys[2].clone(), keys[0].clone(), keys[1].clone()]);
    screen.session.remove_queue_item(keys[2].clone()).unwrap();
    until("removed", || queue(&screen).total == 2).await;

    screen
        .session
        .set_queue_mode(FfiQueueMode::RepeatAll)
        .unwrap();
    screen
        .session
        .set_after_playback(FfiAfterPlayback::Pause)
        .unwrap();
    until("mode and end action", || {
        let queue = queue(&screen);
        queue.mode == FfiQueueMode::RepeatAll && queue.after_playback == FfiAfterPlayback::Pause
    })
    .await;

    screen
        .session
        .set_sleep_timer(FfiSleepTimer::Minutes { minutes: 1 })
        .unwrap();
    // Let the states that setting it up caused arrive.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let pushed = screen.player.pushes();
    let first = screen.session.refresh_sleep_remaining().expect("counting");
    assert!(first <= 60_000);
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let later = screen.session.refresh_sleep_remaining().expect("counting");
    assert!(later < first, "{later} {first}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(screen.player.pushes(), pushed, "a state for time passing");

    screen
        .session
        .set_sleep_timer(FfiSleepTimer::EndOfItem)
        .unwrap();
    until("end of item", || {
        queue(&screen).sleep_timer == FfiSleepTimer::EndOfItem
    })
    .await;
    screen.session.set_sleep_timer(FfiSleepTimer::Off).unwrap();
    assert_eq!(screen.session.refresh_sleep_remaining(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_target_that_cannot_open_leaves_playback_alone() {
    let app = App::new();
    let clips = Clips::serving(vec![0; 1024]).await;
    let core = app.open().await;
    let (movie, ids) = split_film(&app, &core).await;
    let server = clips.add_to(&core).await;
    let screen = Screen::new(&app, &core);
    let target = FfiPlayTarget::File {
        source_id: server,
        path: "Clips/a.mkv".into(),
        file_id: None,
    };
    let open_id = open(&screen, &core, target).await.unwrap();
    until("the folder listed", || queue(&screen).total == 2).await;

    let failing = |target| {
        let (screen, core) = (&screen, &core);
        async move { open(screen, core, target).await.expect_err("opened") }
    };
    let missing = failing(FfiPlayTarget::Episode {
        episode_id: 999_999,
        file_id: None,
    })
    .await;
    assert!(matches!(missing, FfiSourceError::NotFound), "{missing:?}");
    let missing = failing(FfiPlayTarget::Movie {
        movie_id: 999_999,
        file_id: None,
    })
    .await;
    assert!(matches!(missing, FfiSourceError::NotFound), "{missing:?}");
    // A file that is not a version of this film.
    let foreign = failing(FfiPlayTarget::Movie {
        movie_id: movie,
        file_id: Some(ids[2]),
    })
    .await;
    assert!(matches!(foreign, FfiSourceError::NotFound), "{foreign:?}");
    std::fs::remove_dir_all(app.dir.join("phone")).unwrap();
    let offline = failing(FfiPlayTarget::Movie {
        movie_id: movie,
        file_id: Some(ids[0]),
    })
    .await;
    assert!(matches!(offline, FfiSourceError::Offline), "{offline:?}");

    assert_eq!(screen.session.state().open_id, open_id);
    assert_eq!(screen.player.urls().len(), 1);
    assert_eq!(queue(&screen).total, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_of_1200_episodes_is_read_quickly() {
    let app = App::new();
    let core = app.open().await;
    let names: Vec<String> = (1..=1200).map(|n| format!("L/{n}.mkv")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let phone = add_phone(&app, &core, &names[..1]).await;
    let ids = register(&core, phone, &names);
    let numbers: Vec<[u32; 1]> = (1..=1200).map(|n| [n]).collect();
    let files: Vec<(u64, u32, &[u32])> = ids
        .iter()
        .zip(&numbers)
        .map(|(&id, number)| (id, 1, number.as_slice()))
        .collect();
    let show = make_show(&core, &files);
    // Half watched, a few part way.
    for &id in &ids[..600] {
        saved(&core, id, 0, true);
    }
    for &id in &ids[600..620] {
        saved(&core, id, 200_000, false);
    }
    let detail = core.inner.db().get_show_detail(show).unwrap().unwrap();
    let first = detail.seasons[0].episodes[0].episode.id;
    let screen = Screen::new(&app, &core);
    let target = FfiPlayTarget::Episode {
        episode_id: first,
        file_id: None,
    };
    open(&screen, &core, target).await.unwrap();

    let timed = |what: &'static str| {
        let (screen, core) = (&screen, &core);
        async move {
            // The fastest of a few reads: with other work on the machine a
            // single one can take many times as long as the reading itself.
            let mut ms = f64::MAX;
            let mut list = None;
            for _ in 0..5 {
                let start = Instant::now();
                list = Some(contents(screen, core).await);
                ms = ms.min(start.elapsed().as_secs_f64() * 1_000.0);
            }
            let list = list.unwrap();
            println!("queue_contents, 1200 episodes, {what}: {ms:.1} ms");
            assert_eq!(list.items.len(), 1200);
            assert!(ms < 500.0, "{what}: {ms:.1} ms");
            list
        }
    };
    let list = timed("20 part way").await;
    assert_eq!(list.items[600].position_ms, Some(200_000));
    // The worst case: a lookup for every item.
    for &id in &ids {
        core.inner
            .db()
            .save_play_state(id, 200_000, 600_000, false, 200)
            .unwrap();
    }
    timed("all part way").await;
}
