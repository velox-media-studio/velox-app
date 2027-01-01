use crate::common;

use common::*;
use std::sync::Arc;
use velox_library::LibraryPipeline;
use velox_library::TmdbStatus;
use velox_model::library::{FileMatchState, MatchOrigin, ReviewReason, ShowFile, ShowScrape};
use velox_storage::VeloxDatabase;
use velox_test_support::{FakeFs, Request, Response, TestServer};

/// One show folder of files against a fake metadata server.
struct Library {
    db: Arc<VeloxDatabase>,
    source: u64,
    fs: Arc<FakeFs>,
    pipeline: Arc<LibraryPipeline>,
    /// Kept alive for the length of the test.
    _server: TestServer,
}

async fn library(catalog: Catalog, folders: &[(&str, &[String])]) -> Library {
    let server = start_tmdb(catalog).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    set_folders(&fs, folders);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;
    Library {
        db,
        source,
        fs,
        pipeline,
        _server: server,
    }
}

/// Lays out `Root` or `Root/Season` folders with their files.
fn set_folders(fs: &FakeFs, folders: &[(&str, &[String])]) {
    let mut roots: Vec<&str> = folders
        .iter()
        .map(|(folder, _)| folder.split('/').next().unwrap_or(folder))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    root_folders(fs, &roots);
    for root in roots {
        let mut seasons = Vec::new();
        for (folder, files) in folders {
            if folder.split('/').next() != Some(root) {
                continue;
            }
            let sized: Vec<(&str, u64)> = files
                .iter()
                .enumerate()
                .map(|(index, name)| (name.as_str(), 100 + index as u64))
                .collect();
            match folder.split_once('/') {
                Some((_, season)) => {
                    add_movie_folder(fs, folder, &sized);
                    seasons.push(velox_test_support::fdir(root, season));
                }
                None => add_movie_folder(fs, folder, &sized),
            }
        }
        if !seasons.is_empty() {
            fs.set_folder(root, seasons);
        }
    }
}

impl Library {
    async fn rescan(&self) {
        run_pipeline(&self.db, &self.pipeline, &self.fs, self.source).await;
    }

    /// `S02E03` for a linked file, `-` for a pending one.
    fn linked(&self, locator: &str) -> String {
        let file = file_by_locator(&self.db, self.source, locator);
        let links = self.db.list_file_links(&[file.id]).unwrap();
        let mut episodes: Vec<String> = links
            .iter()
            .flat_map(|link| link.episodes.iter())
            .map(|ep| format!("S{:02}E{:02}", ep.season_number, ep.episode_number))
            .collect();
        episodes.sort();
        if episodes.is_empty() {
            "-".into()
        } else {
            episodes.join("+")
        }
    }

    /// Reason and file count of every review group.
    fn reviews(&self) -> Vec<(ReviewReason, usize)> {
        groups(&self.db, self.source)
            .iter()
            .map(|group| (group.reason, group.file_ids.len()))
            .collect()
    }

    fn summary(&self) -> String {
        state_summary(&self.db, self.source)
    }
}

fn names(prefix: &str, numbers: impl IntoIterator<Item = u32>) -> Vec<String> {
    numbers
        .into_iter()
        .map(|number| format!("{prefix}{number:02}.mkv"))
        .collect()
}

fn one_show(show: FixtureShow) -> Catalog {
    Catalog::default().show(show)
}

/// Two seasons of 12 and 13 episodes.
fn quay() -> FixtureShow {
    FixtureShow::new(501, "Lantern Quay", 2020)
        .season(1, 12)
        .season(2, 13)
}

const ROOT: &str = "Lantern Quay";

fn path(name: &str) -> String {
    format!("{ROOT}/{name}")
}

async fn running(show: FixtureShow, numbers: Vec<u32>) -> Library {
    library(
        one_show(show),
        &[(ROOT, &names("Lantern Quay - ", numbers))],
    )
    .await
}

fn run_path(number: u32) -> String {
    path(&format!("Lantern Quay - {number:02}.mkv"))
}

