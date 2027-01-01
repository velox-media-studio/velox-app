//! A library built from file and folder names, with no metadata client. Every
//! title, group and site name here is made up.

use crate::common;

use common::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;
use velox_library::{LibraryOptions, LibraryPipeline, RunReport, TmdbStatus};
use velox_model::library::{FileMatchState, MediaRef, ReviewReason, SourceInput, SourceKind};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, ffile_etag, FakeFs};

#[derive(Debug, Clone, Copy)]
enum Want {
    Movie(&'static str, Option<u16>),
    Episode(&'static str, Option<u16>, u32, &'static [u32]),
    /// Left to be confirmed: not in the library.
    Out,
    /// A trailer, sample or other extra.
    Extra,
}

use Want::{Episode, Extra, Movie, Out};

#[rustfmt::skip]
const NAMES: &[(&str, Want)] = &[
    // Films in one folder, with and without years.
    ("Movies/Amber.Lighthouse.2019.1080p.BluRay.x264-NullCrew.mkv", Movie("Amber Lighthouse", Some(2019))),
    ("Movies/Paper Comet (2021) [2160p HDR10].mkv", Movie("Paper Comet", Some(2021))),
    ("Movies/Quiet_Harbor_Nine_2017_720p_WEB-DL.mp4", Movie("Quiet Harbor Nine", Some(2017))),
    ("Movies/The.Glass.Orchard.mkv", Movie("The Glass Orchard", None)),
    ("Movies/Velvet Antenna.avi", Movie("Velvet Antenna", None)),
    ("Movies/雾灯小馆.2020.mkv", Movie("雾灯小馆", Some(2020))),
    ("Movies/纸鸢之城.Kite.City.2018.BD1080p.中英字幕.mkv", Movie("纸鸢之城", Some(2018))),
    ("Movies/[NullSub] Starling Parade (2016) [BDRip 1080p].mkv", Movie("Starling Parade", Some(2016))),
    ("Movies/Copper Moth 1999 REMASTERED 1080p.mkv", Movie("Copper Moth", Some(1999))),
    ("Movies/Saffron.Bridge.2013.Directors.Cut.mkv", Movie("Saffron Bridge", Some(2013))),
    ("Movies/Granite Choir 2001 UNRATED.mkv", Movie("Granite Choir", Some(2001))),
    ("Movies/Feather & Flint (2018).mkv", Movie("Feather & Flint", Some(2018))),
    ("Movies/Ocean's Ledger 2016.mkv", Movie("Ocean's Ledger", Some(2016))),
    ("Movies/7 Paper Boats (2019).mkv", Movie("7 Paper Boats", Some(2019))),
    ("Movies/Meridian 9 (2016).mkv", Movie("Meridian 9", Some(2016))),
    ("Movies/2046 (2004).mkv", Movie("2046", Some(2004))),
    ("Movies/寒山夜雨.HD1080p.国语中字.mp4", Movie("寒山夜雨", None)),
    ("Movies/【高清】春分前后.2017.mp4", Movie("春分前后", Some(2017))),
    ("Movies/Nettle.and.Smoke.2022.2160p.WEB-DL.DDP5.1.DV.HDR.H.265-NullCrew.mkv", Movie("Nettle and Smoke", Some(2022))),
    // One name, two years.
    ("Movies/Night Ferry (1988).mkv", Movie("Night Ferry", Some(1988))),
    ("Movies/Night Ferry (2022).mkv", Movie("Night Ferry", Some(2022))),
    // Two versions of one film, and one film in two parts.
    ("Movies/Salt Meridian 2020 1080p.mkv", Movie("Salt Meridian", Some(2020))),
    ("Movies/Salt Meridian 2020 2160p.mkv", Movie("Salt Meridian", Some(2020))),
    ("Movies/Long Winter Letters (2005) CD1.avi", Movie("Long Winter Letters", Some(2005))),
    ("Movies/Long Winter Letters (2005) CD2.avi", Movie("Long Winter Letters", Some(2005))),
    // A folder for each film, with extras.
    ("Films/Marble Tide (2015)/Marble.Tide.2015.1080p.mkv", Movie("Marble Tide", Some(2015))),
    ("Films/Marble Tide (2015)/Marble.Tide.2015.Trailer.mkv", Extra),
    ("Films/Marble Tide (2015)/Featurettes/Making the Tide.mkv", Extra),
    ("Films/Iron Sparrow (2012)/Iron Sparrow.mkv", Movie("Iron Sparrow", Some(2012))),
    ("Films/月台旧事 (2009)/月台旧事.mkv", Movie("月台旧事", Some(2009))),
    ("Films/Dune Choir (2019)/Dune Choir (2019) - 1080p.mkv", Movie("Dune Choir", Some(2019))),
    ("Films/Dune Choir (2019)/Dune Choir (2019) - 2160p.mkv", Movie("Dune Choir", Some(2019))),
    ("Films/Dune Choir (2019)/sample.mkv", Extra),
    ("Films/Dune Choir (2019)/Behind The Scenes/Desert Voices.mkv", Extra),
    // Names that say nothing, in a film's own folder.
    ("Films/Hollow Lantern (2011)/00012.m2ts", Movie("Hollow Lantern", Some(2011))),
    ("Films/Cinder Valley (2003)/VTS_01_1.VOB", Movie("Cinder Valley", Some(2003))),
    ("Films/Cinder Valley (2003)/VTS_01_2.VOB", Movie("Cinder Valley", Some(2003))),
    ("Films/Slow Orbit/movie.mkv", Movie("Slow Orbit", None)),
    ("Films/Vermilion Post (2010)/1080p.mkv", Movie("Vermilion Post", Some(2010))),
    // A Blu-ray folder. DVD `VIDEO_TS` folders are not listed by the scanner.
    ("Films/Coral Engine (2014)/BDMV/STREAM/00001.m2ts", Movie("Coral Engine", Some(2014))),
    // Shows with a folder for each season.
    ("TV/Harbor Watch/Season 1/Harbor.Watch.S01E01.1080p.WEB.h264-NullCrew.mkv", Episode("Harbor Watch", None, 1, &[1])),
    ("TV/Harbor Watch/Season 1/Harbor.Watch.S01E02.1080p.WEB.h264-NullCrew.mkv", Episode("Harbor Watch", None, 1, &[2])),
    ("TV/Harbor Watch/Season 2/Harbor Watch - S02E01 - Low Water.mkv", Episode("Harbor Watch", None, 2, &[1])),
    ("TV/Harbor Watch/Specials/Harbor Watch - S00E01.mkv", Episode("Harbor Watch", None, 0, &[1])),
    ("TV/青石巷/第一季/01.mp4", Episode("青石巷", None, 1, &[1])),
    ("TV/青石巷/第一季/02.mp4", Episode("青石巷", None, 1, &[2])),
    ("TV/青石巷/第二季/01.mp4", Episode("青石巷", None, 2, &[1])),
    ("TV/Lantern Street (2019)/S01/E01.mkv", Episode("Lantern Street", Some(2019), 1, &[1])),
    ("TV/Lantern Street (2019)/S01/E02.mkv", Episode("Lantern Street", Some(2019), 1, &[2])),
    ("TV/Orchid Protocol/Orchid.Protocol.1x01.mkv", Episode("Orchid Protocol", None, 1, &[1])),
    ("TV/Orchid Protocol/Orchid.Protocol.1x02.mkv", Episode("Orchid Protocol", None, 1, &[2])),
    ("TV/Blue Kettle/Season 3/Blue Kettle - 05.mkv", Episode("Blue Kettle", None, 3, &[5])),
    ("TV/Marrow Bay S2/Marrow.Bay.E01.mkv", Episode("Marrow Bay", None, 2, &[1])),
    // Episodes piled in one folder.
    ("Downloads/Rook and Wren S01E01 720p.mkv", Episode("Rook and Wren", None, 1, &[1])),
    ("Downloads/Rook and Wren S01E02 720p.mkv", Episode("Rook and Wren", None, 1, &[2])),
    ("Downloads/Rook.and.Wren.S02E01.mkv", Episode("Rook and Wren", None, 2, &[1])),
    // Two episodes in one file.
    ("TV/Pale Signal/Season 1/Pale.Signal.S01E01E02.mkv", Episode("Pale Signal", None, 1, &[1, 2])),
    ("TV/Pale Signal/Season 1/Pale.Signal.S01E03-E04.mkv", Episode("Pale Signal", None, 1, &[3, 4])),
    // Running numbers with no season go in the first one.
    ("TV/Tidewater/Tidewater 01.mkv", Episode("Tidewater", None, 1, &[1])),
    ("TV/Tidewater/Tidewater 02.mkv", Episode("Tidewater", None, 1, &[2])),
    ("TV/Tidewater/Tidewater 03.mkv", Episode("Tidewater", None, 1, &[3])),
    ("剧集/长街灯火/长街灯火 第01集.mp4", Episode("长街灯火", None, 1, &[1])),
    ("剧集/长街灯火/长街灯火 第02集.mp4", Episode("长街灯火", None, 1, &[2])),
    ("剧集/长街灯火 第二季/长街灯火 S02E01.mp4", Episode("长街灯火", None, 2, &[1])),
    ("Anime/[NullSub] Hoshizora Atelier [1080p]/[NullSub] Hoshizora Atelier - 01 [1080p].mkv", Episode("Hoshizora Atelier", None, 1, &[1])),
    ("Anime/[NullSub] Hoshizora Atelier [1080p]/[NullSub] Hoshizora Atelier - 02 [1080p].mkv", Episode("Hoshizora Atelier", None, 1, &[2])),
    ("Anime/[NullSub] Hoshizora Atelier [1080p]/SP/[NullSub] Hoshizora Atelier SP01 [1080p].mkv", Episode("Hoshizora Atelier", None, 0, &[1])),
    ("Anime/[NullSub] Hoshizora Atelier [1080p]/Extras/[NullSub] Hoshizora Atelier NCOP [1080p].mkv", Extra),
    ("Anime/Kumo no Tayori/[NullSub][Kumo no Tayori][13][BDRip][1080p].mkv", Episode("Kumo no Tayori", None, 1, &[13])),
    ("Anime/Kumo no Tayori/[NullSub][Kumo no Tayori][14][BDRip][1080p].mkv", Episode("Kumo no Tayori", None, 1, &[14])),
    // A special without a number has no place among the episodes.
    ("Anime/Kumo no Tayori/[NullSub][Kumo no Tayori][OVA][BDRip][1080p].mkv", Out),
    ("Anime/星屑邮局/[NullSub][星屑邮局][01][1080p].mp4", Episode("星屑邮局", None, 1, &[1])),
    ("Anime/星屑邮局/[NullSub][星屑邮局][02][1080p].mp4", Episode("星屑邮局", None, 1, &[2])),
    // A variety show known only by date waits.
    ("Variety/周末夜话/周末夜话.2023.03.04.mp4", Out),
    ("Variety/周末夜话/周末夜话.2023.03.11.mp4", Out),
    // Names that say nothing, with no film folder to name them.
    ("Downloads/00012.m2ts", Out),
    ("Downloads/VTS_02_1.VOB", Out),
    ("Downloads/123456.mp4", Out),
    ("Downloads/1080p.x265.AAC.mkv", Out),
    ("Downloads/output.mp4", Out),
    ("Downloads/新建文件夹.mp4", Out),
    ("Downloads/BDMV/STREAM/00000.m2ts", Out),
    ("0001.mkv", Out),
    // Phone clips and home videos.
    ("Downloads/IMG_1234.MOV", Out),
    ("Downloads/VID_20240101_120000.mp4", Out),
    ("Downloads/PXL_20230505_101010.mp4", Out),
    ("Downloads/MVI_0042.MP4", Out),
    ("Downloads/视频20230101.mp4", Out),
    ("Downloads/mmexport1672531200000.mp4", Out),
    ("DCIM/100APPLE/IMG_0001.MOV", Out),
    ("DCIM/Camera/20240101_120000.mp4", Out),
    ("家庭录像/2019/春节聚会.mp4", Out),
    ("手机相册/Lake Day.mp4", Out),
    ("Trips/Lakeside (2019)/IMG_2001.MOV", Out),
    ("没整理的/VID_20260214_221530.mkv", Out),
    ("没整理的/untitled.capture.0007.h265-nogroup.mkv", Out),
    ("没整理的/新建文件夹备份(2) final_FINAL.mkv", Out),
];

/// A source as a list of paths; sizes tell files apart when one is renamed.
#[derive(Clone, Default)]
struct Tree {
    videos: BTreeMap<String, u64>,
    texts: BTreeMap<String, String>,
}

impl Tree {
    fn of(paths: &[&str]) -> Self {
        let mut tree = Self::default();
        for path in paths {
            tree.add(path);
        }
        tree
    }

