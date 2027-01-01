use crate::common;

use common::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryOptions, LibraryPipeline};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::{SourceInput, SourceKind};
use velox_protocol::LocalFileSystem;
use velox_scan::ScanOptions;
use velox_storage::VeloxDatabase;

fn temp_root(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "velox_kill_{}_{}_{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn populate(dir: &Path, count: usize) {
    for index in 0..count {
        let folder = dir.join(format!("Film {index} (2020)"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("Film {index} (2020).mkv")),
            vec![0u8; 128],
        )
        .unwrap();
    }
}

fn child_command(db: &Path, dir: &Path, base_url: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--exact")
        .arg("kill_resume::child_pipeline_worker")
        .arg("--nocapture")
        .arg("--test-threads=1")
        .env("VELOX_KILL_CHILD", "1")
        .env("VELOX_CHILD_DB", db)
        .env("VELOX_CHILD_DIR", dir)
        .env("VELOX_CHILD_TMDB_BASE", base_url)
        .env("VELOX_CHILD_TMDB_KEY", "test-key")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[tokio::test]
async fn child_pipeline_worker() {
    if std::env::var("VELOX_KILL_CHILD").ok().as_deref() != Some("1") {
        return;
    }
    let db_path = std::env::var("VELOX_CHILD_DB").unwrap();
    let dir = PathBuf::from(std::env::var("VELOX_CHILD_DIR").unwrap());
    let base = std::env::var("VELOX_CHILD_TMDB_BASE").unwrap();
    let key = std::env::var("VELOX_CHILD_TMDB_KEY").unwrap();
    let canonical = std::fs::canonicalize(&dir).unwrap_or(dir);
    let address = canonical.to_string_lossy().into_owned();
    let db = Arc::new(VeloxDatabase::open(&db_path).unwrap());
    let source_id = match db
        .list_sources()
        .unwrap()
        .into_iter()
        .find(|source| source.kind == SourceKind::Local && source.address == address)
    {
        Some(source) => source.id,
        None => {
            db.create_source(&SourceInput {
                kind: SourceKind::Local,
                name: "kill-test".into(),
                address,
                options: String::new(),
                credential_ref: None,
            })
            .unwrap()
            .id
        }
    };
    let client = TmdbClient::new(TmdbConfig {
        api_base: format!("{}/3", base),
        image_base: format!("{}/img", base),
        credential: key,
        language: "en-US".into(),
        fallback_languages: Vec::new(),
        region: None,
    })
    .unwrap()
    .with_retry_base(Duration::from_millis(1));
    let pipeline = LibraryPipeline::new(
        Arc::clone(&db),
        LibraryOptions {
            scan: ScanOptions {
                min_video_bytes: 1,
                retry_base_delay: Duration::ZERO,
                retry_max_delay: Duration::ZERO,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    pipeline.set_tmdb(Some(client));
    let fs = Arc::new(LocalFileSystem::new(&canonical));
    let _ = pipeline
        .run(source_id, fs, "", CancellationToken::new(), |_| {})
        .await;
}

fn wait_child(db: &Path, dir: &Path, base_url: &str) {
    let status = child_command(db, dir, base_url).status().unwrap();
    assert!(status.success(), "child pipeline failed: {status}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kill_child_pipeline_twenty_times_and_resume_to_same_result() {
    let count = 28usize;
    let mut catalog = Catalog::default();
    for index in 0..count {
        catalog = catalog.movie(FixtureMovie::new(
            6000 + index as u64,
            &format!("Film {index}"),
            2020,
        ));
    }
    let base_handler = catalog_handler(catalog);
    let server = velox_test_support::start_server(move |request: velox_test_support::Request| {
        base_handler(request).delay(Duration::from_millis(18))
    })
    .await;

    let baseline_dir = temp_root("baseline_dir");
    let baseline_db = temp_root("baseline_db").join("library.sqlite");
    populate(&baseline_dir, count);
    wait_child(&baseline_db, &baseline_dir, &server.base_url);
    let baseline = {
        let db = VeloxDatabase::open(&baseline_db).unwrap();
        let source = db.list_sources().unwrap().remove(0);
        state_summary(&db, source.id)
    };

    let dir = temp_root("work_dir");
    populate(&dir, count);
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    for iteration in 0..20 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let delay_ms = 5 + seed % 220;
        let db_path = temp_root(&format!("db_{iteration}")).join("library.sqlite");
        let mut child = child_command(&db_path, &dir, &server.base_url)
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(delay_ms));
        let _ = child.kill();
        let _ = child.wait();
        wait_child(&db_path, &dir, &server.base_url);
        let db = VeloxDatabase::open(&db_path).unwrap();
        let source = db.list_sources().unwrap().remove(0);
        let summary = state_summary(&db, source.id);
        assert_eq!(
            summary, baseline,
            "iteration {iteration}, delay {delay_ms}ms"
        );
    }
}
