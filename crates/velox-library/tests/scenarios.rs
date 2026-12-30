mod common;

use common::*;
use std::sync::Arc;
use velox_library::LibraryPipeline;
use velox_model::library::{FileMatchState, FolderKind, ReviewReason};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, FakeFs};

type Setup = Box<dyn Fn(&FakeFs, &VeloxDatabase, u64)>;
type CatalogFn = Box<dyn Fn() -> Catalog>;

enum Expected {
    Movie {
        tmdb: u64,
        files: usize,
    },
    Movies {
        tmdb: Vec<u64>,
    },
    Show {
        tmdb: u64,
        episodes: Vec<(u32, u32)>,
    },
    Shows {
        episodes: Vec<(u64, u32, u32)>,
    },
    Review {
        reason: ReviewReason,
        file_count: usize,
        candidates: Vec<u64>,
        known_show: Option<u64>,
    },
    Ignored {
        files: usize,
    },
}

struct Scenario {
    name: &'static str,
    setup: Setup,
    catalog: CatalogFn,
    expected: Expected,
}

fn movie_catalog(id: u64, title: &'static str, year: u16) -> CatalogFn {
    Box::new(move || Catalog::default().movie(FixtureMovie::new(id, title, year)))
}

fn show_catalog(id: u64, title: &'static str, year: u16, seasons: &'static [u32]) -> CatalogFn {
    Box::new(move || {
        let mut show = FixtureShow::new(id, title, year);
        for season in seasons {
            show = show.season(*season, 6);
        }
        Catalog::default().show(show)
    })
}

fn folder_setup(
    folder: &'static str,
    videos: Vec<(&'static str, u64)>,
    extras: Vec<(&'static str, &'static str)>,
) -> Setup {
    Box::new(move |fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
        if !folder.is_empty() {
            root_folders(fs, &[folder]);
        }
        folder_with(fs, folder, &videos, &extras);
    })
}

fn single_movie(folder: &'static str, filename: &'static str) -> Setup {
    folder_setup(folder, vec![(filename, 100)], Vec::new())
}

fn show_seasons_setup(
    root: &'static str,
    seasons: Vec<(&'static str, Vec<(&'static str, u64)>)>,
) -> Setup {
    Box::new(move |fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
        let season_refs: Vec<(&str, &[(&str, u64)])> = seasons
            .iter()
            .map(|(name, files)| (*name, files.as_slice()))
            .collect();
        add_show_folders(fs, root, &season_refs);
    })
}