    fn add(&mut self, path: &str) {
        // Only files of a MiB or more are followed when they move.
        let next = self.videos.values().max().copied().unwrap_or(1 << 20) + 1;
        self.videos.insert(path.to_string(), next);
    }

    fn rename(&mut self, from: &str, to: &str) {
        let size = self.videos.remove(from).expect("known file");
        self.videos.insert(to.to_string(), size);
    }

    fn write(&self, fs: &FakeFs) {
        type Folders = BTreeMap<String, BTreeSet<String>>;
        fn parent_of(path: &str) -> (&str, &str) {
            path.rsplit_once('/').unwrap_or(("", path))
        }
        let mut folders = Folders::new();
        folders.entry(String::new()).or_default();
        for path in self.videos.keys().chain(self.texts.keys()) {
            let mut folder = parent_of(path).0;
            folders.entry(folder.to_string()).or_default();
            while !folder.is_empty() {
                let (parent, name) = parent_of(folder);
                folders
                    .entry(parent.to_string())
                    .or_default()
                    .insert(name.to_string());
                folder = parent;
            }
        }
        for (folder, children) in &folders {
            let mut entries: Vec<_> = children.iter().map(|name| fdir(folder, name)).collect();
            for (path, size) in &self.videos {
                let (parent, name) = parent_of(path);
                if parent == folder {
                    entries.push(ffile(folder, name, *size, 100));
                }
            }
            for (path, text) in &self.texts {
                let (parent, name) = parent_of(path);
                if parent == folder {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    std::hash::Hash::hash(text, &mut hasher);
                    let etag = format!("etag-{:x}", std::hash::Hasher::finish(&hasher));
                    entries.push(ffile_etag(
                        folder,
                        name,
                        text.len() as u64,
                        100,
                        Some(&etag),
                    ));
                    fs.set_file_bytes(path, text.as_bytes().to_vec());
                }
            }
            fs.set_folder(folder, entries);
        }
    }
}

fn names_options() -> LibraryOptions {
    LibraryOptions {
        library_from_names: true,
        ..pipeline_options()
    }
}

struct Library {
    db: Arc<VeloxDatabase>,
    fs: Arc<FakeFs>,
    source: u64,
    pipeline: Arc<LibraryPipeline>,
    tree: Tree,
}

impl Library {
    fn new(tree: Tree) -> Self {
        let db = memory_db();
        let source = create_source(&db);
        let pipeline = LibraryPipeline::new(Arc::clone(&db), names_options());
        Self {
            db,
            fs: Arc::new(FakeFs::new()),
            source,
            pipeline,
            tree,
        }
    }