// Rule 1: every file gets its own result.

#[tokio::test]
async fn matched_files_are_linked_and_the_rest_wait() {
    let files = names("Lantern.Quay.S01E", [1, 2, 3, 19]);
    let lib = library(one_show(quay()), &[(ROOT, &files)]).await;
    for number in 1..=3 {
        assert_eq!(
            lib.linked(&path(&format!("Lantern.Quay.S01E{number:02}.mkv"))),
            format!("S01E{number:02}")
        );
    }
    assert_eq!(lib.linked(&path("Lantern.Quay.S01E19.mkv")), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 1)]);
}

#[tokio::test]
async fn both_reasons_are_reported_as_needing_conversion() {
    let files = names("Lantern.Quay.S01E", [1, 19])
        .into_iter()
        .chain(names("Lantern.Quay.S02E", [30]))
        .collect::<Vec<_>>();
    let lib = library(one_show(quay()), &[(ROOT, &files)]).await;
    assert_eq!(lib.linked(&path("Lantern.Quay.S01E01.mkv")), "S01E01");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 2)]);
}

// Rule 2: running numbers.

#[tokio::test]
async fn running_numbers_reaching_a_season_boundary_convert() {
    let lib = running(quay(), (13..=25).collect()).await;
    assert_eq!(lib.linked(&run_path(13)), "S02E01");
    assert_eq!(lib.linked(&run_path(25)), "S02E13");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn running_numbers_with_gaps_and_an_airing_season_convert() {
    // 13..=20 of an unfinished second season, one missing.
    let lib = running(quay(), vec![13, 14, 15, 17, 18, 19, 20]).await;
    assert_eq!(lib.linked(&run_path(17)), "S02E05");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn running_numbers_shifted_by_a_recap_are_not_converted() {
    // Starts one past the boundary, as when a recap took a number.
    let lib = running(quay(), (14..=25).collect()).await;
    assert_eq!(lib.linked(&run_path(14)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 12)]);
}

#[tokio::test]
async fn a_first_season_links_even_when_later_numbers_do_not_convert() {
    // Far fewer than 80% of the numbers between 1 and 20 are present.
    let lib = running(quay(), vec![1, 2, 3, 20]).await;
    assert_eq!(lib.linked(&run_path(3)), "S01E03");
    assert_eq!(lib.linked(&run_path(20)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 1)]);
}

#[tokio::test]
async fn a_number_far_past_the_end_does_not_hold_back_the_others() {
    let numbers = (1..=25).chain([99]).collect();
    let lib = running(quay(), numbers).await;
    assert_eq!(lib.linked(&run_path(25)), "S02E13");
    assert_eq!(lib.linked(&run_path(99)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::EpisodeUnknown, 1)]);
}

// Rule 3: a written season whose numbers run past it.

fn season_file(season: u32, number: u32) -> String {
    path(&format!("Lantern.Quay.S{season:02}E{number:02}.mkv"))
}

