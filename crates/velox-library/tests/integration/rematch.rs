//! Fixing matches: search, apply, custom films, splitting and undo.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_library::{
    apply_custom, apply_movie, apply_show, check_key, current_match, episode_table, restore_auto,
    search, split, ImageLoadError, ImageLoader, ImageLoaderConfig, ImageSources, KeyCheck,
    LibraryPipeline, RematchError, RowProblem, SearchOutcome, SourceReadError,
};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::{FileMatchState, SearchQuery, SourceInput, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_storage::{CustomCover, CustomFilm, ManualDecision, Rematch, VeloxDatabase};
use velox_test_support::{FakeFs, Response, TestServer};

use crate::common::*;

const SHORT_KEY: &str = "test-key";

/// A 1x1 PNG.
const PICTURE: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
    5, 0, 1, 255, 86, 199, 47, 13, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

struct Lib {
    path: PathBuf,
    db: Arc<VeloxDatabase>,
    server: TestServer,
    client: TmdbClient,
    fs: Arc<FakeFs>,
    source: u64,
    pipeline: Arc<LibraryPipeline>,
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.path.parent().unwrap());
    }
}

fn catalog() -> Catalog {
    Catalog::default()
        .movie(FixtureMovie::new(1, "Lantern Road", 2001))
        .movie(FixtureMovie::new(2, "Copper Meadow", 2005))
        .show(
            FixtureShow::new(7, "Paper Harbor", 2010)
                .season(1, 3)
                .season(2, 2),
        )
}

async fn lib(folder: &str, names: &[&str]) -> Lib {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "velox-rematch-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("library.db");
    let db = Arc::new(VeloxDatabase::open(path.to_str().unwrap()).unwrap());
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "test".into(),
            address: "/fictional/library".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap()
        .id;
    let server = start_tmdb(catalog()).await;
    let client = tmdb_client(&server);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(client.clone()));
    let fs = Arc::new(FakeFs::default());
    let files: Vec<(&str, u64)> = names.iter().map(|n| (*n, 900_000_000)).collect();
    root_folders(&fs, &[folder]);
    add_movie_folder(&fs, folder, &files);
    let lib = Lib {
        path,
        db,
        server,
        client,
        fs,
        source,
        pipeline,
    };
    lib.scan().await;
    lib
}

impl Lib {
    async fn scan(&self) {
        run_pipeline(&self.db, &self.pipeline, &self.fs, self.source).await;
    }

    fn id(&self, locator: &str) -> u64 {
        file_by_locator(&self.db, self.source, locator).id
    }

