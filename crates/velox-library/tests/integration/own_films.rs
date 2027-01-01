use crate::common;

use common::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use velox_library::LibraryPipeline;
use velox_model::library::{
    FileMatchState, FileTarget, FolderKind, LibraryFolderRule, MatchOrigin,
};
use velox_storage::VeloxDatabase;
use velox_test_support::{FakeFs, TestServer};

struct Library {
    db: Arc<VeloxDatabase>,
    fs: Arc<FakeFs>,
    source: u64,
    pipeline: Arc<LibraryPipeline>,
}

impl Library {
    /// A library that reads only what the folders say.
    fn new(kind: FolderKind) -> Self {
        let db = memory_db();
        let source = create_source(&db);
        db.set_library_folders(
            source,
            &[LibraryFolderRule {
                path: String::new(),
                included: true,
                kind,
            }],
        )
        .unwrap();
        let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
        Self {
            db,
            fs: Arc::new(FakeFs::new()),
            source,
            pipeline,
        }
    }

    async fn online(kind: FolderKind, catalog: Catalog) -> (Self, TestServer) {
        let server = start_tmdb(catalog).await;
        let library = Self::new(kind);
        library.pipeline.set_tmdb(Some(tmdb_client(&server)));
        (library, server)
    }

    fn folder(&self, folder: &str, videos: &[&str], nfos: &[(&str, String)]) {
        root_folders(&self.fs, &[folder]);
        let videos: Vec<(&str, u64)> = videos
            .iter()
            .enumerate()
            .map(|(index, name)| (*name, 100 + index as u64))
            .collect();
        let extras: Vec<(&str, &str)> = nfos
            .iter()
            .map(|(name, text)| (*name, text.as_str()))
            .collect();
        folder_with(&self.fs, folder, &videos, &extras);
    }

    async fn scan(&self) {
        run_pipeline(&self.db, &self.pipeline, &self.fs, self.source).await;
    }

    /// Movie title to the names of its files.
    fn movies(&self) -> BTreeMap<String, Vec<String>> {
        let mut movies: BTreeMap<(u64, String), Vec<String>> = BTreeMap::new();
        for file in all_files(&self.db, self.source) {
            let link = self.db.list_file_links(&[file.id]).unwrap();
            let Some(id) = link.first().and_then(|link| link.movie_id) else {
                continue;
            };
            let title = self.db.get_movie(id).unwrap().unwrap().title;
            let name = file.locator.rsplit('/').next().unwrap().to_string();
            movies.entry((id, title)).or_default().push(name);
        }
        let mut by_title = BTreeMap::new();
        for ((id, title), mut names) in movies {
            names.sort();
            let title = if by_title.contains_key(&title) {
                format!("{title} #{id}")
            } else {
                title
            };
            by_title.insert(title, names);
        }
        by_title
    }

    /// Title and file count of everything waiting to be confirmed.
    fn waiting(&self) -> Vec<(String, usize)> {
        let mut waiting: Vec<(String, usize)> = groups(&self.db, self.source)
            .into_iter()
            .map(|group| (group.title, group.file_ids.len()))
            .collect();
        waiting.sort();
        waiting
    }

    fn file_counts(&self) -> Vec<usize> {
        let mut counts: Vec<usize> = self.movies().values().map(Vec::len).collect();
        counts.sort_unstable();
        counts
    }

    fn episodes_of(&self, name: &str) -> usize {
        let file = all_files(&self.db, self.source)
            .into_iter()
            .find(|file| file.locator.ends_with(name))
            .unwrap();
        self.db
            .list_file_links(&[file.id])
            .unwrap()
            .first()
            .map_or(0, |link| link.episodes.len())
    }

    fn id_of(&self, name: &str) -> u64 {
        all_files(&self.db, self.source)
            .into_iter()
            .find(|file| file.locator.ends_with(name))
            .unwrap()
            .id
    }
}