#[tokio::test]
async fn numbers_carried_on_from_the_previous_season_convert() {
    let files = names("Lantern.Quay.S02E", 13..=25);
    let lib = library(one_show(quay()), &[(ROOT, &files)]).await;
    assert_eq!(lib.linked(&season_file(2, 13)), "S02E01");
    assert_eq!(lib.linked(&season_file(2, 25)), "S02E13");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn a_season_with_some_numbers_of_its_own_is_not_shifted() {
    let files = names("Lantern.Quay.S02E", [1, 2, 20]);
    let lib = library(one_show(quay()), &[(ROOT, &files)]).await;
    assert_eq!(lib.linked(&season_file(2, 2)), "S02E02");
    assert_eq!(lib.linked(&season_file(2, 20)), "-");
}

#[tokio::test]
async fn the_last_season_may_run_a_little_past_the_listing() {
    let files = names("Lantern.Quay.S02E", [1, 2, 15]);
    let lib = library(one_show(quay()), &[(ROOT, &files)]).await;
    // Accepted as written; the listing does not have the episode yet.
    assert_eq!(lib.linked(&season_file(2, 15)), "S02E15");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn file_seasons_that_fill_one_long_season_convert() {
    let show = FixtureShow::new(501, "Lantern Quay", 2020).season(1, 24);
    let first = names("Lantern.Quay.S01E", 1..=12);
    let second = names("Lantern.Quay.S02E", 1..=12);
    let lib = library(
        one_show(show),
        &[
            ("Lantern Quay/Season 1", &first),
            ("Lantern Quay/Season 2", &second),
        ],
    )
    .await;
    assert_eq!(
        lib.linked("Lantern Quay/Season 2/Lantern.Quay.S02E01.mkv"),
        "S01E13"
    );
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn file_seasons_that_leave_the_listing_unfilled_wait() {
    let show = FixtureShow::new(501, "Lantern Quay", 2020).season(1, 24);
    let first = names("Lantern.Quay.S01E", 1..=12);
    let second = names("Lantern.Quay.S02E", 1..=6);
    let lib = library(
        one_show(show),
        &[
            ("Lantern Quay/Season 1", &first),
            ("Lantern Quay/Season 2", &second),
        ],
    )
    .await;
    assert_eq!(
        lib.linked("Lantern Quay/Season 1/Lantern.Quay.S01E01.mkv"),
        "S01E01"
    );
    assert_eq!(
        lib.linked("Lantern Quay/Season 2/Lantern.Quay.S02E01.mkv"),
        "-"
    );
    assert_eq!(lib.reviews(), vec![(ReviewReason::EpisodeUnknown, 6)]);
}

// Rule 4: season and two-digit episode written as one number.

#[tokio::test]
async fn three_digit_numbers_naming_season_and_episode_convert() {
    let lib = running(quay(), vec![101, 102, 201, 202]).await;
    assert_eq!(lib.linked(&run_path(102)), "S01E02");
    assert_eq!(lib.linked(&run_path(201)), "S02E01");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn three_digit_numbers_with_two_readings_wait() {
    let show = FixtureShow::new(501, "Lantern Quay", 2020)
        .season(1, 50)
        .season(2, 50)
        .season(3, 30);
    // 101..=130 is both the third season counted on from the others and
    // season 1 episodes 1..=30.
    let lib = running(show, (101..=130).collect()).await;
    assert_eq!(lib.linked(&run_path(101)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 30)]);
}

#[tokio::test]
async fn long_running_three_digit_numbers_stay_running() {
    let show = FixtureShow::new(501, "Lantern Quay", 2020)
        .season(1, 100)
        .season(2, 30);
    let lib = running(show, (1..=130).collect()).await;
    assert_eq!(lib.linked(&path("Lantern Quay - 101.mkv")), "S02E01");
    assert!(lib.reviews().is_empty());
}

/// Seasons of 24 episodes each.
fn seasons_of_24(seasons: u32) -> FixtureShow {
    (1..=seasons).fold(
        FixtureShow::new(501, "Lantern Quay", 2020),
        |show, season| show.season(season, 24),
    )
}

#[tokio::test]
async fn a_lone_three_digit_number_is_not_read_as_season_and_episode() {
    let lib = running(seasons_of_24(6), vec![101]).await;
    assert_eq!(lib.linked(&run_path(101)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 1)]);
}

#[tokio::test]
async fn a_small_part_of_a_season_in_three_digits_waits() {
    let lib = running(seasons_of_24(6), (101..=110).collect()).await;
    assert_eq!(lib.linked(&run_path(101)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::NeedsConversion, 10)]);
}

#[tokio::test]
async fn a_whole_season_in_three_digits_converts() {
    let lib = running(seasons_of_24(6), (101..=124).collect()).await;
    assert_eq!(lib.linked(&run_path(101)), "S01E01");
    assert_eq!(lib.linked(&run_path(124)), "S01E24");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn the_opening_of_a_later_season_converts() {
    let lib = running(seasons_of_24(6), (97..=105).collect()).await;
    assert_eq!(lib.linked(&run_path(97)), "S05E01");
    assert_eq!(lib.linked(&run_path(105)), "S05E09");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn later_three_digit_files_follow_the_linked_ones() {
    // Nine seasons, so that 201 could also be a continuous count.
    let lib = running(seasons_of_24(9), (101..=124).collect()).await;
    add_running(&lib, (101..=124).chain([201])).await;
    assert_eq!(lib.linked(&run_path(201)), "S02E01");
}

// Links corrected by hand.

/// Links a file to one episode as the user would.
fn link_by_hand(lib: &Library, locator: &str, season: u32, episode: u32) {
    let file = file_by_locator(&lib.db, lib.source, locator);
    lib.db
        .write_show_match(
            &[ShowFile {
                file_id: file.id,
                season_number: season,
                episode_numbers: vec![episode],
            }],
            &quay_scrape(),
            MatchOrigin::Manual,
        )
        .unwrap();
}

async fn add_running(lib: &Library, numbers: impl IntoIterator<Item = u32>) {
    set_folders(&lib.fs, &[(ROOT, &names("Lantern Quay - ", numbers))]);
    lib.rescan().await;
}

fn one_long_season() -> FixtureShow {
    FixtureShow::new(501, "Lantern Quay", 2020).season(1, 30)
}

#[tokio::test]
async fn one_corrected_link_does_not_stop_new_episodes() {
    let lib = running(one_long_season(), (1..=23).collect()).await;
    link_by_hand(&lib, &run_path(5), 1, 28);
    add_running(&lib, 1..=24).await;
    assert_eq!(lib.linked(&run_path(24)), "S01E24");
    assert_eq!(lib.linked(&run_path(5)), "S01E28");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn links_split_between_two_numberings_ask() {
    let lib = running(one_long_season(), (1..=4).collect()).await;
    link_by_hand(&lib, &run_path(3), 1, 13);
    link_by_hand(&lib, &run_path(4), 1, 14);
    add_running(&lib, 1..=5).await;
    assert_eq!(lib.linked(&run_path(5)), "-");
    assert_eq!(lib.linked(&run_path(3)), "S01E13");
    assert_eq!(lib.reviews(), vec![(ReviewReason::EpisodeUnknown, 1)]);
}

#[tokio::test]
async fn a_conversion_made_by_hand_survives_one_exception() {
    let show = FixtureShow::new(501, "Lantern Quay", 2020)
        .season(1, 12)
        .season(2, 30);
    // Starts one past the boundary, so only a person can convert it.
    let lib = running(show, (14..=23).collect()).await;
    for number in 14..=23 {
        link_by_hand(&lib, &run_path(number), 2, number - 13);
    }
    link_by_hand(&lib, &run_path(18), 2, 25);
    add_running(&lib, 14..=24).await;
    assert_eq!(lib.linked(&run_path(24)), "S02E11");
    assert_eq!(lib.linked(&run_path(18)), "S02E25");
}

#[tokio::test]
async fn one_corrected_link_keeps_the_season_from_the_title() {
    let files = names("Lantern Quay 2 - ", 1..=5);
    let lib = library(one_show(quay()), &[("Lantern Quay 2", &files)]).await;
    let locator = |number: u32| format!("Lantern Quay 2/Lantern Quay 2 - {number:02}.mkv");
    link_by_hand(&lib, &locator(2), 2, 12);
    let files = names("Lantern Quay 2 - ", 1..=6);
    set_folders(&lib.fs, &[("Lantern Quay 2", &files)]);
    lib.rescan().await;
    assert_eq!(lib.linked(&locator(6)), "S02E06");
    assert_eq!(lib.linked(&locator(2)), "S02E12");
}

// Rule 5: a trailing number in the title that is the season.

#[tokio::test]
async fn a_number_after_the_title_is_taken_as_the_season() {
    let files = names("Lantern Quay 2 - ", 1..=3);
    let lib = library(one_show(quay()), &[("Lantern Quay 2", &files)]).await;
    assert_eq!(
        lib.linked("Lantern Quay 2/Lantern Quay 2 - 03.mkv"),
        "S02E03"
    );
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn a_title_that_really_carries_the_number_keeps_it() {
    let catalog = one_show(quay()).show(FixtureShow::new(502, "Lantern Quay 2", 2022).season(1, 6));
    let files = names("Lantern Quay 2 - ", 1..=3);
    let lib = library(catalog, &[("Lantern Quay 2", &files)]).await;
    assert_eq!(
        lib.linked("Lantern Quay 2/Lantern Quay 2 - 03.mkv"),
        "S01E03"
    );
}

#[tokio::test]
async fn a_season_the_show_lacks_is_not_assumed() {
    let files = names("Lantern Quay 5 - ", 1..=3);
    let lib = library(one_show(quay()), &[("Lantern Quay 5", &files)]).await;
    assert_eq!(lib.linked("Lantern Quay 5/Lantern Quay 5 - 03.mkv"), "-");
}

#[tokio::test]
async fn a_movie_keeps_its_number() {
    let catalog = one_show(quay()).movie(FixtureMovie::new(9, "Lantern Quay", 2019));
    let files = vec!["Lantern Quay 2.mkv".to_string()];
    let lib = library(catalog, &[("Lantern Quay 2", &files)]).await;
    assert_eq!(lib.linked("Lantern Quay 2/Lantern Quay 2.mkv"), "-");
    let file = file_by_locator(&lib.db, lib.source, "Lantern Quay 2/Lantern Quay 2.mkv");
    assert_ne!(file.match_state, FileMatchState::Auto);
}

// Rule 6: cached show data that is missing something.

/// Scans against `before`, then again with new files against `after`.
async fn scan_twice(
    before: Catalog,
    after: Catalog,
    first: &[u32],
    then: &[u32],
) -> (Library, TestServer) {
    let prefix = "Lantern.Quay.S02E";
    let lib = library(before, &[(ROOT, &names(prefix, first.iter().copied()))]).await;
    let server = start_tmdb(after).await;
    lib.pipeline.set_tmdb(Some(tmdb_client(&server)));
    let all = first.iter().chain(then).copied();
    set_folders(&lib.fs, &[(ROOT, &names(prefix, all))]);
    lib.rescan().await;
    (lib, server)
}

fn show_requests(server: &TestServer) -> usize {
    request_targets(server)
        .iter()
        .filter(|target| target.starts_with("/3/tv/501?") || target.as_str() == "/3/tv/501")
        .count()
}

#[tokio::test]
async fn a_new_episode_missing_from_cached_data_is_fetched() {
    let airing = one_show(
        FixtureShow::new(501, "Lantern Quay", 2020)
            .season(1, 12)
            .season(2, 2),
    );
    let aired = one_show(quay());
    let (lib, server) = scan_twice(airing, aired, &[1, 2], &[3, 6, 7, 8]).await;
    assert_eq!(lib.linked(&season_file(2, 8)), "S02E08");
    assert!(lib.reviews().is_empty());
    assert_eq!(show_requests(&server), 1);
}

#[tokio::test]
async fn an_episode_that_still_does_not_exist_is_asked_about_once() {
    let listing = one_show(quay());
    let (lib, server) = scan_twice(listing.clone(), listing, &[1], &[40]).await;
    assert_eq!(lib.linked(&season_file(2, 40)), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::EpisodeUnknown, 1)]);
    assert!(show_requests(&server) <= 1);
}

#[tokio::test]
async fn failed_refetches_do_not_take_the_server_offline() {
    let titles = [
        "Amber Thimble",
        "Birch Lantern",
        "Cedar Quill",
        "Delta Satchel",
        "Ember Ledger",
        "Frost Bobbin",
    ];
    let catalog = titles
        .iter()
        .zip(700..)
        .fold(Catalog::default(), |catalog, (title, id)| {
            catalog.show(FixtureShow::new(id, title, 2020).season(1, 2))
        })
        .show(FixtureShow::new(800, "Tardy Kettle", 2021).season(1, 2));
    let files =
        |title: &str, numbers: &[u32]| names(&format!("{title} S01E"), numbers.iter().copied());
    let first: Vec<Vec<String>> = titles.iter().map(|title| files(title, &[1])).collect();
    let folders: Vec<(&str, &[String])> = titles
        .iter()
        .copied()
        .zip(first.iter().map(Vec::as_slice))
        .collect();
    let lib = library(catalog.clone(), &folders).await;

    let handler = catalog_handler(catalog);
    let failing = velox_test_support::start_server(move |request: Request| {
        if request.path().starts_with("/3/tv/7") {
            Response::json(500, serde_json::json!({}))
        } else {
            handler(request)
        }
    })
    .await;
    lib.pipeline.set_tmdb(Some(tmdb_client(&failing)));
    let second: Vec<Vec<String>> = titles.iter().map(|title| files(title, &[1, 9])).collect();
    let late = files("Tardy Kettle", &[1]);
    let mut folders: Vec<(&str, &[String])> = titles
        .iter()
        .copied()
        .zip(second.iter().map(Vec::as_slice))
        .collect();
    folders.push(("Tardy Kettle", &late));
    set_folders(&lib.fs, &folders);
    let report = run_pipeline(&lib.db, &lib.pipeline, &lib.fs, lib.source).await;
    assert_eq!(report.tmdb_status, TmdbStatus::Ok);
    assert_eq!(lib.linked("Tardy Kettle/Tardy Kettle S01E01.mkv"), "S01E01");
}

// Rule 7: a month and day without a year.

fn variety() -> FixtureShow {
    FixtureShow::new(601, "Supper Relay", 2023)
        .season_with_dates(1, &[Some("2023-03-15"), Some("2023-03-22")])
        .season_with_dates(2, &[Some("2024-03-15"), Some("2024-03-29")])
}

#[tokio::test]
async fn a_month_and_day_links_the_only_episode_aired_then() {
    let files = vec!["0322期.mp4".to_string(), "0329期.mp4".to_string()];
    let lib = library(one_show(variety()), &[("Supper Relay", &files)]).await;
    assert_eq!(lib.linked("Supper Relay/0322期.mp4"), "S01E02");
    assert_eq!(lib.linked("Supper Relay/0329期.mp4"), "S02E02");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn a_month_and_day_aired_in_two_years_waits() {
    let files = vec!["0315期.mp4".to_string(), "0401期.mp4".to_string()];
    let lib = library(one_show(variety()), &[("Supper Relay", &files)]).await;
    assert_eq!(lib.linked("Supper Relay/0315期.mp4"), "-");
    assert_eq!(lib.linked("Supper Relay/0401期.mp4"), "-");
    assert_eq!(lib.reviews(), vec![(ReviewReason::EpisodeUnknown, 2)]);
}

#[tokio::test]
async fn a_season_folder_settles_the_year() {
    let files = vec!["0315期.mp4".to_string()];
    let lib = library(one_show(variety()), &[("Supper Relay/Season 2", &files)]).await;
    assert_eq!(lib.linked("Supper Relay/Season 2/0315期.mp4"), "S02E01");
}

#[tokio::test]
async fn a_dated_neighbour_settles_the_year() {
    let files = vec![
        "0315期.mp4".to_string(),
        "Supper Relay 2024-03-29.mp4".to_string(),
    ];
    let lib = library(one_show(variety()), &[("Supper Relay", &files)]).await;
    assert_eq!(lib.linked("Supper Relay/0315期.mp4"), "S02E01");
}

// Conversions people made stay, and results do not depend on history.

fn quay_scrape() -> ShowScrape {
    ShowScrape {
        title: "Lantern Quay".into(),
        original_title: None,
        sort_title: None,
        year: Some(2020),
        overview: None,
        rating: None,
        genres: Vec::new(),
        tmdb_id: Some(501),
        imdb_id: None,
        people: Vec::new(),
        images: Vec::new(),
    }
}

#[tokio::test]
async fn a_manual_conversion_is_kept_and_followed() {
    // Starting at 14 needs a person: here 14 is season 2 episode 1.
    let lib = running(quay(), vec![14, 15]).await;
    let file = file_by_locator(&lib.db, lib.source, &run_path(14));
    lib.db
        .write_show_match(
            &[ShowFile {
                file_id: file.id,
                season_number: 2,
                episode_numbers: vec![1],
            }],
            &quay_scrape(),
            MatchOrigin::Manual,
        )
        .unwrap();
    set_folders(&lib.fs, &[(ROOT, &names("Lantern Quay - ", [14, 15, 16]))]);
    lib.rescan().await;
    assert_eq!(lib.linked(&run_path(14)), "S02E01");
    assert_eq!(lib.linked(&run_path(15)), "S02E02");
    assert_eq!(lib.linked(&run_path(16)), "S02E03");
    let after = file_by_locator(&lib.db, lib.source, &run_path(14));
    assert_eq!(after.match_state, FileMatchState::Manual);
}

#[tokio::test]
async fn rescans_and_new_files_leave_links_alone() {
    let lib = running(quay(), (13..=20).collect()).await;
    let first = lib.summary();
    lib.rescan().await;
    assert_eq!(lib.summary(), first);
    set_folders(&lib.fs, &[(ROOT, &names("Lantern Quay - ", 13..=21))]);
    lib.rescan().await;
    assert_eq!(lib.linked(&run_path(13)), "S02E01");
    assert_eq!(lib.linked(&run_path(21)), "S02E09");
    assert!(lib.reviews().is_empty());
}

#[tokio::test]
async fn files_added_one_by_one_match_the_converted_ones() {
    // The first season is linked as written; later files continue the count.
    let lib = running(quay(), (1..=12).collect()).await;
    set_folders(&lib.fs, &[(ROOT, &names("Lantern Quay - ", 1..=14))]);
    lib.rescan().await;
    assert_eq!(lib.linked(&run_path(12)), "S01E12");
    assert_eq!(lib.linked(&run_path(14)), "S02E02");
}

#[tokio::test]
async fn a_new_file_cannot_reinterpret_an_existing_link() {
    let first = names("Lantern.Quay.S02E", [13]);
    let lib = library(one_show(quay()), &[(ROOT, &first)]).await;
    assert_eq!(lib.linked(&season_file(2, 13)), "S02E13");
    // Together 13 and 14 would look like numbers carried on from season 1.
    set_folders(&lib.fs, &[(ROOT, &names("Lantern.Quay.S02E", [13, 14]))]);
    lib.rescan().await;
    assert_eq!(lib.linked(&season_file(2, 13)), "S02E13");
    assert_ne!(lib.linked(&season_file(2, 14)), "S02E02");
}

#[tokio::test]
async fn offline_first_gives_the_same_result() {
    let files = names("Lantern Quay - ", (1..=25).chain([99]));
    let online = library(one_show(quay()), &[(ROOT, &files)]).await;

    let server = start_tmdb(one_show(quay())).await;
    let db = memory_db();
    let source = create_source(&db);
    let fs = Arc::new(FakeFs::new());
    set_folders(&fs, &[(ROOT, &files)]);
    let pipeline = LibraryPipeline::new(Arc::clone(&db), pipeline_options());
    run_pipeline(&db, &pipeline, &fs, source).await;
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    run_pipeline(&db, &pipeline, &fs, source).await;

    let later = Library {
        db,
        source,
        fs,
        pipeline,
        _server: server,
    };
    for number in (1..=25).chain([99]) {
        assert_eq!(
            later.linked(&run_path(number)),
            online.linked(&run_path(number)),
            "{number}"
        );
    }
    assert_eq!(later.reviews(), online.reviews());
}