    fn state(&self, locator: &str) -> FileMatchState {
        file_by_locator(&self.db, self.source, locator).match_state
    }

    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.path).unwrap()
    }

    /// The movie a file belongs to: id, metadata id and title.
    fn movie_of(&self, file: u64) -> Option<(u64, Option<u64>, String)> {
        use rusqlite::OptionalExtension;
        self.sql()
            .query_row(
                "SELECT m.id, m.tmdb_id, m.title FROM movies m
                 JOIN movie_files f ON f.movie_id = m.id WHERE f.file_id = ?1",
                [file as i64],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, Option<i64>>(1)?.map(|id| id as u64),
                        row.get(2)?,
                    ))
                },
            )
            .optional()
            .unwrap()
    }

    /// Every row of every table a change may touch.
    fn dump(&self) -> Vec<String> {
        let conn = self.sql();
        let mut out = Vec::new();
        for table in [
            "files",
            "movies",
            "movie_genres",
            "movie_files",
            "shows",
            "show_genres",
            "seasons",
            "episodes",
            "episode_files",
            "people",
            "credits",
            "images",
            "track_choices",
            "review_groups",
            "review_candidates",
            "review_group_files",
        ] {
            let mut stmt = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
            let width = stmt.column_count();
            let mut rows: Vec<String> = stmt
                .query_map([], |row| {
                    let values: Vec<rusqlite::types::Value> =
                        (0..width).map(|i| row.get(i).unwrap()).collect();
                    Ok(format!("{table} {values:?}"))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            rows.sort();
            out.extend(rows);
        }
        out
    }

    fn dead_client(&self) -> TmdbClient {
        TmdbClient::new(TmdbConfig {
            api_base: "http://127.0.0.1:1/3".into(),
            credential: SHORT_KEY.into(),
            ..TmdbConfig::default()
        })
        .unwrap()
        .with_retry_base(std::time::Duration::from_millis(1))
    }
}

const FILM: &str = "Lantern Road (2001)";
const FILM_FILE: &str = "Lantern Road (2001).mkv";

fn film_path() -> String {
    format!("{FILM}/{FILM_FILE}")
}

#[tokio::test]
async fn a_new_choice_survives_rescans_and_undo_restores_every_table() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let file = lib.id(&film_path());
    let before = lib.dump();
    let old = lib.movie_of(file).unwrap();
    assert_eq!(old.1, Some(1));

    let undo = apply_movie(&lib.db, Some(&lib.client), &[file], 2)
        .await
        .unwrap();
    let new = lib.movie_of(file).unwrap();
    assert_eq!(new.1, Some(2));
    assert!(
        lib.db.get_movie(old.0).unwrap().is_none(),
        "old entry stays"
    );
    assert_eq!(lib.state(&film_path()), FileMatchState::Manual);
    lib.scan().await;
    assert_eq!(lib.movie_of(file).unwrap().1, Some(2));
    let manual = lib.db.list_manual_matches().unwrap();
    assert_eq!(manual.len(), 1);
    assert_eq!(manual[0].path, film_path());
    assert_eq!(manual[0].decision, ManualDecision::Movie { tmdb_id: 2 });

    // The scan may have touched scan times, so compare a fresh change.
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.movie_of(file).unwrap(), old);
    assert!(!lib.db.undo_rematch(&undo).unwrap());

    let undo = apply_movie(&lib.db, Some(&lib.client), &[file], 2)
        .await
        .unwrap();
    assert!(lib.db.undo_rematch(&undo).unwrap());
    let between = lib.dump();
    let undo = apply_movie(&lib.db, Some(&lib.client), &[file], 2)
        .await
        .unwrap();
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), between);
    assert_eq!(before.len(), between.len());
}

#[tokio::test]
async fn a_failed_fetch_changes_nothing() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let file = lib.id(&film_path());
    let before = lib.dump();
    let dead = lib.dead_client();
    for (client, id, expected) in [
        (Some(&dead), 2, "Unreachable"),
        (None, 2, "NoKey"),
        (Some(&lib.client), 999, "NotFound"),
    ] {
        let error = apply_movie(&lib.db, client, &[file], id).await.unwrap_err();
        assert_eq!(format!("{error:?}"), expected);
        let error = episode_table(&lib.db, client, &[file], id).await;
        assert!(error.is_err());
    }
    assert!(matches!(
        apply_movie(&lib.db, Some(&lib.client), &[12345], 2).await,
        Err(RematchError::NotFound)
    ));
    assert_eq!(lib.dump(), before);
}

#[tokio::test]
async fn an_older_undo_does_not_overwrite_a_newer_change() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let file = lib.id(&film_path());
    let first = apply_movie(&lib.db, Some(&lib.client), &[file], 2)
        .await
        .unwrap();
    apply_movie(&lib.db, Some(&lib.client), &[file], 1)
        .await
        .unwrap();
    let now = lib.dump();
    assert!(!lib.db.undo_rematch(&first).unwrap());
    assert_eq!(lib.dump(), now);
}