fn scenarios() -> Vec<Scenario> {
    let mut cases = Vec::new();
    let mut add = |name, setup: Setup, catalog: CatalogFn, expected| {
        cases.push(Scenario {
            name,
            setup,
            catalog,
            expected,
        });
    };

    add(
        "movie_single_folder",
        single_movie("Harbor Film (2020)", "Harbor Film (2020).mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_release_tags",
        single_movie("", "Harbor Film 2020 1080p WEB-DL x264-FakeGroup.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_folder_with_generic_file",
        single_movie("Harbor Film (2020)", "video.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_tmdb_tag_in_filename",
        single_movie("Harbor Film (2020)", "Harbor Film (2020) {tmdb-1001}.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_imdb_tag_in_filename",
        single_movie(
            "Harbor Film (2020)",
            "Harbor Film (2020) [imdbid=tt1234567].mkv",
        ),
        Box::new(|| {
            let mut movie = FixtureMovie::new(1001, "Harbor Film", 2020);
            movie.imdb_id = Some("tt1234567".into());
            Catalog::default().movie(movie)
        }),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_multiversion",
        folder_setup(
            "Harbor Film (2020)",
            vec![
                ("Harbor Film (2020) 1080p.mkv", 100),
                ("Harbor Film (2020) 2160p.mkv", 101),
            ],
            Vec::new(),
        ),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 2,
        },
    );
    add(
        "movie_parts_cd",
        folder_setup(
            "Harbor Film (2020)",
            vec![
                ("Harbor Film (2020) CD1.mkv", 100),
                ("Harbor Film (2020) CD2.mkv", 101),
            ],
            Vec::new(),
        ),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 2,
        },
    );
    add(
        "movie_disc_bdmv",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Disc Film"]);
            fs.set_folder("Disc Film", vec![fdir("Disc Film", "BDMV")]);
            fs.set_folder("Disc Film/BDMV", vec![fdir("Disc Film/BDMV", "STREAM")]);
            fs.set_folder(
                "Disc Film/BDMV/STREAM",
                vec![
                    ffile("Disc Film/BDMV/STREAM", "00001.m2ts", 100, 100),
                    ffile("Disc Film/BDMV/STREAM", "00002.m2ts", 200, 100),
                ],
            );
        }),
        movie_catalog(1003, "Disc Film", 2020),
        Expected::Movie {
            tmdb: 1003,
            files: 1,
        },
    );
    add(
        "movie_mixed_folder_two_movies",
        folder_setup(
            "Mixed",
            vec![
                ("Alpha Film (2020).mkv", 100),
                ("Beta Film (2021).mkv", 101),
            ],
            vec![(
                "movie.nfo",
                "<movie><title>Wrong</title><tmdbid>9999</tmdbid></movie>",
            )],
        ),
        Box::new(|| {
            Catalog::default()
                .movie(FixtureMovie::new(1011, "Alpha Film", 2020))
                .movie(FixtureMovie::new(1012, "Beta Film", 2021))
        }),
        Expected::Movies {
            tmdb: vec![1011, 1012],
        },
    );
    add(
        "movie_nfo_with_tmdb_id",
        folder_setup(
            "Harbor Film (2020)",
            vec![("Harbor Film (2020).mkv", 100)],
            vec![(
                "movie.nfo",
                "<movie><title>Harbor Film</title><tmdbid>1001</tmdbid><year>2020</year></movie>",
            )],
        ),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_nfo_title_without_id",
        folder_setup(
            "Unknown Folder",
            vec![("Unknown File.mkv", 100)],
            vec![(
                "movie.nfo",
                "<movie><title>Harbor Film</title><year>2020</year></movie>",
            )],
        ),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_nfo_bad_xml_falls_back",
        folder_setup(
            "Harbor Film (2020)",
            vec![("Harbor Film (2020).mkv", 100)],
            vec![("movie.nfo", "<movie><title>broken")],
        ),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_nfo_oversized_falls_back",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Harbor Film (2020)"]);
            folder_with(
                fs,
                "Harbor Film (2020)",
                &[("Harbor Film (2020).mkv", 100)],
                &[],
            );
            let huge = format!(
                "<movie><title>{}</title></movie>",
                "x".repeat(2 * 1024 * 1024 + 10)
            );
            let path = "Harbor Film (2020)/movie.nfo";
            fs.set_file_bytes(path, huge.into_bytes());
            let entries = vec![
                ffile("Harbor Film (2020)", "Harbor Film (2020).mkv", 100, 100),
                velox_test_support::ffile_etag(
                    "Harbor Film (2020)",
                    "movie.nfo",
                    2 * 1024 * 1024 + 50,
                    100,
                    Some("huge-nfo"),
                ),
            ];
            fs.set_folder("Harbor Film (2020)", entries);
        }),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "movie_nfo_id_conflict_review",
        folder_setup(
            "Conflict Film",
            vec![("Conflict Film (2020) {tmdb-1021}.mkv", 100)],
            vec![(
                "movie.nfo",
                "<movie><title>Conflict Film</title><tmdbid>1022</tmdbid><year>2020</year></movie>",
            )],
        ),
        Box::new(|| {
            Catalog::default()
                .movie(FixtureMovie::new(1021, "Conflict Film", 2020))
                .movie(FixtureMovie::new(1022, "Conflict Film", 2020))
        }),
        Expected::Review {
            reason: ReviewReason::Ambiguous,
            file_count: 1,
            candidates: vec![1021, 1022],
            known_show: None,
        },
    );
    add(
        "movie_low_confidence_without_id_review",
        single_movie("Unknowns", "无年份影片.mkv"),
        Box::new(|| {
            Catalog::default().movie({
                let mut movie = FixtureMovie::new(1031, "无年份影片", 2020);
                movie.year = None;
                movie
            })
        }),
        Expected::Review {
            reason: ReviewReason::Ambiguous,
            file_count: 1,
            candidates: vec![1031],
            known_show: None,
        },
    );
    add(
        "movie_not_found_review",
        single_movie("Missing Film (2020)", "Missing Film (2020).mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Review {
            reason: ReviewReason::NotFound,
            file_count: 1,
            candidates: Vec::new(),
            known_show: None,
        },
    );
    add(
        "movie_ambiguous_two_candidates",
        single_movie("Twin Film (2020)", "Twin Film (2020).mkv"),
        Box::new(|| {
            Catalog::default()
                .movie(FixtureMovie::new(1041, "Twin Film", 2020))
                .movie(FixtureMovie::new(1042, "Twin Film", 2020))
        }),
        Expected::Review {
            reason: ReviewReason::Ambiguous,
            file_count: 1,
            candidates: vec![1041, 1042],
            known_show: None,
        },
    );
    add(
        "movie_year_prefers_exact",
        single_movie("Harbor Film (2020)", "Harbor Film (2020).mkv"),
        Box::new(|| {
            Catalog::default()
                .movie(FixtureMovie::new(1050, "Harbor Film", 2019))
                .movie(FixtureMovie::new(1051, "Harbor Film", 2020))
        }),
        Expected::Movie {
            tmdb: 1051,
            files: 1,
        },
    );
    add(
        "movie_two_same_title_different_years",
        folder_setup(
            "Collection",
            vec![
                ("Harbor Film (2019).mkv", 100),
                ("Harbor Film (2020).mkv", 101),
            ],
            Vec::new(),
        ),
        Box::new(|| {
            Catalog::default()
                .movie(FixtureMovie::new(1061, "Harbor Film", 2019))
                .movie(FixtureMovie::new(1062, "Harbor Film", 2020))
        }),
        Expected::Movies {
            tmdb: vec![1061, 1062],
        },
    );
    add(
        "movie_nfo_id_only",
        folder_setup(
            "Unknown Folder",
            vec![("Unknown.mkv", 100)],
            vec![("movie.nfo", "<movie><tmdbid>1071</tmdbid></movie>")],
        ),
        movie_catalog(1071, "Catalog Film", 2020),
        Expected::Movie {
            tmdb: 1071,
            files: 1,
        },
    );
    add(
        "movie_unicode_title",
        single_movie("海边 (2023)", "海边 (2023).mkv"),
        movie_catalog(1072, "海边", 2023),
        Expected::Movie {
            tmdb: 1072,
            files: 1,
        },
    );
    add(
        "movie_low_confidence_with_id_still_links",
        single_movie("Unknowns", "无年份影片 {tmdb-1073}.mkv"),
        Box::new(|| {
            Catalog::default().movie({
                let mut movie = FixtureMovie::new(1073, "无年份影片", 2020);
                movie.year = None;
                movie
            })
        }),
        Expected::Movie {
            tmdb: 1073,
            files: 1,
        },
    );

    add(
        "show_single_season",
        show_seasons_setup(
            "Quiet Signal",
            vec![(
                "Season 1",
                vec![
                    ("Quiet Signal S01E01.mkv", 100),
                    ("Quiet Signal S01E02.mkv", 101),
                ],
            )],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1), (1, 2)],
        },
    );
    add(
        "show_multi_season",
        show_seasons_setup(
            "Quiet Signal",
            vec![
                (
                    "Season 1",
                    vec![
                        ("Quiet Signal S01E01.mkv", 100),
                        ("Quiet Signal S01E02.mkv", 101),
                    ],
                ),
                (
                    "Season 2",
                    vec![
                        ("Quiet Signal S02E01.mkv", 102),
                        ("Quiet Signal S02E02.mkv", 103),
                    ],
                ),
            ],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1, 2]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1), (1, 2), (2, 1), (2, 2)],
        },
    );
    add(
        "show_all_in_one_folder",
        folder_setup(
            "All Shows",
            vec![
                ("Quiet Signal S01E01.mkv", 100),
                ("Night Harbor S01E01.mkv", 101),
            ],
            Vec::new(),
        ),
        Box::new(|| {
            Catalog::default()
                .show(FixtureShow::new(2001, "Quiet Signal", 2020).season(1, 1))
                .show(FixtureShow::new(2002, "Night Harbor", 2021).season(1, 1))
        }),
        Expected::Shows {
            episodes: vec![(2001, 1, 1), (2002, 1, 1)],
        },
    );
    add(
        "show_running_within_first_season",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("01.mkv", 100), ("02.mkv", 101)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1), (1, 2)],
        },
    );
    add(
        "show_running_last_season_future",
        single_movie("Quiet Signal", "Quiet Signal 03.mkv"),
        Box::new(|| {
            Catalog::default().show(FixtureShow::new(2001, "Quiet Signal", 2020).season(1, 2))
        }),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 3)],
        },
    );
    add(
        "show_running_single_season_too_far_review",
        single_movie("Quiet Signal", "Quiet Signal 08.mkv"),
        Box::new(|| {
            Catalog::default().show(FixtureShow::new(2001, "Quiet Signal", 2020).season(1, 2))
        }),
        Expected::Review {
            reason: ReviewReason::EpisodeUnknown,
            file_count: 1,
            candidates: Vec::new(),
            known_show: Some(2001),
        },
    );
    add(
        "show_running_needs_conversion_group",
        folder_setup(
            "Quiet Signal",
            vec![("Quiet Signal 03.mkv", 100), ("Quiet Signal 04.mkv", 101)],
            Vec::new(),
        ),
        Box::new(|| {
            Catalog::default().show(
                FixtureShow::new(2001, "Quiet Signal", 2020)
                    .season(1, 2)
                    .season(2, 2),
            )
        }),
        Expected::Review {
            reason: ReviewReason::NeedsConversion,
            file_count: 2,
            candidates: Vec::new(),
            known_show: Some(2001),
        },
    );
    add(
        "show_explicit_season_beyond_last",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("Quiet Signal S01E08.mkv", 100)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 8)],
        },
    );
    add(
        "show_explicit_beyond_with_later_season_review",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("Quiet Signal S01E08.mkv", 100)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1, 2]),
        Expected::Review {
            reason: ReviewReason::NeedsConversion,
            file_count: 1,
            candidates: Vec::new(),
            known_show: Some(2001),
        },
    );
    add(
        "show_missing_season_review",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 2", vec![("Quiet Signal S02E01.mkv", 100)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Review {
            reason: ReviewReason::EpisodeUnknown,
            file_count: 1,
            candidates: Vec::new(),
            known_show: Some(2001),
        },
    );

    let date_catalog: fn() -> Catalog = || {
        Catalog::default().show(
            FixtureShow::new(2010, "Daily Bulletin", 2024).season_with_dates(
                1,
                &[Some("2024-01-02"), Some("2024-01-09"), Some("2024-01-16")],
            ),
        )
    };
    for (name, filename, expected_ep) in [
        ("show_date_exact", "Daily Bulletin 2024-01-09.mkv", 2u32),
        ("show_date_minus_one", "Daily Bulletin 2024-01-08.mkv", 2),
        ("show_date_plus_one", "Daily Bulletin 2024-01-10.mkv", 2),
    ] {
        add(
            name,
            single_movie("Daily Bulletin", filename),
            Box::new(date_catalog),
            Expected::Show {
                tmdb: 2010,
                episodes: vec![(1, expected_ep)],
            },
        );
    }
    add(
        "show_date_issue_fallback",
        single_movie("Daily Bulletin", "Daily Bulletin 2024-02-01 第2期.mkv"),
        Box::new(date_catalog),
        Expected::Show {
            tmdb: 2010,
            episodes: vec![(1, 2)],
        },
    );
    add(
        "show_date_not_found_review",
        single_movie("Daily Bulletin", "Daily Bulletin 2024-02-01.mkv"),
        Box::new(date_catalog),
        Expected::Review {
            reason: ReviewReason::EpisodeUnknown,
            file_count: 1,
            candidates: Vec::new(),
            known_show: Some(2010),
        },
    );
    add(
        "show_special_numbered",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("Quiet Signal SP01.mkv", 100)])],
        ),
        Box::new(|| {
            Catalog::default().show(
                FixtureShow::new(2020, "Quiet Signal", 2020)
                    .season(0, 2)
                    .season(1, 2),
            )
        }),
        Expected::Show {
            tmdb: 2020,
            episodes: vec![(0, 1)],
        },
    );
    add(
        "show_special_without_number_review",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("Quiet Signal OVA.mkv", 100)])],
        ),
        show_catalog(2021, "Quiet Signal", 2020, &[1]),
        Expected::Review {
            reason: ReviewReason::EpisodeUnknown,
            file_count: 1,
            candidates: Vec::new(),
            known_show: Some(2021),
        },
    );
    add(
        "show_multi_episode_range",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("Quiet Signal S01E01-E02.mkv", 100)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1), (1, 2)],
        },
    );
    add(
        "show_multi_episode_dash",
        show_seasons_setup(
            "Quiet Signal",
            vec![("Season 1", vec![("Quiet Signal S01E02-03.mkv", 100)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 2), (1, 3)],
        },
    );
    add(
        "show_two_versions_same_episode",
        show_seasons_setup(
            "Quiet Signal",
            vec![(
                "Season 1",
                vec![
                    ("Quiet Signal S01E01 1080p.mkv", 100),
                    ("Quiet Signal S01E01 2160p.mkv", 101),
                ],
            )],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1), (1, 1)],
        },
    );
    add(
        "show_chinese_numbering",
        single_movie("Quiet Signal", "Quiet Signal 第3集.mkv"),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 3)],
        },
    );
    add(
        "show_year_in_filename_title",
        single_movie("Quiet Signal", "Quiet Signal 2020 S01E02.mkv"),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 2)],
        },
    );
    add(
        "show_tvshow_nfo_id",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Offline Title"]);
            fs.set_folder(
                "Offline Title",
                vec![
                    fdir("Offline Title", "Season 1"),
                    ffile("Offline Title", "tvshow.nfo", 100, 100),
                ],
            );
            fs.set_file_bytes(
                "Offline Title/tvshow.nfo",
                nfo_bytes("<tvshow><title>Offline Title</title><tmdbid>2001</tmdbid><year>2020</year></tvshow>"),
            );
            fs.set_folder(
                "Offline Title/Season 1",
                vec![ffile(
                    "Offline Title/Season 1",
                    "Offline Title S01E01.mkv",
                    100,
                    100,
                )],
            );
        }),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1)],
        },
    );
    add(
        "show_nfo_bad_xml_fallback",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Quiet Signal"]);
            fs.set_folder(
                "Quiet Signal",
                vec![
                    fdir("Quiet Signal", "Season 1"),
                    ffile("Quiet Signal", "tvshow.nfo", 100, 100),
                ],
            );
            fs.set_file_bytes("Quiet Signal/tvshow.nfo", nfo_bytes("<tvshow><title>bad"));
            fs.set_folder(
                "Quiet Signal/Season 1",
                vec![ffile(
                    "Quiet Signal/Season 1",
                    "Quiet Signal S01E01.mkv",
                    100,
                    100,
                )],
            );
        }),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1)],
        },
    );
    add(
        "show_nfo_id_conflict_review",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Conflict Show"]);
            fs.set_folder(
                "Conflict Show",
                vec![
                    fdir("Conflict Show", "Season 1"),
                    ffile("Conflict Show", "tvshow.nfo", 100, 100),
                ],
            );
            fs.set_file_bytes(
                "Conflict Show/tvshow.nfo",
                nfo_bytes("<tvshow><title>Conflict Show</title><tmdbid>2052</tmdbid></tvshow>"),
            );
            fs.set_folder(
                "Conflict Show/Season 1",
                vec![ffile(
                    "Conflict Show/Season 1",
                    "Conflict Show S01E01 {tmdb-2051}.mkv",
                    100,
                    100,
                )],
            );
        }),
        Box::new(|| {
            Catalog::default()
                .show(FixtureShow::new(2051, "Conflict Show", 2020).season(1, 2))
                .show(FixtureShow::new(2052, "Conflict Show", 2020).season(1, 2))
        }),
        Expected::Review {
            reason: ReviewReason::Ambiguous,
            file_count: 1,
            candidates: vec![2051, 2052],
            known_show: None,
        },
    );
    add(
        "show_not_found_review",
        show_seasons_setup(
            "Missing Show",
            vec![("Season 1", vec![("Missing Show S01E01.mkv", 100)])],
        ),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Review {
            reason: ReviewReason::NotFound,
            file_count: 1,
            candidates: Vec::new(),
            known_show: None,
        },
    );
    add(
        "show_ambiguous_two_candidates",
        show_seasons_setup(
            "Twin Show",
            vec![("Season 1", vec![("Twin Show S01E01.mkv", 100)])],
        ),
        Box::new(|| {
            Catalog::default()
                .show(FixtureShow::new(2061, "Twin Show", 2020).season(1, 2))
                .show(FixtureShow::new(2062, "Twin Show", 2020).season(1, 2))
        }),
        Expected::Review {
            reason: ReviewReason::Ambiguous,
            file_count: 1,
            candidates: vec![2061, 2062],
            known_show: None,
        },
    );
    add(
        "show_season_nfo_present",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Quiet Signal"]);
            fs.set_folder(
                "Quiet Signal",
                vec![
                    fdir("Quiet Signal", "Season 1"),
                    ffile("Quiet Signal", "tvshow.nfo", 100, 100),
                ],
            );
            fs.set_file_bytes(
                "Quiet Signal/tvshow.nfo",
                nfo_bytes("<tvshow><title>Quiet Signal</title><tmdbid>2001</tmdbid><year>2020</year></tvshow>"),
            );
            fs.set_folder(
                "Quiet Signal/Season 1",
                vec![
                    ffile("Quiet Signal/Season 1", "Quiet Signal S01E01.mkv", 100, 100),
                    ffile("Quiet Signal/Season 1", "season.nfo", 100, 100),
                ],
            );
            fs.set_file_bytes(
                "Quiet Signal/Season 1/season.nfo",
                nfo_bytes(
                    "<season><title>Season One</title><seasonnumber>1</seasonnumber></season>",
                ),
            );
        }),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1)],
        },
    );
    add(
        "extra_sample_ignored",
        single_movie("Harbor Film (2020)/Sample", "Sample.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Ignored { files: 1 },
    );
    add(
        "extra_featurette_ignored",
        single_movie("Harbor Film (2020)/Featurettes", "Making Of.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Ignored { files: 1 },
    );
    add(
        "extra_trailer_ignored",
        single_movie("Harbor Film (2020)", "Trailer.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Ignored { files: 1 },
    );
    add(
        "extra_clean_opening_ignored",
        single_movie("Quiet Signal", "Quiet Signal NCOP.mkv"),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Ignored { files: 1 },
    );
    add(
        "extra_clean_ending_ignored",
        single_movie("Quiet Signal", "Quiet Signal NCED01.mkv"),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Ignored { files: 1 },
    );
    add(
        "folder_rule_movie_forces_movie",
        Box::new(|fs: &FakeFs, db: &VeloxDatabase, source: u64| {
            root_folders(fs, &["Misc"]);
            folder_with(fs, "Misc", &[("Harbor Film (2020).mkv", 100)], &[]);
            db.set_folder_in_library(source, "Misc", true, FolderKind::Movie)
                .unwrap();
        }),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "folder_rule_show_forces_show",
        Box::new(|fs: &FakeFs, db: &VeloxDatabase, source: u64| {
            root_folders(fs, &["Misc"]);
            folder_with(fs, "Misc", &[("Quiet Signal S01E01.mkv", 100)], &[]);
            db.set_folder_in_library(source, "Misc", true, FolderKind::Show)
                .unwrap();
        }),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1)],
        },
    );
    add(
        "folder_rule_movie_episode_name_becomes_movie",
        Box::new(|fs: &FakeFs, db: &VeloxDatabase, source: u64| {
            root_folders(fs, &["Misc"]);
            folder_with(fs, "Misc", &[("Thing (2020).mkv", 100)], &[]);
            db.set_folder_in_library(source, "Misc", true, FolderKind::Movie)
                .unwrap();
        }),
        movie_catalog(2071, "Thing", 2020),
        Expected::Movie {
            tmdb: 2071,
            files: 1,
        },
    );
    add(
        "movie_with_subtitle_attachment",
        folder_setup(
            "Harbor Film (2020)",
            vec![("Harbor Film (2020).mkv", 100)],
            vec![("Harbor Film (2020).srt", "subtitle")],
        ),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Movie {
            tmdb: 1001,
            files: 1,
        },
    );
    add(
        "show_with_subtitle_attachment",
        Box::new(|fs: &FakeFs, _db: &VeloxDatabase, _source: u64| {
            root_folders(fs, &["Quiet Signal"]);
            fs.set_folder("Quiet Signal", vec![fdir("Quiet Signal", "Season 1")]);
            folder_with(
                fs,
                "Quiet Signal/Season 1",
                &[("Quiet Signal S01E01.mkv", 100)],
                &[("Quiet Signal S01E01.srt", "subtitle")],
            );
        }),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1)],
        },
    );
    add(
        "show_running_number_single_file",
        single_movie("Quiet Signal", "Quiet Signal 01.mkv"),
        show_catalog(2001, "Quiet Signal", 2020, &[1]),
        Expected::Show {
            tmdb: 2001,
            episodes: vec![(1, 1)],
        },
    );
    add(
        "extra_promo_ignored",
        single_movie("Harbor Film (2020)", "Harbor Film (2020) - PV.mkv"),
        movie_catalog(1001, "Harbor Film", 2020),
        Expected::Ignored { files: 1 },
    );
    cases
}