    async fn scan(&self) -> RunReport {
        self.tree.write(&self.fs);
        run_pipeline(&self.db, &self.pipeline, &self.fs, self.source).await
    }

    fn file_id(&self, path: &str) -> u64 {
        file_by_locator(&self.db, self.source, path).id
    }

    /// What the library made of one file, in the words of `Want`.
    fn of(&self, path: &str) -> String {
        let file = file_by_locator(&self.db, self.source, path);
        let links = self.db.list_file_links(&[file.id]).unwrap();
        let link = links.first();
        if let Some(id) = link.and_then(|link| link.movie_id) {
            let movie = self.db.get_movie(id).unwrap().unwrap();
            return format!("Movie({:?}, {:?})", movie.title, movie.year);
        }
        let episodes = link.map(|link| link.episodes.as_slice()).unwrap_or(&[]);
        if let Some(first) = episodes.first() {
            let show = self.db.get_show(first.show_id).unwrap().unwrap();
            let numbers: Vec<u32> = episodes.iter().map(|e| e.episode_number).collect();
            return format!(
                "Episode({:?}, {:?}, {}, {numbers:?})",
                show.title, show.year, first.season_number
            );
        }
        match file.match_state {
            FileMatchState::Ignored => "Extra".into(),
            _ => "Out".into(),
        }
    }