#[tokio::test]
async fn search_tells_every_outcome_apart() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let client = Some(&lib.client);
    let ids = |outcome: SearchOutcome| match outcome {
        SearchOutcome::Results(found) => found.iter().map(|c| c.tmdb_id).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        ids(search(client, "Copper Meadow", Some(2005), true).await),
        [2]
    );
    assert_eq!(ids(search(client, "#2", None, true).await), [2]);
    let link = "https://www.themoviedb.org/tv/7-paper-harbor";
    match search(client, link, None, true).await {
        SearchOutcome::Results(found) => {
            assert!(!found[0].movie);
            assert_eq!(found[0].seasons, vec![(1, 3), (2, 2)]);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(search(client, "  ", None, true).await, SearchOutcome::Idle);
    assert_eq!(
        search(client, "Nothing Of The Kind", None, true).await,
        SearchOutcome::NoResults
    );
    assert_eq!(
        search(client, "themoviedb.org/movie/999", None, true).await,
        SearchOutcome::NoSuchId { id: 999 }
    );
    assert_eq!(
        search(None, "Copper", None, true).await,
        SearchOutcome::NoKey
    );
    let dead = lib.dead_client();
    assert_eq!(
        search(Some(&dead), "Copper", None, true).await,
        SearchOutcome::Unreachable
    );
    let mut config = lib.client.config().clone();
    config.credential = "wrong".into();
    let wrong = TmdbClient::new(config).unwrap();
    assert_eq!(
        search(Some(&wrong), "Copper", None, true).await,
        SearchOutcome::BadKey
    );
}

#[tokio::test]
async fn checking_a_key_says_which_way_it_failed_and_never_shows_it() {
    let server = start_tmdb(catalog()).await;
    let config = |key: &str, base: String| TmdbConfig {
        api_base: base,
        credential: key.into(),
        ..TmdbConfig::default()
    };
    let good = format!("{}/3", server.base_url);
    assert_eq!(
        check_key(config(SHORT_KEY, good.clone())).await,
        KeyCheck::Valid
    );
    let secret = "secret-value-123";
    assert_eq!(
        check_key(config(secret, good.clone())).await,
        KeyCheck::Invalid
    );
    assert_eq!(check_key(config("", good.clone())).await, KeyCheck::Invalid);
    let dead = config(secret, "http://127.0.0.1:1/3".into());
    assert_eq!(check_key(dead.clone()).await, KeyCheck::Unreachable);

    let client = TmdbClient::new(dead.clone()).unwrap();
    let outcome = search(Some(&client), "Copper", None, true).await;
    let error = RematchError::from(client.movie_details(1).await.unwrap_err());
    for text in [
        format!("{dead:?}"),
        format!("{client:?}"),
        format!("{outcome:?}"),
        format!("{error:?} {error}"),
    ] {
        assert!(!text.contains(secret), "{text}");
    }
}

#[tokio::test]
async fn a_show_applies_what_fits_and_leaves_the_rest() {
    let names = ["clip a.mkv", "clip b.mkv", "clip c.mkv"];
    let lib = lib("Mystery", &names).await;
    let ids: Vec<u64> = names
        .iter()
        .map(|n| lib.id(&format!("Mystery/{n}")))
        .collect();
    let before = lib.dump();
    let mut table = episode_table(&lib.db, Some(&lib.client), &ids, 7)
        .await
        .unwrap();
    assert!(table.rows.iter().all(|row| !row.ready()));
    for (id, episode) in [(ids[0], 1), (ids[1], 9)] {
        table = table
            .edit(velox_library::EpisodeEdit::Set {
                file_id: id,
                season: 1,
                episode: Some(episode),
            })
            .unwrap();
    }
    assert!(matches!(
        table.rows[1].problem,
        Some(RowProblem::NoSuchEpisode { episodes: 3, .. })
    ));
    let undo = apply_show(&lib.db, Some(&lib.client), 7, &table.rows)
        .await
        .unwrap();
    assert_eq!(lib.state("Mystery/clip a.mkv"), FileMatchState::Manual);
    assert_ne!(lib.state("Mystery/clip b.mkv"), FileMatchState::Manual);
    let left: Vec<u64> = groups(&lib.db, lib.source)
        .iter()
        .flat_map(|g| g.file_ids.clone())
        .collect();
    assert!(left.contains(&ids[1]) && left.contains(&ids[2]) && !left.contains(&ids[0]));
    assert_eq!(
        lib.db.list_manual_matches().unwrap()[0].decision,
        ManualDecision::Episode {
            show_tmdb_id: Some(7),
            season: 1,
            episode: 1
        }
    );
    let show_id: i64 = lib
        .sql()
        .query_row("SELECT id FROM shows WHERE tmdb_id = 7", [], |r| r.get(0))
        .unwrap();
    let current = current_match(&lib.db, false, show_id as u64).unwrap();
    assert!(current.manual && current.editable);
    assert_eq!(current.files[0].episode, Some((1, 1)));

    // One file moved to another episode.
    let mut one = table.rows[0].clone();
    one.season = 2;
    one.episode = Some(2);
    let single = apply_show(&lib.db, Some(&lib.client), 7, std::slice::from_ref(&one))
        .await
        .unwrap();
    let current = current_match(&lib.db, false, show_id as u64).unwrap();
    assert_eq!(current.files[0].episode, Some((2, 2)));
    assert!(lib.db.undo_rematch(&single).unwrap());

    // With the later change taken back, the earlier one applies again.
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), before);
    assert!(matches!(
        apply_show(&lib.db, Some(&lib.client), 7, &table.rows[2..]).await,
        Err(RematchError::Invalid(_))
    ));
}

