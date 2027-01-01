//! What an import must not get wrong. Every title here is made up.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use velox_library::{apply_custom, LibraryOptions, LibraryPipeline};
use velox_model::library::{
    LibraryFile, MovieDetail, SearchFile, SearchQuery, SearchScope, SourceInput, SourceKind,
};
use velox_storage::{CustomFilm, VeloxDatabase};
use velox_test_support::{fdir, FakeFs};

use crate::common::{
    add_movie_folder, create_source, memory_db, nfo_bytes, pipeline_options, root_folders,
    run_pipeline,
};
use crate::media_server::{movie, show_items, App};

const GB: u64 = 1_000_000_000;

async fn jellyfin(db: Arc<VeloxDatabase>, items: Vec<Value>) -> App {
    App::add(SourceKind::Jellyfin, db, items).await
}

/// A folder source files what it can read from names, without a metadata
/// service.
fn names_options() -> LibraryOptions {
    LibraryOptions {
        library_from_names: true,
        ..pipeline_options()
    }
}

/// A folder source with these files in `Films`, already scanned.
async fn folder_source(db: &Arc<VeloxDatabase>, files: &[(&str, u64)]) -> (u64, Arc<FakeFs>) {
    let source = create_source(db);
    let fs = Arc::new(FakeFs::new());
    add_movie_folder(&fs, "Films", files);
    root_folders(&fs, &["Films"]);
    scan(db, &fs, source).await;
    assert!(
        !movies_of(db, source).is_empty(),
        "the folder's films are filed"
    );
    (source, fs)
}

async fn scan(db: &Arc<VeloxDatabase>, fs: &Arc<FakeFs>, source: u64) {
    let pipeline = LibraryPipeline::new(Arc::clone(db), names_options());
    run_pipeline(db, &pipeline, fs, source).await;
}

fn files_of(db: &VeloxDatabase, source: u64) -> Vec<LibraryFile> {
    db.list_library_files_for_source(source).unwrap()
}

/// The movie each file of a source is linked to.
fn movies_of(db: &VeloxDatabase, source: u64) -> Vec<u64> {
    let ids: Vec<u64> = files_of(db, source).iter().map(|file| file.id).collect();
    let mut movies: Vec<u64> = db
        .list_file_links(&ids)
        .unwrap()
        .iter()
        .filter_map(|link| link.movie_id)
        .collect();
    movies.sort_unstable();
    movies
}

fn film(db: &VeloxDatabase, id: u64) -> MovieDetail {
    db.get_movie_detail(id).unwrap().unwrap()
}

fn people(detail: &MovieDetail) -> Vec<String> {
    detail
        .people
        .iter()
        .map(|c| c.person.name.clone())
        .collect()
}

fn set(app: &App, id: &str, key: &str, value: Value) {
    let mut state = app.state.lock().unwrap();
    let item = state.items.iter_mut().find(|item| item["Id"] == id);
    item.unwrap()[key] = value;
}

#[tokio::test(flavor = "multi_thread")]
async fn genres_and_people_from_a_local_nfo_survive_the_server() {
    let db = memory_db();
    let app = jellyfin(
        Arc::clone(&db),
        vec![movie("m1", "Night Ferry", 1988, Some(21))],
    )
    .await;
    app.import(true).await;

    let local = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    root_folders(&fs, &["Night Ferry (1988)"]);
    fs.set_file_bytes(
        "Night Ferry (1988)/movie.nfo",
        nfo_bytes(
            "<movie><title>Night Ferry</title><year>1988</year><tmdbid>21</tmdbid>\
             <plot>From the file</plot><genre>Noir</genre>\
             <actor><name>Bo Reed</name></actor></movie>",
        ),
    );
    add_movie_folder(
        &fs,
        "Night Ferry (1988)",
        &[("Night Ferry (1988).mkv", 5_000), ("movie.nfo", 100)],
    );
    scan(&db, &fs, local).await;
    let id = movies_of(&db, local)[0];
    assert_eq!(film(&db, id).movie.genres, ["Noir"]);

    set(&app, "m1", "Genres", json!(["Western"]));
    app.import(true).await;
    assert_eq!(film(&db, id).movie.genres, ["Noir"], "refresh");
    assert_eq!(people(&film(&db, id)), ["Bo Reed"], "refresh");

    db.remove_source(app.source).unwrap();
    assert_eq!(film(&db, id).movie.genres, ["Noir"], "removal");
    assert_eq!(people(&film(&db, id)), ["Bo Reed"], "removal");
}