    fn movie_id(&self, path: &str) -> u64 {
        let links = self.db.list_file_links(&[self.file_id(path)]).unwrap();
        links[0].movie_id.expect("a movie")
    }

    fn show_id(&self, path: &str) -> u64 {
        let links = self.db.list_file_links(&[self.file_id(path)]).unwrap();
        links[0].episodes[0].show_id
    }

    /// Every linked file with the ids of what it is linked to.
    fn links(&self) -> BTreeMap<u64, (Option<u64>, Vec<u64>)> {
        let ids: Vec<u64> = all_files(&self.db, self.source)
            .iter()
            .map(|file| file.id)
            .collect();
        self.db
            .list_file_links(&ids)
            .unwrap()
            .into_iter()
            .map(|link| {
                let episodes = link.episodes.iter().map(|e| e.episode_id).collect();
                (link.file_id, (link.movie_id, episodes))
            })
            .collect()
    }

    /// Movies and shows in the library.
    fn counts(&self) -> (usize, usize) {
        let links = self.links();
        let movies: BTreeSet<u64> = links.values().filter_map(|link| link.0).collect();
        let shows: BTreeSet<u64> = all_files(&self.db, self.source)
            .iter()
            .flat_map(|file| self.db.list_file_links(&[file.id]).unwrap())
            .flat_map(|link| link.episodes.into_iter().map(|e| e.show_id))
            .collect();
        (movies.len(), shows.len())
    }
}

fn expected(want: Want) -> String {
    match want {
        Movie(title, year) => format!("Movie({title:?}, {year:?})"),
        Episode(title, year, season, episodes) => {
            format!("Episode({title:?}, {year:?}, {season}, {episodes:?})")
        }
        Out => "Out".into(),
        Extra => "Extra".into(),
    }
}

fn all_names() -> Tree {
    Tree::of(&NAMES.iter().map(|(path, _)| *path).collect::<Vec<_>>())
}

#[tokio::test]
async fn every_name_becomes_what_it_says() {
    let library = Library::new(all_names());
    let report = library.scan().await;

    let wrong: Vec<String> = NAMES
        .iter()
        .filter(|(path, want)| library.of(path) != expected(*want))
        .map(|(path, want)| {
            format!(
                "{path}\n    got  {}\n    want {}",
                library.of(path),
                expected(*want)
            )
        })
        .collect();
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));

    // One record for each title and year, and no more.
    let movies: BTreeSet<String> = NAMES
        .iter()
        .filter(|(_, want)| matches!(want, Movie(..)))
        .map(|(_, want)| expected(*want))
        .collect();
    let shows: BTreeSet<&str> = NAMES
        .iter()
        .filter_map(|(_, want)| match want {
            Episode(title, ..) => Some(*title),
            _ => None,
        })
        .collect();
    assert_eq!(library.counts(), (movies.len(), shows.len()));

    assert_eq!(report.tmdb_status, TmdbStatus::Ok);
    assert_eq!(report.tmdb_requests, 0);
    assert_eq!(report.movies_matched, movies.len() as u64);
    assert_eq!(report.shows_matched, shows.len() as u64);
    let count =
        |pick: fn(&Want) -> bool| NAMES.iter().filter(|(_, want)| pick(want)).count() as u64;
    assert_eq!(
        report.episodes_linked,
        count(|want| matches!(want, Episode(..)))
    );
    assert_eq!(report.files_in_review, count(|want| matches!(want, Out)));
    assert_eq!(report.files_ignored, count(|want| matches!(want, Extra)));
    assert!(groups(&library.db, library.source)
        .iter()
        .all(|group| group.reason != ReviewReason::NotConfigured));

    // A plugin can find these later: no external id, still to be completed.
    let unmatched = library.db.get_unmatched_media().unwrap();
    assert_eq!(unmatched.movies.len(), movies.len());
    assert_eq!(unmatched.shows.len(), shows.len());
}

