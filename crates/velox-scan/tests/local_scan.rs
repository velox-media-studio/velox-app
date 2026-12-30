use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use velox_model::library::{SourceInput, SourceKind};
use velox_protocol::LocalFileSystem;
use velox_scan::{scan_source, ScanOptions, ScanOutcome};
use velox_storage::VeloxDatabase;

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "velox_scan_local_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_file(path: &std::path::Path, bytes: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, vec![b'x'; bytes]).expect("write file");
}

async fn scan(
    root: &std::path::Path,
    db: &Arc<VeloxDatabase>,
    source_id: u64,
) -> velox_scan::ScanReport {
    let fs = Arc::new(LocalFileSystem::new(root));
    scan_source(
        fs,
        db.clone(),
        source_id,
        "",
        ScanOptions {
            min_video_bytes: 1,
            retry_base_delay: Duration::ZERO,
            retry_max_delay: Duration::ZERO,
            ..Default::default()
        },
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("local scan")
}

fn new_source(db: &VeloxDatabase, root: &std::path::Path) -> u64 {
    db.create_source(&SourceInput {
        kind: SourceKind::Local,
        name: "local".to_string(),
        address: root.to_string_lossy().into_owned(),
        options: String::new(),
        credential_ref: None,
    })
    .expect("create source")
    .id
}

#[tokio::test]
async fn local_scan_basic_and_unicode_files() {
    let temp = TempDir::new("basic");
    write_file(&temp.path.join("root.mkv"), 10);
    write_file(&temp.path.join("videos").join("中文 电影.mp4"), 20);
    write_file(&temp.path.join("videos").join("notes.txt"), 5);
    let db = Arc::new(VeloxDatabase::open(":memory:").expect("open db"));
    let source = new_source(&db, &temp.path);
    let report = scan(&temp.path, &db, source).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    assert_eq!(report.files_new, 2);
    let root = db.list_folder(source, "").unwrap();
    assert_eq!(root.len(), 1);
    assert_eq!(root[0].locator, "root.mkv");
    let videos = db.list_folder(source, "videos").unwrap();
    assert_eq!(videos.len(), 1);
    assert_eq!(videos[0].locator, "videos/中文 电影.mp4");
}

#[cfg(unix)]
#[tokio::test]
async fn local_scan_follows_symlinks_without_loops_and_keeps_unreadable_files() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let temp = TempDir::new("links");
    let root = &temp.path;
    write_file(&root.join("real").join("one.mkv"), 10);
    write_file(&root.join("other").join("two.mkv"), 20);
    write_file(&root.join("locked").join("inside.mkv"), 30);
    let external = TempDir::new("external");
    write_file(&external.path.join("external.mkv"), 40);
    symlink(root.join("real"), root.join("alias")).expect("alias symlink");
    symlink(&external.path, root.join("linked")).expect("external symlink");
    symlink(root, root.join("loop")).expect("loop symlink");

    let db = Arc::new(VeloxDatabase::open(":memory:").expect("open db"));
    let source = new_source(&db, root);
    let report = scan(root, &db, source).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let total = report.files_new;
    assert_eq!(total, 4, "real/alias, other, locked, linked/external");
    let all_locators = [
        db.list_folder(source, ""),
        db.list_folder(source, "real"),
        db.list_folder(source, "alias"),
        db.list_folder(source, "other"),
        db.list_folder(source, "locked"),
        db.list_folder(source, "linked"),
        db.list_folder(source, "loop"),
    ];
    let mut seen = Vec::new();
    for folder in all_locators {
        for file in folder.expect("list folder") {
            assert!(
                !file.locator.starts_with("loop/"),
                "loop locator: {}",
                file.locator
            );
            seen.push(file.locator);
        }
    }
    assert!(seen.iter().any(|p| p == "real/one.mkv"));
    assert!(!seen.iter().any(|p| p.starts_with("alias/")));
    assert!(seen.iter().any(|p| p == "other/two.mkv"));
    assert!(seen.iter().any(|p| p == "linked/external.mkv"));
    assert_eq!(seen.iter().filter(|p| p.ends_with("/one.mkv")).count(), 1);
    assert_eq!(seen.len(), 4);

    // Make a subfolder unreadable: scan records it and never marks its files missing.
    write_file(&root.join("new.mkv"), 11);
    let mut perms = fs::metadata(root.join("locked")).unwrap().permissions();
    perms.set_mode(0o000);
    fs::set_permissions(root.join("locked"), perms).unwrap();
    let second = scan(root, &db, source).await;
    let mut restore = fs::metadata(root.join("locked")).unwrap().permissions();
    restore.set_mode(0o755);
    fs::set_permissions(root.join("locked"), restore).unwrap();
    assert_eq!(second.outcome, ScanOutcome::Completed);
    assert!(second
        .unreadable_folders
        .iter()
        .any(|item| item.path == "locked"));
    assert_eq!(second.files_marked_missing, 0);
    let locked_files = db.list_folder(source, "locked").expect("locked files kept");
    assert_eq!(locked_files.len(), 1);
    assert_eq!(locked_files[0].locator, "locked/inside.mkv");
}