#[tokio::test]
async fn undoing_a_show_restores_the_unrecognized_group() {
    let names = [
        "Harbor S01E01.mkv",
        "Harbor S01E02.mkv",
        "Harbor special.mkv",
    ];
    let lib = lib("Mystery", &names).await;
    let ids: Vec<u64> = names
        .iter()
        .map(|n| lib.id(&format!("Mystery/{n}")))
        .collect();
    let mut table = episode_table(&lib.db, Some(&lib.client), &ids, 7)
        .await
        .unwrap();
    table = table
        .edit(velox_library::EpisodeEdit::Special {
            file_id: ids[2],
            special: true,
        })
        .unwrap();
    let before = lib.dump();
    let undo = apply_show(&lib.db, Some(&lib.client), 7, &table.rows)
        .await
        .unwrap();
    let specials: i64 = lib
        .sql()
        .query_row(
            "SELECT COUNT(*) FROM episodes WHERE season_number = 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(specials, 1);
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), before);
}

#[tokio::test]
async fn a_film_the_user_describes_keeps_what_was_typed() {
    let lib = lib("Home", &["beach day.mkv"]).await;
    let file = lib.id("Home/beach day.mkv");
    let before = lib.dump();
    let film = CustomFilm {
        title: "Beach Day".into(),
        year: Some(2019),
        genre: Some("Home Video".into()),
        overview: None,
        cover: Some(CustomCover {
            local_path: "cover.png".into(),
            width: 1,
            height: 1,
            size_bytes: PICTURE.len() as u64,
        }),
    };
    assert!(matches!(
        apply_custom(&lib.db, &[file], CustomFilm::default()),
        Err(RematchError::Invalid(_))
    ));
    let undo = apply_custom(&lib.db, &[file], film).unwrap();
    let (movie_id, tmdb, title) = lib.movie_of(file).unwrap();
    assert_eq!((tmdb, title.as_str()), (None, "Beach Day"));
    let detail = lib.db.get_movie_detail(movie_id).unwrap().unwrap();
    assert_eq!(detail.movie.year, Some(2019));
    assert_eq!(detail.movie.genres, ["Home Video"]);
    // It is found by its title and remembers where playback stopped.
    let found = lib
        .db
        .search(
            lib.db.begin_search(),
            &SearchQuery {
                text: "Beach Day".into(),
                scope: None,
                limit: 5,
            },
        )
        .unwrap();
    assert!(found.best.is_some());
    lib.db
        .save_play_state(file, 60_000, 600_000, false, 1_800_000_000)
        .unwrap();
    assert!(lib.db.get_movie_progress(movie_id).unwrap().is_some());
    lib.scan().await;
    assert_eq!(lib.movie_of(file).unwrap().2, "Beach Day");
    assert_eq!(
        lib.db.list_manual_matches().unwrap()[0].decision,
        ManualDecision::Custom {
            title: "Beach Day".into(),
            year: Some(2019),
            genres: vec!["Home Video".into()],
            overview: None,
        }
    );
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert!(lib.movie_of(file).is_none());
    assert_eq!(lib.dump().len(), before.len());
}