#[tokio::test]
async fn later_scans_keep_ids_and_progress() {
    let mut library = Library::new(all_names());
    library.scan().await;
    let links = library.links();
    let counts = library.counts();
    let watched = ["Movies/Velvet Antenna.avi", "TV/Tidewater/Tidewater 01.mkv"]
        .map(|path| library.file_id(path));
    for file in watched {
        library.db.mark_file_watched(file, true).unwrap();
    }

    let again = library.scan().await;
    assert_eq!(again.movies_matched, 0);
    assert_eq!(again.shows_matched, 0);
    assert_eq!(library.links(), links);
    assert_eq!(library.counts(), counts);

    let movie = library.movie_id("Movies/Velvet Antenna.avi");
    let tidewater = library.show_id("TV/Tidewater/Tidewater 01.mkv");
    let street = library.show_id("剧集/长街灯火/长街灯火 第01集.mp4");
    let hoshizora = "Anime/[NullSub] Hoshizora Atelier [1080p]";
    let new_episodes = [
        "TV/Tidewater/Tidewater 04.mkv".to_string(),
        "剧集/长街灯火 第三季/长街灯火 S03E01.mp4".to_string(),
        format!("{hoshizora}/[NullSub] Hoshizora Atelier - 03 [1080p].mkv"),
        "TV/Harbor Watch/Season 2/Harbor Watch - S02E02.mkv".to_string(),
    ];
    for path in &new_episodes {
        library.tree.add(path);
    }
    library
        .tree
        .rename("Movies/Velvet Antenna.avi", "Films/Velvet Antenna.avi");
    library.tree.rename(
        "Movies/Paper Comet (2021) [2160p HDR10].mkv",
        "Movies/Paper Comet (2021).mkv",
    );
    library.tree.videos.remove("Movies/The.Glass.Orchard.mkv");
    library.scan().await;

    assert_eq!(library.movie_id("Films/Velvet Antenna.avi"), movie);
    assert_eq!(library.file_id("Films/Velvet Antenna.avi"), watched[0]);
    for file in watched {
        assert!(library.db.get_file_progress(file).unwrap().unwrap().watched);
    }
    assert_eq!(library.show_id("TV/Tidewater/Tidewater 04.mkv"), tidewater);
    assert_eq!(
        library.show_id("剧集/长街灯火 第三季/长街灯火 S03E01.mp4"),
        street
    );
    // After a special, a bare number still counts in the first season.
    assert_eq!(
        library.of(&new_episodes[2]),
        expected(Episode("Hoshizora Atelier", None, 1, &[3]))
    );
    assert_eq!(
        library.of(&new_episodes[3]),
        expected(Episode("Harbor Watch", None, 2, &[2]))
    );
    assert_eq!(library.counts(), (counts.0 - 1, counts.1));
}