#[tokio::test]
async fn sixty_scenario_samples_cover_expected_outcomes() {
    let cases = scenarios();
    assert!(
        cases.len() >= 60,
        "expected at least 60 scenarios, got {}",
        cases.len()
    );
    for scenario in cases {
        let db = memory_db();
        let source = create_source(&db);
        let fs = Arc::new(FakeFs::new());
        (scenario.setup)(&fs, &db, source);
        let catalog = (scenario.catalog)();
        let server = start_tmdb(catalog).await;
        let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
        pipeline.set_tmdb(Some(tmdb_client(&server)));
        let report = pipeline
            .run(
                source,
                fs.clone(),
                "",
                tokio_util::sync::CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap_or_else(|error| panic!("{}: run failed: {error}", scenario.name));
        let files = all_files(&db, source);
        match scenario.expected {
            Expected::Movie {
                tmdb,
                files: expected_count,
            } => {
                assert_eq!(files.len(), expected_count, "{}", scenario.name);
                assert_eq!(report.movies_matched, 1, "{}", scenario.name);
                for file in &files {
                    assert_eq!(file.match_state, FileMatchState::Auto, "{}", scenario.name);
                    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
                    let movie_id = link.movie_id.unwrap_or_else(|| {
                        panic!("{}: file not linked: {}", scenario.name, file.locator)
                    });
                    let movie = db.get_movie(movie_id).unwrap().unwrap();
                    assert_eq!(movie.tmdb_id, Some(tmdb), "{}", scenario.name);
                }
                assert!(groups(&db, source).is_empty(), "{}", scenario.name);
            }
            Expected::Movies { tmdb } => {
                let mut found = Vec::new();
                for file in &files {
                    assert_eq!(file.match_state, FileMatchState::Auto, "{}", scenario.name);
                    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
                    let movie_id = link.movie_id.unwrap_or_else(|| {
                        panic!("{}: file not linked: {}", scenario.name, file.locator)
                    });
                    let movie = db.get_movie(movie_id).unwrap().unwrap();
                    if let Some(id) = movie.tmdb_id {
                        if !found.contains(&id) {
                            found.push(id);
                        }
                    }
                }
                found.sort_unstable();
                let mut wanted = tmdb;
                wanted.sort_unstable();
                assert_eq!(found, wanted, "{}", scenario.name);
                assert!(groups(&db, source).is_empty(), "{}", scenario.name);
            }
            Expected::Show { tmdb, episodes } => {
                let mut pairs = Vec::new();
                for file in &files {
                    assert_eq!(
                        file.match_state,
                        FileMatchState::Auto,
                        "{} report={:?} groups={:?}",
                        scenario.name,
                        report,
                        groups(&db, source)
                    );
                    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
                    assert_eq!(
                        link.episodes.first().and_then(|ep| ep.show_tmdb_id),
                        Some(tmdb),
                        "{} {}",
                        scenario.name,
                        file.locator
                    );
                    for episode in link.episodes {
                        pairs.push((episode.season_number, episode.episode_number));
                    }
                }
                pairs.sort_unstable();
                let mut wanted = episodes;
                wanted.sort_unstable();
                assert_eq!(pairs, wanted, "{}", scenario.name);
                assert!(groups(&db, source).is_empty(), "{}", scenario.name);
            }
            Expected::Shows { episodes } => {
                let mut triples = Vec::new();
                for file in &files {
                    assert_eq!(file.match_state, FileMatchState::Auto, "{}", scenario.name);
                    let link = db.list_file_links(&[file.id]).unwrap().remove(0);
                    for episode in link.episodes {
                        triples.push((
                            episode.show_tmdb_id.unwrap_or(0),
                            episode.season_number,
                            episode.episode_number,
                        ));
                    }
                }
                triples.sort_unstable();
                let mut wanted = episodes;
                wanted.sort_unstable();
                assert_eq!(triples, wanted, "{}", scenario.name);
                assert!(groups(&db, source).is_empty(), "{}", scenario.name);
            }
            Expected::Review {
                reason,
                file_count,
                candidates,
                known_show,
            } => {
                assert_eq!(files.len(), file_count, "{}", scenario.name);
                assert!(
                    files
                        .iter()
                        .all(|file| file.match_state == FileMatchState::Pending),
                    "{}: states {:?}",
                    scenario.name,
                    files.iter().map(|f| f.match_state).collect::<Vec<_>>()
                );
                let review_groups = groups(&db, source);
                assert_eq!(review_groups.len(), 1, "{}", scenario.name);
                let group = &review_groups[0];
                assert_eq!(group.reason, reason, "{}", scenario.name);
                assert_eq!(group.file_ids.len(), file_count, "{}", scenario.name);
                assert_eq!(group.known_show_tmdb_id, known_show, "{}", scenario.name);
                let ids: Vec<u64> = group.candidates.iter().map(|c| c.tmdb_id).collect();
                for wanted_id in candidates {
                    assert!(
                        ids.contains(&wanted_id),
                        "{}: missing candidate {wanted_id}, got {ids:?}",
                        scenario.name
                    );
                }
            }
            Expected::Ignored {
                files: expected_count,
            } => {
                assert_eq!(files.len(), expected_count, "{}", scenario.name);
                assert!(
                    files
                        .iter()
                        .all(|file| file.match_state == FileMatchState::Ignored),
                    "{}: states {:?} groups {:?}",
                    scenario.name,
                    files.iter().map(|f| f.match_state).collect::<Vec<_>>(),
                    groups(&db, source)
                );
                assert!(groups(&db, source).is_empty(), "{}", scenario.name);
                assert_eq!(
                    report.files_ignored, expected_count as u64,
                    "{}",
                    scenario.name
                );
            }
        }
    }
}