fn movie_nfo(title: &str, extra: &str) -> String {
    format!("<movie><title>{title}</title>{extra}</movie>")
}

fn expect(movies: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
    movies
        .iter()
        .map(|(title, files)| {
            (
                title.to_string(),
                files.iter().map(|name| name.to_string()).collect(),
            )
        })
        .collect()
}

const THREE: [&str; 3] = [
    "Blue Harbor 1.mkv",
    "Blue Harbor 2.mkv",
    "Blue Harbor 3.mkv",
];

fn three_nfos() -> Vec<(&'static str, String)> {
    vec![
        ("Blue Harbor 1.nfo", movie_nfo("First Tide", "")),
        ("Blue Harbor 2.nfo", movie_nfo("Second Tide", "")),
        ("Blue Harbor 3.nfo", movie_nfo("Third Tide", "")),
    ]
}

fn three_films() -> BTreeMap<String, Vec<String>> {
    expect(&[
        ("First Tide", &["Blue Harbor 1.mkv"]),
        ("Second Tide", &["Blue Harbor 2.mkv"]),
        ("Third Tide", &["Blue Harbor 3.mkv"]),
    ])
}

#[tokio::test]
async fn films_with_their_own_nfo_are_separate_in_auto_and_movie_folders() {
    for kind in [FolderKind::Auto, FolderKind::Movie] {
        let library = Library::new(kind);
        library.folder("Films", &THREE, &three_nfos());
        library.scan().await;
        assert_eq!(library.movies(), three_films(), "{kind:?}");
    }
}

#[tokio::test]
async fn a_show_folder_does_not_look_at_film_nfo() {
    let library = Library::new(FolderKind::Show);
    library.folder("Blue Harbor", &THREE, &three_nfos());
    library.scan().await;
    assert_eq!(library.movies(), BTreeMap::new());
}

#[tokio::test]
async fn a_film_nfo_wins_over_a_name_that_looks_like_an_episode() {
    for kind in [FolderKind::Auto, FolderKind::Movie] {
        let library = Library::new(kind);
        library.folder(
            "Films",
            &["Night Run S01E02.mkv"],
            &[("Night Run S01E02.nfo", movie_nfo("Night Run", ""))],
        );
        library.scan().await;
        assert_eq!(
            library.movies(),
            expect(&[("Night Run", &["Night Run S01E02.mkv"])]),
            "{kind:?}"
        );
    }
}

/// Two files with their own NFO; returns how many files each movie holds.
/// The names are tried both as variants of one name, which are grouped
/// together before the NFO is read, and as unrelated names, which are not.
async fn pair(first: (&str, &str), second: (&str, &str)) -> Vec<usize> {
    let mut results = Vec::new();
    for [a, b] in [["clip 1080p", "clip 2160p"], ["alpha", "beta"]] {
        let library = Library::new(FolderKind::Movie);
        library.folder(
            "Films",
            &[&format!("{a}.mkv"), &format!("{b}.mkv")],
            &[
                (&format!("{a}.nfo"), movie_nfo(first.0, first.1)),
                (&format!("{b}.nfo"), movie_nfo(second.0, second.1)),
            ],
        );
        library.scan().await;
        results.push(library.file_counts());
    }
    assert_eq!(results[0], results[1], "{first:?} {second:?}");
    results.remove(0)
}

#[tokio::test]
async fn ids_then_title_and_year_decide_whether_two_files_are_one_film() {
    let tmdb = |id: u32| format!("<tmdbid>{id}</tmdbid><year>2001</year>");
    let (one, two, year) = (tmdb(1), tmdb(2), "<year>2001</year>");
    // A shared id is enough, whatever the titles say.
    assert_eq!(pair(("Tide", &one), ("Other Name", &one)).await, [2]);
    // Conflicting ids keep two films with one title apart.
    assert_eq!(pair(("Tide", &one), ("Tide", &two)).await, [1, 1]);
    // Without an id on one side, title and year decide.
    assert_eq!(pair(("Tide", &one), ("Tide", year)).await, [2]);
    assert_eq!(pair(("Tide", year), ("Tide", year)).await, [2]);
    assert_eq!(
        pair(("Tide", year), ("Tide", "<year>1999</year>")).await,
        [1, 1]
    );
    assert_eq!(pair(("Tide", year), ("Ebb", year)).await, [1, 1]);
}