/// Season folders as they often come: the first with the show's year, the
/// second with its own, the third with none.
const SEASONS: [&str; 3] = [
    "Copper Kite S01 2019/Copper.Kite.S01E01.mkv",
    "Copper Kite S02 2021/Copper.Kite.S02E01.mkv",
    "Copper Kite S03/Copper.Kite.S03E01.mkv",
];

#[tokio::test]
async fn seasons_with_their_own_years_are_one_show_in_either_order() {
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let mut library = Library::new(Tree::default());
        let mut seen: Vec<(&str, u64, (Option<u64>, Vec<u64>))> = Vec::new();
        for index in order {
            let path = SEASONS[index];
            library.tree.add(path);
            library.scan().await;
            let file = library.file_id(path);
            library.db.mark_file_watched(file, true).unwrap();
            seen.push((path, file, library.links()[&file].clone()));
        }
        // A season added later joins the same show.
        let fourth = "Copper Kite S04 2025/Copper.Kite.S04E01.mkv";
        library.tree.add(fourth);
        library.scan().await;

        assert_eq!(library.counts(), (0, 1), "{order:?}");
        for (season, path) in SEASONS.iter().chain([&fourth]).enumerate() {
            assert_eq!(
                library.of(path),
                expected(Episode("Copper Kite", Some(2019), season as u32 + 1, &[1])),
                "{order:?}"
            );
        }
        for (path, file, link) in seen {
            assert_eq!(library.file_id(path), file, "{order:?}");
            assert_eq!(library.links()[&file], link, "{order:?}");
            let progress = library.db.get_file_progress(file).unwrap().unwrap();
            assert!(progress.watched, "{order:?}");
        }
    }
}

#[tokio::test]
async fn shows_of_one_name_and_different_years_stay_apart() {
    let old = "Stone Harbor (1978)/Season 1/Stone Harbor S01E01.mkv";
    let new = "Stone Harbor (2004)/Season 1/Stone Harbor S01E01.mkv";
    for order in [[old, new], [new, old]] {
        let mut library = Library::new(Tree::default());
        for path in order {
            library.tree.add(path);
            library.scan().await;
        }
        assert_eq!(library.counts(), (0, 2));
        // A later season that names one of the two years goes to that one.
        let later = "Stone Harbor (2004)/Season 2/Stone Harbor S02E01.mkv";
        library.tree.add(later);
        library.scan().await;
        assert_eq!(library.show_id(later), library.show_id(new));
        assert_ne!(library.show_id(old), library.show_id(new));
    }
}