#[tokio::test]
async fn versions_split_apart_and_merge_back() {
    let names = [
        "Lantern Road (2001) 1080p.mkv",
        "Lantern Road (2001) 2160p.mkv",
    ];
    let lib = lib(FILM, &names).await;
    let ids: Vec<u64> = names
        .iter()
        .map(|n| lib.id(&format!("{FILM}/{n}")))
        .collect();
    let movie = lib.movie_of(ids[0]).unwrap().0;
    assert_eq!(lib.movie_of(ids[1]).unwrap().0, movie);
    assert!(matches!(
        split(&lib.db, movie, &ids),
        Err(RematchError::Invalid(_))
    ));
    let before = lib.dump();
    let undo = split(&lib.db, movie, &ids[1..]).unwrap();
    assert_ne!(lib.movie_of(ids[1]).unwrap().0, movie);
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), before);

    split(&lib.db, movie, &ids[1..]).unwrap();
    apply_movie(&lib.db, Some(&lib.client), &ids, 1)
        .await
        .unwrap();
    assert_eq!(lib.movie_of(ids[0]), lib.movie_of(ids[1]));
    let merged = lib.movie_of(ids[0]).unwrap().0;
    let current = current_match(&lib.db, true, merged).unwrap();
    assert_eq!(current.files.len(), 2);
    assert!(current.manual);

    // Every version moves to another film and the old entry goes.
    let before = lib.dump();
    let undo = apply_movie(&lib.db, Some(&lib.client), &ids, 2)
        .await
        .unwrap();
    assert!(lib.db.get_movie(merged).unwrap().is_none());
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), before);
    assert!(matches!(
        current_match(&lib.db, true, 9999),
        Err(RematchError::NotFound)
    ));
}

#[tokio::test]
async fn restoring_muting_and_retrying_can_be_taken_back() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let file = lib.id(&film_path());
    apply_movie(&lib.db, Some(&lib.client), &[file], 2)
        .await
        .unwrap();
    let before = lib.dump();
    let undo = restore_auto(&lib.db, &[file]).unwrap();
    assert_eq!(lib.state(&film_path()), FileMatchState::Pending);
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), before);
    assert!(matches!(
        restore_auto(&lib.db, &[]),
        Err(RematchError::Invalid(_))
    ));
    restore_auto(&lib.db, &[file]).unwrap();
    assert_eq!(
        lib.db.list_manual_matches().unwrap()[0].decision,
        ManualDecision::Automatic
    );
    lib.scan().await;
    assert_eq!(lib.movie_of(file).unwrap().1, Some(1));

    let other = self::lib("Home", &["beach day.mkv"]).await;
    let group = groups(&other.db, other.source)[0].id;
    let before = other.dump();
    let undo = other
        .db
        .rematch(&Rematch::Mute {
            group_id: group,
            muted: true,
        })
        .unwrap();
    assert!(groups(&other.db, other.source)[0].muted);
    assert!(other.db.retry_unrecognized().unwrap().is_empty());
    assert!(other.db.undo_rematch(&undo).unwrap());
    assert_eq!(other.dump(), before);
    assert_eq!(other.db.retry_unrecognized().unwrap(), vec![other.source]);
    assert_eq!(other.state("Home/beach day.mkv"), FileMatchState::Pending);
    assert!(other
        .db
        .rematch(&Rematch::Mute {
            group_id: 999,
            muted: true
        })
        .is_err());
}