#[tokio::test(flavor = "multi_thread")]
async fn ratings_are_updated_and_restored_whatever_their_digits() {
    for round in 0..2 {
        // Exact tenths, then tenths as a 32-bit server number prints them.
        let rating = |tenths: u32| {
            if round == 0 {
                f64::from(tenths) / 10.0
            } else {
                f64::from(tenths as f32 / 10.0)
            }
        };
        let db = memory_db();
        // Numbered names would read as the episodes of a show.
        let title = |n: u32| {
            let letter = |i: u32| char::from(b'a' + i as u8);
            format!("Tale qu{}{}o", letter(n / 26), letter(n % 26))
        };
        let names: Vec<String> = (1..=100)
            .map(|n| format!("{} (2001).mkv", title(n)))
            .collect();
        let files: Vec<(&str, u64)> = names.iter().map(|name| (name.as_str(), 5_000)).collect();
        let (local, _) = folder_source(&db, &files).await;
        let items = (1..=100)
            .map(|n| {
                let mut item = movie(&format!("m{n}"), &title(n), 2001, None);
                item["CommunityRating"] = json!(rating(n));
                item
            })
            .collect();
        let app = jellyfin(Arc::clone(&db), items).await;
        app.import(true).await;
        for n in 1..=100 {
            set(
                &app,
                &format!("m{n}"),
                "CommunityRating",
                json!(rating(101 - n)),
            );
        }
        app.import(true).await;
        let mut found: Vec<f64> = movies_of(&db, local)
            .into_iter()
            .map(|id| film(&db, id).movie.rating.unwrap())
            .collect();
        found.sort_by(f64::total_cmp);
        assert_eq!(found.len(), 100);
        for (n, value) in (1..=100).zip(&found) {
            assert!((value - rating(n)).abs() < 1e-6, "{round}: {value} for {n}");
        }
        db.remove_source(app.source).unwrap();
        let kept: Vec<u64> = movies_of(&db, local)
            .into_iter()
            .filter(|id| film(&db, *id).movie.rating.is_some())
            .collect();
        assert!(
            kept.is_empty(),
            "round {round}: {} not restored",
            kept.len()
        );
    }
}