#[tokio::test]
async fn one_title_from_two_sources_is_one_item() {
    let first = Library::new(Tree::of(&[
        "TV/Harbor Watch/Season 1/Harbor.Watch.S01E01.mkv",
        "Movies/Amber.Lighthouse.2019.1080p.mkv",
        "Movies/Night Ferry (1988).mkv",
    ]));
    first.scan().await;
    let mut second = Library::new(Tree::of(&[
        "Harbor Watch S03/Harbor.Watch.S03E01.mkv",
        "Amber Lighthouse (2019) 2160p.mkv",
        "Night Ferry (2022).mkv",
    ]));
    second.db = Arc::clone(&first.db);
    second.source = second
        .db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "second".into(),
            address: "/fictional/other".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap()
        .id;
    second.pipeline = Arc::clone(&first.pipeline);
    second.scan().await;

    assert_eq!(
        first.show_id("TV/Harbor Watch/Season 1/Harbor.Watch.S01E01.mkv"),
        second.show_id("Harbor Watch S03/Harbor.Watch.S03E01.mkv")
    );
    assert_eq!(
        first.movie_id("Movies/Amber.Lighthouse.2019.1080p.mkv"),
        second.movie_id("Amber Lighthouse (2019) 2160p.mkv")
    );
    assert_ne!(
        first.movie_id("Movies/Night Ferry (1988).mkv"),
        second.movie_id("Night Ferry (2022).mkv")
    );
}

#[tokio::test]
async fn an_nfo_added_later_renames_the_same_item() {
    let film = "Films/Iron Sparrow (2012)/Iron Sparrow.mkv";
    let first = "TV/Tidewater/Tidewater 01.mkv";
    let second = "TV/Tidewater/Tidewater 02.mkv";
    let mut library = Library::new(Tree::of(&[film, first, second]));
    library.scan().await;
    let movie = library.movie_id(film);
    let show = library.show_id(first);

    library.tree.texts.insert(
        "Films/Iron Sparrow (2012)/movie.nfo".into(),
        "<movie><title>铁雀</title><year>2012</year><plot>From the NFO.</plot></movie>".into(),
    );
    library.tree.texts.insert(
        "TV/Tidewater/tvshow.nfo".into(),
        "<tvshow><title>潮间带</title><plot>Tides.</plot></tvshow>".into(),
    );
    library.scan().await;

    assert_eq!(library.counts(), (1, 1));
    assert_eq!(library.movie_id(film), movie);
    assert_eq!(library.show_id(first), show);
    assert_eq!(library.of(film), expected(Movie("铁雀", Some(2012))));
    assert_eq!(
        library.of(second),
        expected(Episode("潮间带", None, 1, &[2]))
    );
    let stored = library.db.get_movie(movie).unwrap().unwrap();
    assert_eq!(stored.overview.as_deref(), Some("From the NFO."));

    // A new episode follows the renamed show.
    let third = "TV/Tidewater/Tidewater 03.mkv";
    library.tree.add(third);
    library.scan().await;
    assert_eq!(library.show_id(third), show);
    assert_eq!(library.counts(), (1, 1));
}

#[tokio::test]
async fn nfo_files_come_first_and_their_remote_pictures_are_not_taken() {
    let server = velox_test_support::start_server(|_| {
        velox_test_support::Response::json(200, serde_json::json!({}))
    })
    .await;
    let url = format!("{}/poster.jpg", server.base_url);
    let film = "Films/00012/00012.m2ts";
    let episode = "TV/Tidewater/Tidewater 07.mkv";
    let mut tree = Tree::of(&[film, episode, "DCIM/Lake Day.mp4"]);
    let pictures = format!(
        "<thumb aspect=\"poster\">{url}</thumb><fanart><thumb>{url}</thumb></fanart>\
         <actor><name>Nobody Real</name><thumb>{url}</thumb></actor>"
    );
    tree.texts.insert(
        "Films/00012/00012.nfo".into(),
        format!("<movie><title>Quiet Engine</title><year>2001</year>{pictures}</movie>"),
    );
    // A tvshow.nfo still leaves a running number in the first season.
    tree.texts.insert(
        "TV/Tidewater/tvshow.nfo".into(),
        format!("<tvshow><title>The Long Tide</title>{pictures}</tvshow>"),
    );
    tree.texts.insert(
        "DCIM/Lake Day.nfo".into(),
        "<movie><title>Lake Day</title></movie>".into(),
    );
    let library = Library::new(tree);
    library.scan().await;

    assert_eq!(
        library.of(film),
        expected(Movie("Quiet Engine", Some(2001)))
    );
    assert_eq!(
        library.of(episode),
        expected(Episode("The Long Tide", None, 1, &[7]))
    );
    assert_eq!(
        library.of("DCIM/Lake Day.mp4"),
        expected(Movie("Lake Day", None))
    );
    for owner in [
        MediaRef::Movie(library.movie_id(film)),
        MediaRef::Show(library.show_id(episode)),
    ] {
        let images = library.db.list_images(owner).unwrap();
        assert!(images.iter().all(|image| image.remote_url.is_none()));
    }
    assert!(request_targets(&server).is_empty());
}