#[tokio::test]
async fn media_server_files_are_left_alone() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let file = lib.id(&film_path());
    // A media server's library is not scanned, so the source changes kind
    // after it was filled.
    lib.sql()
        .execute("UPDATE sources SET kind = 'jellyfin'", [])
        .unwrap();
    let before = lib.dump();
    assert!(matches!(
        apply_movie(&lib.db, Some(&lib.client), &[file], 2).await,
        Err(RematchError::NotEditable)
    ));
    assert_eq!(lib.dump(), before);
    let movie = lib.movie_of(file).unwrap().0;
    let current = current_match(&lib.db, true, movie).unwrap();
    assert!(!current.editable);
    assert_eq!(current.server_files, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn choosing_while_a_scan_runs_keeps_the_choice() {
    let names: Vec<String> = (0..30).map(|i| format!("clip {i}.mkv")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let lib = lib("Home", &names).await;
    let file = lib.id("Home/clip 0.mkv");
    for round in 0..8 {
        lib.db.retry_unrecognized().unwrap();
        let (pipeline, fs, source) = (Arc::clone(&lib.pipeline), Arc::clone(&lib.fs), lib.source);
        let scan = tokio::spawn(async move {
            pipeline
                .run(source, fs, "", CancellationToken::new(), |_| {})
                .await
        });
        let wanted = 1 + round % 2;
        apply_movie(&lib.db, Some(&lib.client), &[file], wanted)
            .await
            .unwrap();
        scan.await.unwrap().expect("scan survives");
        assert_eq!(lib.movie_of(file).unwrap().1, Some(wanted));
        assert_eq!(lib.state("Home/clip 0.mkv"), FileMatchState::Manual);
    }
}

struct NoSources;

impl ImageSources for NoSources {
    fn read<'a>(
        &'a self,
        _: u64,
        _: &'a str,
        _: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceReadError>> {
        Box::pin(async { Err(SourceReadError::NotFound) })
    }
}

#[tokio::test]
async fn a_candidate_poster_goes_through_the_image_cache() {
    let lib = lib(FILM, &[FILM_FILE]).await;
    let images = velox_test_support::start_server(|request: velox_test_support::Request| {
        if request.path().ends_with("ok.png") {
            Response::bytes(200, "image/png", PICTURE.to_vec())
        } else {
            Response::new(404)
        }
    })
    .await;
    let loader = ImageLoader::new(
        Arc::clone(&lib.db),
        Arc::new(NoSources),
        ImageLoaderConfig::new(lib.path.parent().unwrap().join("images")),
        tokio::runtime::Handle::current(),
    );
    let url = format!("{}/ok.png", images.base_url);
    let loaded = loader
        .load_remote(&url, 100, CancellationToken::new())
        .await
        .unwrap();
    assert!(loaded.path.exists());
    let missing = format!("{}/missing.png", images.base_url);
    assert_eq!(
        loader
            .load_remote(&missing, 100, CancellationToken::new())
            .await
            .unwrap_err(),
        ImageLoadError::NotAvailable
    );
    let stored = loader.store_user_image(PICTURE.to_vec()).await.unwrap();
    assert_eq!((stored.width, stored.height), (1, 1));
    assert!(loader
        .store_user_image(b"not a picture".to_vec())
        .await
        .is_err());
    assert!(!lib.server.requests.lock().unwrap().is_empty());
}

fn specials_catalog() -> Catalog {
    Catalog::default()
        .show(
            FixtureShow::new(7, "Paper Harbor", 2010)
                .season(0, 3)
                .season(1, 3)
                .season(2, 2),
        )
        .show(FixtureShow::new(8, "Paper Kite", 2012).season(1, 4))
}

impl Lib {
    /// Points the library's requests at another server.
    async fn serve(
        &mut self,
        handler: impl Fn(velox_test_support::Request) -> Response + Send + Sync + 'static,
    ) {
        self.server = velox_test_support::start_server(handler).await;
        self.client =
            tmdb_client(&self.server).with_retry_base(std::time::Duration::from_millis(1));
        self.pipeline.set_tmdb(Some(self.client.clone()));
    }

    /// The title of the special each file is linked to, with its number.
    fn special_of(&self, file: u64) -> (u32, String) {
        self.sql()
            .query_row(
                "SELECT e.episode_number, e.title FROM episodes e
                 JOIN episode_files f ON f.episode_id = e.id
                 WHERE f.file_id = ?1 AND e.season_number = 0",
                [file as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }
}

#[tokio::test]
async fn unnumbered_specials_go_after_every_known_one_and_are_titled_by_name() {
    let names = [
        "Paper Harbor SP.mkv",
        "Paper Harbor NCOP.mkv",
        "Paper Harbor - 05.mkv",
        "extra.mkv",
    ];
    let mut lib = lib("Mystery", &names).await;
    lib.serve(catalog_handler(specials_catalog())).await;
    let ids: Vec<u64> = names
        .iter()
        .map(|n| lib.id(&format!("Mystery/{n}")))
        .collect();

    let table = episode_table(&lib.db, Some(&lib.client), &ids[3..], 7)
        .await
        .unwrap()
        .edit(velox_library::EpisodeEdit::Set {
            file_id: ids[3],
            season: 0,
            episode: Some(1),
        })
        .unwrap();
    apply_show(&lib.db, Some(&lib.client), 7, &table.rows)
        .await
        .unwrap();
    assert_eq!(lib.special_of(ids[3]).0, 1);

    let mut table = episode_table(&lib.db, Some(&lib.client), &ids[..3], 7)
        .await
        .unwrap();
    for &file_id in &ids[..3] {
        table = table
            .edit(velox_library::EpisodeEdit::Special {
                file_id,
                special: true,
            })
            .unwrap();
    }
    assert!(table.rows.iter().all(|row| row.special_number.is_none()));
    apply_show(&lib.db, Some(&lib.client), 7, &table.rows)
        .await
        .unwrap();
    let specials: Vec<(u32, String)> = ids[..3].iter().map(|&id| lib.special_of(id)).collect();
    assert_eq!(
        specials,
        [
            (4, "SP".to_string()),
            (5, "Paper Harbor NCOP".to_string()),
            (6, "Paper Harbor - 05".to_string()),
        ]
    );
    assert_eq!(lib.special_of(ids[3]).0, 1);

    // Applying again keeps the numbers and the titles.
    let again = episode_table(&lib.db, Some(&lib.client), &ids[..3], 7)
        .await
        .unwrap();
    assert_eq!(again.rows[0].special_number, Some(4));
    apply_show(&lib.db, Some(&lib.client), 7, &again.rows)
        .await
        .unwrap();
    lib.scan().await;
    let kept: Vec<(u32, String)> = ids[..3].iter().map(|&id| lib.special_of(id)).collect();
    assert_eq!(kept, specials);

    // A fresh change, taken back, leaves every table as it was.
    restore_auto(&lib.db, &ids[..3]).unwrap();
    let before = lib.dump();
    let undo = apply_show(&lib.db, Some(&lib.client), 7, &table.rows)
        .await
        .unwrap();
    assert!(lib.db.undo_rematch(&undo).unwrap());
    assert_eq!(lib.dump(), before);
}

#[tokio::test]
async fn one_season_that_cannot_be_fetched_leaves_the_library_as_it_was() {
    let names = ["clip a.mkv", "clip b.mkv"];
    let mut lib = lib("Mystery", &names).await;
    let ids: Vec<u64> = names
        .iter()
        .map(|n| lib.id(&format!("Mystery/{n}")))
        .collect();
    let catalog = specials_catalog();
    let handler = catalog_handler(catalog);
    lib.serve(move |request| {
        if request.path() == "/3/tv/7/season/2" {
            Response::new(500)
        } else {
            handler(request)
        }
    })
    .await;
    let mut table = episode_table(&lib.db, Some(&lib.client), &ids, 7)
        .await
        .unwrap();
    for (file_id, season) in [(ids[0], 1), (ids[1], 2)] {
        table = table
            .edit(velox_library::EpisodeEdit::Set {
                file_id,
                season,
                episode: Some(1),
            })
            .unwrap();
    }
    let before = lib.dump();
    assert!(matches!(
        apply_show(&lib.db, Some(&lib.client), 7, &table.rows).await,
        Err(RematchError::Unreachable)
    ));
    assert_eq!(lib.dump(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_show_that_never_answers_does_not_hold_the_search_back() {
    let handler = catalog_handler(specials_catalog());
    let server = velox_test_support::start_server(move |request| {
        if request.path() == "/3/tv/7" {
            handler(request).delay(std::time::Duration::from_secs(60))
        } else {
            handler(request)
        }
    })
    .await;
    let client = tmdb_client(&server);
    let started = std::time::Instant::now();
    let outcome = search(Some(&client), "Paper", None, false).await;
    let took = started.elapsed();
    let SearchOutcome::Results(found) = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!(found.len(), 2);
    let seasons = |id| &found.iter().find(|c| c.tmdb_id == id).unwrap().seasons;
    assert!(seasons(7).is_empty());
    assert_eq!(seasons(8), &vec![(1, 4)]);
    assert!(took < std::time::Duration::from_secs(5), "{took:?}");
}