#[tokio::test]
async fn a_file_without_nfo_goes_with_the_film_it_is_a_variant_of() {
    for kind in [FolderKind::Auto, FolderKind::Movie] {
        let library = Library::new(kind);
        library.folder(
            "Films",
            &[
                "Long Road cd1.mkv",
                "Long Road cd2.mkv",
                "Blue Harbor 1080p.mkv",
                "Blue Harbor 2160p.mkv",
                "Night Run.mkv",
            ],
            &[
                ("Long Road cd1.nfo", movie_nfo("Long Road", "")),
                ("Blue Harbor 2160p.nfo", movie_nfo("Blue Harbor", "")),
            ],
        );
        library.scan().await;
        let movies = library.movies();
        assert_eq!(
            movies.get("Long Road").map(Vec::len),
            Some(2),
            "{kind:?} {movies:?}"
        );
        assert_eq!(
            movies.get("Blue Harbor").map(Vec::len),
            Some(2),
            "{kind:?} {movies:?}"
        );
        // The unrelated file is left to the usual rules, which need a lookup.
        assert_eq!(movies.len(), 2, "{kind:?} {movies:?}");
    }
}

#[tokio::test]
async fn episodes_stay_a_show_when_films_leave_the_folder() {
    for kind in [FolderKind::Auto, FolderKind::Movie] {
        let library = Library::new(kind);
        let episode = |number: u32| {
            format!(
                "<episodedetails><showtitle>Harbor Watch</showtitle><season>1</season>\
                 <episode>{number}</episode><title>Part {number}</title></episodedetails>"
            )
        };
        library.folder(
            "Mixed",
            &[
                "Harbor Watch S01E01.mkv",
                "Harbor Watch S01E02.mkv",
                "Night Run.mkv",
            ],
            &[
                ("Harbor Watch S01E01.nfo", episode(1)),
                ("Harbor Watch S01E02.nfo", episode(2)),
                ("Night Run.nfo", movie_nfo("Night Run", "")),
            ],
        );
        library.scan().await;
        assert_eq!(
            library.movies(),
            expect(&[("Night Run", &["Night Run.mkv"])]),
            "{kind:?}"
        );
        assert_eq!(
            library.episodes_of("Harbor Watch S01E01.mkv"),
            1,
            "{kind:?}"
        );
        assert_eq!(
            library.episodes_of("Harbor Watch S01E02.mkv"),
            1,
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn folder_nfo_still_describes_its_folder() {
    let library = Library::new(FolderKind::Movie);
    library.folder(
        "Films",
        &["Blue Harbor 1.mkv", "Blue Harbor 2.mkv"],
        &[("movie.nfo", movie_nfo("Blue Harbor Complete", ""))],
    );
    library.scan().await;
    assert_eq!(library.file_counts(), [2]);

    let library = Library::new(FolderKind::Auto);
    library.folder(
        "Harbor Watch",
        &["Harbor Watch 01.mkv", "Harbor Watch 02.mkv"],
        &[(
            "tvshow.nfo",
            "<tvshow><title>Harbor Watch</title></tvshow>".to_string(),
        )],
    );
    library.scan().await;
    assert_eq!(library.movies(), BTreeMap::new());
}

fn harbor_catalog() -> Catalog {
    [
        "Blue Harbor",
        "Blue Harbor 1",
        "Blue Harbor 2",
        "Blue Harbor 3",
    ]
    .iter()
    .enumerate()
    .fold(Catalog::default(), |catalog, (index, title)| {
        catalog.movie(FixtureMovie::new(700 + index as u64, title, 2001))
    })
}

fn waiting_for(titles: &[(&str, usize)]) -> Vec<(String, usize)> {
    titles
        .iter()
        .map(|(title, count)| (title.to_string(), *count))
        .collect()
}

#[tokio::test]
async fn numbered_names_in_a_film_folder_are_separate_films() {
    // Without a year the lookup asks, so the groups show what was searched.
    let (library, _server) = Library::online(FolderKind::Movie, harbor_catalog()).await;
    library.folder("Films", &THREE, &[]);
    library.scan().await;
    assert_eq!(
        library.waiting(),
        waiting_for(&[
            ("Blue Harbor 1", 1),
            ("Blue Harbor 2", 1),
            ("Blue Harbor 3", 1),
        ])
    );

    let (library, _server) = Library::online(FolderKind::Movie, harbor_catalog()).await;
    library.folder("Films", &["Blue Harbor.mkv", "Blue Harbor 2.mkv"], &[]);
    library.scan().await;
    assert_eq!(
        library.waiting(),
        waiting_for(&[("Blue Harbor", 1), ("Blue Harbor 2", 1)])
    );
}

#[tokio::test]
async fn parts_and_the_films_own_folder_keep_numbered_files_together() {
    for (folder, files) in [
        ("Films", ["Blue Harbor cd1.mkv", "Blue Harbor cd2.mkv"]),
        (
            "Films",
            ["Blue Harbor part 1.mkv", "Blue Harbor part 2.mkv"],
        ),
        ("Blue Harbor", ["Blue Harbor 1.mkv", "Blue Harbor 2.mkv"]),
        (
            "Blue Harbor (2001)",
            ["Blue Harbor 1.mkv", "Blue Harbor 2.mkv"],
        ),
    ] {
        let (library, _server) = Library::online(FolderKind::Movie, harbor_catalog()).await;
        library.folder(folder, &files, &[]);
        library.scan().await;
        let mut counts = library.file_counts();
        counts.extend(library.waiting().iter().map(|(_, count)| count));
        assert_eq!(counts, [2], "{folder} {files:?}");
    }
}

#[tokio::test]
async fn a_film_added_later_leaves_the_others_alone() {
    for kind in [FolderKind::Auto, FolderKind::Movie] {
        let library = Library::new(kind);
        let nfos = three_nfos();
        library.folder("Films", &THREE[..2], &nfos[..2]);
        library.scan().await;
        let before = library.movies();
        assert_eq!(before.len(), 2, "{kind:?}");
        library.folder("Films", &THREE, &nfos);
        library.scan().await;
        assert_eq!(library.movies(), three_films(), "{kind:?}");
    }
}

/// Files first taken for one film part ways once each has an NFO, and the
/// position stays with the file that was watched.
async fn split_after_nfo(online: bool, ids: bool) {
    let mut catalog = harbor_catalog();
    for (id, title) in [
        (801, "First Tide"),
        (802, "Second Tide"),
        (803, "Third Tide"),
    ] {
        catalog = catalog.movie(FixtureMovie::new(id, title, 2001));
    }
    let (library, _server) = Library::online(FolderKind::Movie, catalog).await;
    library.folder("Blue Harbor (2001)", &THREE, &[]);
    library.scan().await;
    assert_eq!(library.file_counts(), [3], "merged without NFO");
    let watched = library.id_of("Blue Harbor 2.mkv");
    library
        .db
        .save_play_state(watched, 40_000, 100_000, false, 10)
        .unwrap();
    if !online {
        library.pipeline.set_tmdb(None);
    }
    let nfos: Vec<(&str, String)> = if ids {
        vec![
            (
                "Blue Harbor 1.nfo",
                movie_nfo("First Tide", "<tmdbid>801</tmdbid>"),
            ),
            (
                "Blue Harbor 2.nfo",
                movie_nfo("Second Tide", "<tmdbid>802</tmdbid>"),
            ),
            (
                "Blue Harbor 3.nfo",
                movie_nfo("Third Tide", "<tmdbid>803</tmdbid>"),
            ),
        ]
    } else {
        three_nfos()
    };
    library.folder("Blue Harbor (2001)", &THREE, &nfos);
    library.scan().await;
    assert_eq!(library.movies(), three_films(), "online {online} ids {ids}");
    assert_eq!(library.id_of("Blue Harbor 2.mkv"), watched);
    let state = library.db.get_play_state(watched).unwrap().unwrap();
    assert_eq!(state.position_ms, 40_000);
}

#[tokio::test]
async fn later_nfo_splits_a_merged_film_offline() {
    split_after_nfo(false, false).await;
}

#[tokio::test]
async fn later_nfo_splits_a_merged_film_online() {
    split_after_nfo(true, false).await;
    split_after_nfo(true, true).await;
}

#[tokio::test]
async fn later_nfo_turns_numbered_episodes_into_films() {
    let catalog = Catalog::default().show(FixtureShow::new(900, "Blue Harbor", 2001).season(1, 3));
    let (library, _server) = Library::online(FolderKind::Auto, catalog).await;
    library.folder("Blue Harbor (2001)", &THREE, &[]);
    library.scan().await;
    assert_eq!(library.episodes_of("Blue Harbor 2.mkv"), 1);
    library.pipeline.set_tmdb(None);
    library.folder("Blue Harbor (2001)", &THREE, &three_nfos());
    library.scan().await;
    assert_eq!(library.movies(), three_films());
}

#[tokio::test]
async fn a_manual_choice_is_not_changed() {
    let library = Library::new(FolderKind::Movie);
    library.folder(
        "Films",
        &THREE,
        &[("Blue Harbor 3.nfo", movie_nfo("Chosen Film", ""))],
    );
    library.scan().await;
    let chosen = library
        .db
        .list_file_links(&[library.id_of("Blue Harbor 3.mkv")])
        .unwrap()[0]
        .movie_id
        .unwrap();
    library
        .db
        .link_files(
            &[library.id_of("Blue Harbor 2.mkv")],
            &FileTarget::Movie(chosen),
            MatchOrigin::Manual,
        )
        .unwrap();
    library.folder("Films", &THREE, &three_nfos());
    library.scan().await;
    let file = all_files(&library.db, library.source)
        .into_iter()
        .find(|file| file.locator.ends_with("Blue Harbor 2.mkv"))
        .unwrap();
    assert_eq!(file.match_state, FileMatchState::Manual);
    let link = library.db.list_file_links(&[file.id]).unwrap().remove(0);
    assert_eq!(link.movie_id, Some(chosen));
}

/// Run with `--ignored --nocapture` to see the time.
#[tokio::test]
#[ignore = "timing run over a large folder"]
async fn a_thousand_films_in_one_folder() {
    for with_nfo in [true, false] {
        let library = Library::new(FolderKind::Movie);
        let videos: Vec<String> = (1..=1000)
            .map(|n| format!("Blue Harbor {n:04}.mkv"))
            .collect();
        let names: Vec<(String, String)> = (1..=1000)
            .filter(|_| with_nfo)
            .map(|n| {
                (
                    format!("Blue Harbor {n:04}.nfo"),
                    movie_nfo(&format!("Tide {n:04}"), ""),
                )
            })
            .collect();
        let videos: Vec<&str> = videos.iter().map(String::as_str).collect();
        let nfos: Vec<(&str, String)> = names
            .iter()
            .map(|(name, text)| (name.as_str(), text.clone()))
            .collect();
        library.folder("Films", &videos, &nfos);
        let start = std::time::Instant::now();
        library.scan().await;
        println!(
            "with_nfo={with_nfo} elapsed={:?} movies={}",
            start.elapsed(),
            library.movies().len()
        );
    }
}