#[tokio::test]
async fn files_left_for_want_of_a_key_go_in_on_the_next_scan() {
    let film = "Movies/Velvet Antenna.avi";
    let episode = "TV/Tidewater/Tidewater 01.mkv";
    let mut library = Library::new(Tree::of(&[film, episode]));
    library.pipeline = LibraryPipeline::new(Arc::clone(&library.db), pipeline_options());
    let before = library.scan().await;
    assert_eq!(before.tmdb_status, TmdbStatus::NotConfigured);
    assert_eq!(before.files_in_review, 2);
    assert!(groups(&library.db, library.source)
        .iter()
        .all(|group| group.reason == ReviewReason::NotConfigured));

    // Nothing on the source changes.
    library.pipeline = LibraryPipeline::new(Arc::clone(&library.db), names_options());
    let after = library.scan().await;
    assert_eq!(after.tmdb_status, TmdbStatus::Ok);
    assert_eq!((after.movies_matched, after.shows_matched), (1, 1));
    assert_eq!(after.files_in_review, 0);
    assert!(groups(&library.db, library.source).is_empty());
}

#[tokio::test]
async fn with_a_client_the_setting_changes_nothing() {
    let catalog = Catalog::default().movie(FixtureMovie::new(7, "Velvet Antenna", 2009));
    let server = start_tmdb(catalog).await;
    let mut summaries = Vec::new();
    for options in [pipeline_options(), names_options()] {
        let mut library = Library::new(Tree::of(&[
            "Movies/Velvet Antenna.avi",
            "Movies/The.Glass.Orchard.mkv",
            "TV/Tidewater/Tidewater 01.mkv",
        ]));
        library.pipeline = LibraryPipeline::new(Arc::clone(&library.db), options);
        library.pipeline.set_tmdb(Some(tmdb_client(&server)));
        let report = library.scan().await;
        assert_eq!(report.tmdb_status, TmdbStatus::Ok);
        summaries.push(state_summary(&library.db, library.source));
    }
    assert_eq!(summaries[0], summaries[1]);
}

/// Run alone with `--ignored --nocapture` to compare the two ways.
#[tokio::test]
#[ignore = "timing"]
async fn ten_thousand_files_take_no_longer_by_name() {
    let mut paths = Vec::new();
    for film in 0..4000 {
        paths.push(format!(
            "Movies/Made Up Film {film} (20{:02}) 1080p.mkv",
            film % 24
        ));
    }
    for show in 0..100 {
        for season in 1..=3 {
            for episode in 1..=20 {
                paths.push(format!(
                    "TV/Made Up Show {show}/Season {season}/S{season:02}E{episode:02}.mkv"
                ));
            }
        }
    }
    let tree = Tree::of(&paths.iter().map(String::as_str).collect::<Vec<_>>());
    for (label, options) in [
        ("waiting", pipeline_options()),
        ("by name", names_options()),
    ] {
        let mut library = Library::new(tree.clone());
        library.pipeline = LibraryPipeline::new(Arc::clone(&library.db), options);
        let started = Instant::now();
        let first = library.scan().await;
        let scanned = started.elapsed();
        let started = Instant::now();
        library.scan().await;
        println!(
            "{label}: files={} first={scanned:?} again={:?} movies={} shows={} review={}",
            paths.len(),
            started.elapsed(),
            first.movies_matched,
            first.shows_matched,
            first.files_in_review,
        );
    }
}