fn identify(app: &App, id: &str, name: &str, year: u32, tmdb: u64) {
    set(app, id, "Name", json!(name));
    set(app, id, "ProductionYear", json!(year));
    set(app, id, "ProviderIds", json!({"Tmdb": tmdb.to_string()}));
    set(
        app,
        id,
        "Overview",
        json!(format!("Server text for {name}")),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_match_on_the_server_updates_its_own_entry_in_place() {
    let app = jellyfin(memory_db(), vec![movie("m1", "Wrong Film", 2000, Some(11))]).await;
    app.import(true).await;
    let id = movies_of(&app.db, app.source)[0];
    identify(&app, "m1", "Right Film", 2004, 12);
    app.import(true).await;
    assert_eq!(movies_of(&app.db, app.source), [id]);
    let movie = film(&app.db, id).movie;
    assert_eq!(
        (movie.title.as_str(), movie.tmdb_id),
        ("Right Film", Some(12))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_match_on_the_server_leaves_local_files_where_they_were() {
    let db = memory_db();
    let (local, _) = folder_source(&db, &[("Night Ferry (1988).mkv", 5_000)]).await;
    let before = movies_of(&db, local);
    let app = jellyfin(
        Arc::clone(&db),
        vec![movie("m1", "Night Ferry", 1988, Some(21))],
    )
    .await;
    app.import(true).await;
    assert_eq!(movies_of(&db, app.source), before, "merged");

    identify(&app, "m1", "Other Film", 1999, 99);
    app.import(true).await;
    assert_eq!(movies_of(&db, local), before);
    let old = film(&db, before[0]).movie;
    assert_eq!((old.title.as_str(), old.tmdb_id), ("Night Ferry", None));
    assert_eq!(old.overview, None);
    let new = movies_of(&db, app.source)[0];
    assert_ne!(new, before[0]);
    assert_eq!(film(&db, new).movie.tmdb_id, Some(99));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_match_joins_the_entry_that_already_has_the_id() {
    let items = vec![
        movie("m1", "First Take", 2000, Some(31)),
        movie("m2", "Second Take", 2002, Some(32)),
    ];
    let app = jellyfin(memory_db(), items).await;
    app.import(true).await;
    identify(&app, "m1", "Second Take", 2002, 32);
    app.import(true).await;
    let target = app.db.find_movie_id_by_tmdb(32).unwrap().unwrap();
    assert_eq!(movies_of(&app.db, app.source), [target, target]);
    assert_eq!(app.db.find_movie_id_by_tmdb(31).unwrap(), None);
}

/// `(season, episode)` of each file of a source that is linked to an episode.
fn episodes_of(db: &VeloxDatabase, source: u64) -> Vec<(u32, u32)> {
    let ids: Vec<u64> = files_of(db, source).iter().map(|file| file.id).collect();
    let mut found: Vec<(u32, u32)> = db
        .list_file_links(&ids)
        .unwrap()
        .iter()
        .flat_map(|link| {
            link.episodes
                .iter()
                .map(|e| e.episode_id)
                .collect::<Vec<_>>()
        })
        .map(|id| {
            let episode = db.get_episode(id).unwrap().unwrap();
            (episode.season_number, episode.episode_number)
        })
        .collect();
    found.sort_unstable();
    found
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renumbered_episode_moves_its_file() {
    let app = jellyfin(memory_db(), show_items()).await;
    app.import(true).await;
    assert_eq!(episodes_of(&app.db, app.source), [(1, 1), (1, 2), (1, 3)]);
    set(&app, "e1", "IndexNumber", json!(6));
    app.import(true).await;
    assert_eq!(episodes_of(&app.db, app.source), [(1, 2), (1, 3), (1, 6)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_that_changes_between_pages_marks_nothing() {
    for (delete, add) in [(true, false), (false, true), (true, true)] {
        let items = (0..500)
            .map(|n| movie(&format!("m{n}"), &format!("Film {n}"), 2001, None))
            .collect();
        let app = jellyfin(memory_db(), items).await;
        app.import(true).await;
        {
            let mut state = app.state.lock().unwrap();
            // Gone for good: a complete list would mark it.
            state.items.retain(|item| item["Id"] != "m450");
            state.delete_mid_list = delete.then(|| "m0".to_string());
            state.add_mid_list = add.then(|| movie("new", "Late Arrival", 2002, None));
        }
        let report = app.import(true).await;
        assert_eq!(report.scan.files_marked_missing, 0, "{delete} {add}");
        // A quiet pass then marks what is gone, and only that.
        let report = app.import(true).await;
        let gone = 1 + u64::from(delete);
        assert_eq!(report.scan.files_marked_missing, gone, "{delete} {add}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn files_of_listed_but_skipped_items_stay() {
    let mut items = show_items();
    items.push(movie("m1", "Amber Lighthouse", 2019, Some(11)));
    let app = jellyfin(memory_db(), items).await;
    app.import(true).await;
    set(&app, "e1", "IndexNumber", Value::Null);
    let mut source = movie("m1", "x", 1, None)["MediaSources"].clone();
    source[0]["VideoType"] = "Iso".into();
    set(&app, "m1", "MediaSources", source);
    for full in [true, false] {
        let report = app.import(full).await;
        assert_eq!(report.scan.files_marked_missing, 0, "full: {full}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_episode_of_an_unknown_series_brings_a_full_import() {
    let app = jellyfin(memory_db(), vec![movie("m1", "Lone Film", 2001, None)]).await;
    app.import(true).await;
    {
        let mut state = app.state.lock().unwrap();
        state.items.extend(show_items());
        state.changed = vec!["e1".to_string()];
    }
    app.import(false).await;
    assert_eq!(episodes_of(&app.db, app.source), [(1, 1), (1, 2), (1, 3)]);
}

/// Files found inside one source. Outside a source, an episode that matches
/// stands for its file.
fn search(db: &VeloxDatabase, source_id: u64, text: &str) -> Vec<SearchFile> {
    let query = SearchQuery {
        text: text.into(),
        scope: Some(SearchScope {
            source_id,
            folder: String::new(),
        }),
        limit: 20,
    };
    let found = db.search(db.begin_search(), &query).unwrap();
    found.here.items
}

#[tokio::test(flavor = "multi_thread")]
async fn equal_names_are_all_found_and_show_no_ids() {
    let mut items = Vec::new();
    for (series, title) in [("qzseries1", "Harbor Notes"), ("qzseries2", "Tin Garden")] {
        items.push(json!({"Id": series, "Name": title, "Type": "Series", "Parent": "shows"}));
        items.push(json!({
            "Id": format!("{series}ep"), "Name": "Homecoming", "Type": "Episode",
            "Parent": "shows", "SeriesId": series, "ParentIndexNumber": 1, "IndexNumber": 1,
            "MediaSources": [{"Id": format!("{series}ms"), "Container": "mkv", "Size": 10}]
        }));
    }
    let app = jellyfin(memory_db(), items).await;
    app.import(true).await;
    let found = search(&app.db, app.source, "Homecoming");
    let mut opened: Vec<String> = found.iter().filter_map(|f| f.open_path.clone()).collect();
    opened.sort();
    let mut stored: Vec<String> = files_of(&app.db, app.source)
        .into_iter()
        .map(|file| file.locator)
        .collect();
    stored.sort();
    assert_eq!(opened, stored);
    for file in found {
        assert_eq!(file.path, "S01E01 - Homecoming.mkv");
    }
}

/// `item`, with the server's own path and size for its file.
fn stored_as(mut item: Value, path: Option<&str>, size: u64) -> Value {
    let source = &mut item["MediaSources"][0];
    source["Size"] = json!(size);
    if let Some(path) = path {
        source["Path"] = json!(path);
    }
    item
}

/// A server film under another language, with the title in the file name as
/// its original title.
fn translated(id: &str, path: Option<&str>, size: u64) -> Value {
    let mut item = movie(id, "雾港", 2001, Some(41));
    item["OriginalTitle"] = json!("Another Original");
    stored_as(item, path, size)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_file_is_the_same_film_in_either_order() {
    // The folder source spells the name decomposed, as a Mac may.
    let local_name = "Kiri no Mina\u{304b}\u{3099} (2001).mkv";
    let server_path = "D:\\media\\films\\KIRI NO MINA\u{304c} (2001).MKV";
    for server_first in [false, true] {
        let db = memory_db();
        let item = translated("m1", Some(server_path), 3 * GB);
        let (app, local) = if server_first {
            let app = jellyfin(Arc::clone(&db), vec![item]).await;
            app.import(true).await;
            let (local, _) = folder_source(&db, &[(local_name, 3 * GB)]).await;
            (app, local)
        } else {
            let (local, _) = folder_source(&db, &[(local_name, 3 * GB)]).await;
            let app = jellyfin(Arc::clone(&db), vec![item]).await;
            app.import(true).await;
            (app, local)
        };
        assert_eq!(
            movies_of(&db, local),
            movies_of(&db, app.source),
            "server first: {server_first}"
        );
        assert_eq!(film(&db, movies_of(&db, local)[0]).movie.title, "雾港");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn size_alone_joins_only_a_large_and_unambiguous_file() {
    for (server_path, size, joined) in [
        (Some("/films/Different Name.mkv"), 3 * GB, false),
        (None, 3 * GB, true),
        (None, 5_000, false),
    ] {
        let db = memory_db();
        let (local, _) = folder_source(&db, &[("Kiri (2001).mkv", size)]).await;
        let item = translated("m1", server_path, size);
        let app = jellyfin(Arc::clone(&db), vec![item]).await;
        app.import(true).await;
        assert_eq!(
            movies_of(&db, local) == movies_of(&db, app.source),
            joined,
            "{server_path:?} {size}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_title_that_is_the_other_original_title_joins() {
    let db = memory_db();
    let (local, _) = folder_source(&db, &[("Another Original (2001).mkv", 5_000)]).await;
    let app = jellyfin(Arc::clone(&db), vec![translated("m1", None, 10)]).await;
    app.import(true).await;
    assert_eq!(movies_of(&db, local), movies_of(&db, app.source));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_film_matched_by_hand_takes_the_same_file_and_keeps_its_title() {
    let db = memory_db();
    let (local, _) = folder_source(&db, &[("clip 7 (2001).mkv", 3 * GB)]).await;
    let ids: Vec<u64> = files_of(&db, local).iter().map(|file| file.id).collect();
    let custom = CustomFilm {
        title: "My Own Name".into(),
        year: None,
        ..CustomFilm::default()
    };
    apply_custom(&db, &ids, custom).unwrap();
    let item = translated("m1", Some("/films/clip 7 (2001).mkv"), 3 * GB);
    let app = jellyfin(Arc::clone(&db), vec![item]).await;
    app.import(true).await;
    let id = movies_of(&db, local)[0];
    assert_eq!(movies_of(&db, app.source), [id]);
    let movie = film(&db, id).movie;
    assert_eq!(movie.title, "My Own Name");
    assert!(movie.overview.is_some(), "empty fields are filled");
}

/// A show under another language than its files, with the server's season 2.
fn translated_show() -> Vec<Value> {
    let mut items = vec![json!({
        "Id": "s9", "Name": "潮声", "Type": "Series", "Parent": "shows",
        "Overview": "Server text", "Genres": ["Drama"]
    })];
    for number in [1u32, 2] {
        items.push(json!({
            "Id": format!("s9e{number}"), "Name": format!("Chapter {number}"),
            "Type": "Episode", "Parent": "shows", "SeriesId": "s9",
            "ParentIndexNumber": 2, "IndexNumber": number,
            "MediaSources": [{"Id": format!("s9m{number}"), "Container": "mkv",
                "Size": 2 * GB + u64::from(number),
                "Path": format!("/tv/Shio no Koe - S01E1{number}.mkv")}]
        }));
    }
    items
}

async fn show_folder(db: &Arc<VeloxDatabase>) -> u64 {
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "shows".into(),
            address: "/fictional/shows".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap()
        .id;
    let fs = Arc::new(FakeFs::new());
    add_movie_folder(
        &fs,
        "Shio no Koe/Season 1",
        &[
            ("Shio no Koe - S01E11.mkv", 2 * GB + 1),
            ("Shio no Koe - S01E12.mkv", 2 * GB + 2),
        ],
    );
    fs.set_folder("Shio no Koe", vec![fdir("Shio no Koe", "Season 1")]);
    root_folders(&fs, &["Shio no Koe"]);
    scan(db, &fs, source).await;
    assert_eq!(
        episodes_of(db, source).len(),
        2,
        "the folder's episodes are filed"
    );
    source
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_files_are_the_same_show_and_episodes_in_either_order() {
    for server_first in [false, true] {
        let db = memory_db();
        let (app, local) = if server_first {
            let app = jellyfin(Arc::clone(&db), translated_show()).await;
            app.import(true).await;
            let local = show_folder(&db).await;
            (app, local)
        } else {
            let local = show_folder(&db).await;
            let app = jellyfin(Arc::clone(&db), translated_show()).await;
            app.import(true).await;
            (app, local)
        };
        let links = |source| {
            let ids: Vec<u64> = files_of(&db, source).iter().map(|file| file.id).collect();
            let mut episodes: Vec<u64> = db
                .list_file_links(&ids)
                .unwrap()
                .iter()
                .flat_map(|link| {
                    link.episodes
                        .iter()
                        .map(|e| e.episode_id)
                        .collect::<Vec<_>>()
                })
                .collect();
            episodes.sort_unstable();
            episodes
        };
        assert_eq!(links(local).len(), 2, "server first: {server_first}");
        assert_eq!(
            links(local),
            links(app.source),
            "server first: {server_first}"
        );
        let show = db.get_episode(links(local)[0]).unwrap().unwrap().show_id;
        let seasons = db.get_show_detail(show).unwrap().unwrap().seasons;
        assert_eq!(seasons.len(), 1, "server first: {server_first}");
    }
}

/// Every row that describes the library, except what only the server owns.
fn dump(path: &Path, server: u64) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut rows = Vec::new();
    for query in [
        "SELECT * FROM movies ORDER BY id".to_string(),
        "SELECT * FROM shows ORDER BY id".to_string(),
        "SELECT * FROM seasons ORDER BY id".to_string(),
        "SELECT * FROM episodes ORDER BY id".to_string(),
        "SELECT * FROM movie_genres ORDER BY movie_id, genre".to_string(),
        "SELECT * FROM show_genres ORDER BY show_id, genre".to_string(),
        "SELECT c.media_type, c.media_id, p.name, c.role, c.character_name, c.ordering
         FROM credits c JOIN people p ON p.id = c.person_id ORDER BY 1, 2, 3"
            .to_string(),
        format!("SELECT * FROM files WHERE source_id != {server} ORDER BY id"),
        format!(
            "SELECT l.* FROM movie_files l JOIN files f ON f.id = l.file_id
             WHERE f.source_id != {server} ORDER BY 1, 2"
        ),
        format!(
            "SELECT l.* FROM episode_files l JOIN files f ON f.id = l.file_id
             WHERE f.source_id != {server} ORDER BY 1, 2"
        ),
        format!(
            "SELECT owner_type, owner_id, kind, source_path FROM images
             WHERE source_id IS NOT {server} ORDER BY 1, 2, 3"
        ),
    ] {
        let mut stmt = conn.prepare(&query).unwrap();
        let names: Vec<String> = stmt.column_names().map(str::to_string).collect();
        let mut found = stmt.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let cells: Vec<String> = names
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let value: rusqlite::types::Value = row.get(i).unwrap();
                    format!("{name}={value:?}")
                })
                .collect();
            rows.push(cells.join(" "));
        }
    }
    rows
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_server_leaves_local_entries_as_they_were() {
    let dir: PathBuf = std::env::temp_dir().join(format!("velox-removal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("library.db");
    let db = Arc::new(VeloxDatabase::open(&path).unwrap());
    let (_films, _) = folder_source(&db, &[("Kiri (2001).mkv", 3 * GB)]).await;
    show_folder(&db).await;
    let mut items = translated_show();
    items.push(translated("m1", Some("/films/Kiri (2001).mkv"), 3 * GB));
    let app = jellyfin(Arc::clone(&db), items).await;
    let server = app.source;
    // The source itself is not part of what is compared.
    let before = dump(&path, server);
    app.import(true).await;
    assert_ne!(dump(&path, server), before, "the server added something");
    db.remove_source(server).unwrap();
    let after = dump(&path, server);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(after, before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_is_asked_for_no_more_than_needed() {
    let mut items = show_items();
    items.push(movie("m1", "Amber Lighthouse", 2019, Some(11)));
    let app = jellyfin(memory_db(), items).await;
    app.server.take_recorded();
    app.import(true).await;
    let param = |request: &crate::fake_server::RecordedRequest, name: &str| {
        let found = request.query.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.clone()).unwrap_or_default()
    };
    for request in app.server.take_recorded() {
        let kind = param(&request, "includeItemTypes");
        if !kind.is_empty() {
            let people = param(&request, "fields").contains("People");
            assert_eq!(people, kind == "Movie" || kind == "Series", "{kind}");
        }
    }
    // 2023-11-14T22:13:20Z
    let key = format!("server_import.{}.films", app.source);
    app.db.set_setting(&key, "1700000000").unwrap();
    app.import(false).await;
    let films: Vec<(String, String)> = app
        .server
        .take_recorded()
        .iter()
        .filter(|request| param(request, "parentId") == "films")
        .map(|r| (param(r, "minDateLastSaved"), param(r, "limit")))
        .collect();
    assert_eq!(films[0].0, "2023-11-13T22:13:20Z");
    assert_eq!(films[1], (String::new(), "1000".to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_times_out_is_asked_again_at_half_the_size() {
    let items = (0..120)
        .map(|n| movie(&format!("m{n}"), &format!("Film {n}"), 2001, None))
        .collect();
    let app = jellyfin(memory_db(), items).await;
    app.state.lock().unwrap().slow_over = Some(60);
    let report = app.import(true).await;
    assert_eq!(report.movies_matched, 120);
    assert_eq!(files_of(&app.db, app.source).len(), 120);
}
