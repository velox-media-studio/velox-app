//! Pictures lying next to the files are recorded by scans.

use crate::common;

use std::sync::Arc;

use common::*;
use velox_library::{sync_local_artwork, LibraryPipeline};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, FakeFs};

/// Folder, then files with their sizes. An image's size stands for its content.
type Tree = &'static [(&'static str, &'static [(&'static str, u64)])];

fn fill(fs: &FakeFs, folder: &str, files: &[(&str, u64)], folders: &[&str]) {
    let mut entries: Vec<_> = folders.iter().map(|name| fdir(folder, name)).collect();
    entries.extend(
        files
            .iter()
            .map(|(name, size)| ffile(folder, name, *size, 100)),
    );
    fs.set_folder(folder, entries);
}

const TREE: Tree = &[
    (
        "Quiet Harbor (2019)",
        &[
            ("Quiet Harbor (2019).mkv", 500),
            ("poster.jpg", 10),
            ("fanart.jpg", 11),
            ("clearlogo.png", 12),
            ("Quiet Harbor (2019)-logo.png", 13),
        ],
    ),
    (
        "Mixed",
        &[
            ("Paper Lantern (2021).mkv", 500),
            ("Salt Meadow (2022).mkv", 500),
            ("Paper Lantern (2021)-poster.jpg", 20),
            ("poster.jpg", 21),
            ("fanart.jpg", 22),
        ],
    ),
    (
        "North Line",
        &[
            ("poster.jpg", 30),
            ("season01-poster.jpg", 31),
            ("season02-poster.jpg", 32),
        ],
    ),
    (
        "North Line/Season 1",
        &[
            ("North Line S01E01.mkv", 500),
            ("North Line S01E02.mkv", 500),
            ("North Line S01E01-thumb.jpg", 40),
            ("folder.jpg", 41),
        ],
    ),
    (
        "North Line/Season 2",
        &[
            ("North Line S02E01.mkv", 500),
            ("North Line S02E01.jpg", 50),
        ],
    ),
];

fn library() -> FakeFs {
    let fs = FakeFs::new();
    fill(
        &fs,
        "",
        &[],
        &["Quiet Harbor (2019)", "Mixed", "North Line"],
    );
    for (folder, files) in TREE {
        let folders: &[&str] = if *folder == "North Line" {
            &["Season 1", "Season 2"]
        } else {
            &[]
        };
        fill(&fs, folder, files, folders);
    }
    fs
}

fn catalog() -> Catalog {
    Catalog::default()
        .movie(FixtureMovie::new(1, "Quiet Harbor", 2019))
        .movie(FixtureMovie::new(2, "Paper Lantern", 2021))
        .movie(FixtureMovie::new(3, "Salt Meadow", 2022))
        .show(
            FixtureShow::new(7, "North Line", 2018)
                .season(1, 2)
                .season(2, 1),
        )
}

struct Recorded {
    path: std::path::PathBuf,
}

impl Drop for Recorded {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl Recorded {
    fn new(name: &str) -> (Self, Arc<VeloxDatabase>) {
        let path = std::env::temp_dir().join(format!("velox-sync-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let db = Arc::new(VeloxDatabase::open(path.join("library.db")).unwrap());
        (Self { path }, db)
    }

    /// `(path, owner type, kind, id)` of every picture recorded from a source.
    fn pictures(&self) -> Vec<(String, String, String, u64)> {
        let conn = rusqlite::Connection::open(self.path.join("library.db")).unwrap();
        let mut statement = conn
            .prepare(
                "SELECT source_path, owner_type, kind, id FROM images
                 WHERE source_id IS NOT NULL ORDER BY source_path, owner_type",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get::<_, i64>(3)? as u64,
                ))
            })
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn listed(&self) -> Vec<String> {
        self.pictures()
            .into_iter()
            .map(|(path, owner, kind, _)| format!("{owner} {kind} {path}"))
            .collect()
    }

    fn id(&self, wanted: &str) -> u64 {
        self.pictures()
            .into_iter()
            .find(|(path, ..)| path == wanted)
            .unwrap_or_else(|| panic!("no {wanted}"))
            .3
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scans_record_the_pictures_beside_the_files() {
    let (recorded, db) = Recorded::new("record");
    let server = start_tmdb(catalog()).await;
    let source = create_source(&db);
    let pipeline = LibraryPipeline::new(db.clone(), pipeline_options());
    pipeline.set_tmdb(Some(tmdb_client(&server)));
    let fs = Arc::new(library());
    run_pipeline(&db, &pipeline, &fs, source).await;

    assert_eq!(
        recorded.listed(),
        [
            "movie poster Mixed/Paper Lantern (2021)-poster.jpg",
            "episode still North Line/Season 1/North Line S01E01-thumb.jpg",
            "season poster North Line/Season 1/folder.jpg",
            "episode still North Line/Season 2/North Line S02E01.jpg",
            "show poster North Line/poster.jpg",
            "season poster North Line/season01-poster.jpg",
            "season poster North Line/season02-poster.jpg",
            "movie logo Quiet Harbor (2019)/Quiet Harbor (2019)-logo.png",
            "movie logo Quiet Harbor (2019)/clearlogo.png",
            "movie backdrop Quiet Harbor (2019)/fanart.jpg",
            "movie poster Quiet Harbor (2019)/poster.jpg",
        ]
    );

    // Nothing changed: the same rows, and nothing written.
    let before = recorded.pictures();
    assert!(!sync_local_artwork(&db, source).unwrap());
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_eq!(recorded.pictures(), before);

    // One picture replaced, one removed.
    let poster = recorded.id("Quiet Harbor (2019)/poster.jpg");
    let logo = recorded.id("Quiet Harbor (2019)/Quiet Harbor (2019)-logo.png");
    fill(
        &fs,
        "Quiet Harbor (2019)",
        &[
            ("Quiet Harbor (2019).mkv", 500),
            ("poster.jpg", 99),
            ("Quiet Harbor (2019)-logo.png", 13),
        ],
        &[],
    );
    run_pipeline(&db, &pipeline, &fs, source).await;
    assert_ne!(recorded.id("Quiet Harbor (2019)/poster.jpg"), poster);
    assert_eq!(
        recorded.id("Quiet Harbor (2019)/Quiet Harbor (2019)-logo.png"),
        logo
    );
    assert!(!recorded
        .listed()
        .iter()
        .any(|line| line.ends_with("(2019)/fanart.jpg")));

    db.remove_source(source).unwrap();
    assert_eq!(recorded.listed(), Vec::<String>::new());
}
