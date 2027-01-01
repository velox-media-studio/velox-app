use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use tokio_util::sync::CancellationToken;
use velox_model::library::{FolderKind, LibraryFolderRule, ScanStatus, SourceKind};
use velox_scan::{ScanCoordinator, ScanOptions, ScanOutcome};
use velox_sources::*;

fn scan_options() -> ScanOptions {
    ScanOptions {
        min_video_bytes: 1,
        retry_base_delay: Duration::ZERO,
        retry_max_delay: Duration::ZERO,
        ..Default::default()
    }
}

async fn scan(
    coordinator: &Arc<ScanCoordinator>,
    manager: &Arc<SourceManager>,
    source_id: u64,
) -> Arc<velox_scan::ScanReport> {
    coordinator
        .request(
            manager.file_system(source_id),
            source_id,
            "",
            scan_options(),
            CancellationToken::new(),
            |_| {},
        )
        .await
        .expect("scan report")
}

#[tokio::test]
async fn manager_and_scan_coordinator_agree_on_source_status() {
    let _limit = time_limit();
    let dir = TempDir::new("status-scan");
    let folder = dir.path.join("电影");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.mkv"), vec![0_u8; 1024]).unwrap();
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(FakeClock::new(1_700_000_000)),
    );
    let coordinator = Arc::new(ScanCoordinator::new(Arc::clone(&db)));
    let path = dir.path.to_string_lossy().to_string();
    let saved = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap()
        .save(
            "Local",
            false,
            &[FolderSelection {
                path: "电影".into(),
                kind: FolderKind::Movie,
            }],
        )
        .await
        .unwrap();
    let id = saved.id;
    let rules = db.list_library_folders(id).unwrap();
    assert_eq!(
        rules,
        vec![
            LibraryFolderRule {
                path: String::new(),
                included: false,
                kind: FolderKind::Auto,
            },
            LibraryFolderRule {
                path: "电影".into(),
                included: true,
                kind: FolderKind::Movie,
            },
        ]
    );
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    assert!(db.get_source(id).unwrap().unwrap().available);

    let report = scan(&coordinator, &manager, id).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let source = db.get_source(id).unwrap().unwrap();
    assert!(source.available);
    assert_eq!(source.last_scan_status, Some(ScanStatus::Completed));
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
    assert_eq!(db.list_folder(id, "电影").unwrap().len(), 1);

    std::fs::remove_dir_all(&dir.path).unwrap();
    let report = scan(&coordinator, &manager, id).await;
    assert_eq!(report.outcome, ScanOutcome::Offline);
    let source = db.get_source(id).unwrap().unwrap();
    assert!(!source.available);
    assert_eq!(source.last_scan_status, Some(ScanStatus::Interrupted));
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Offline
    );

    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.mkv"), vec![0_u8; 1024]).unwrap();
    let status = manager.check(id, false).await.unwrap();
    assert_eq!(status.state, SourceState::Online);
    let report = scan(&coordinator, &manager, id).await;
    assert_eq!(report.outcome, ScanOutcome::Completed);
    let source = db.get_source(id).unwrap().unwrap();
    assert!(source.available);
    assert_eq!(source.last_scan_status, Some(ScanStatus::Completed));
    assert_eq!(
        manager.source_status(id).await.unwrap().unwrap().state,
        SourceState::Online
    );
}

#[tokio::test]
async fn removed_source_readds_with_saved_rules_and_files() {
    let _limit = time_limit();
    let dir = TempDir::new("readd-rules");
    std::fs::create_dir_all(dir.path.join("电影")).unwrap();
    std::fs::write(dir.path.join("电影").join("a.mkv"), vec![0_u8; 1024]).unwrap();
    std::fs::create_dir_all(dir.path.join("其他")).unwrap();
    std::fs::write(dir.path.join("其他").join("b.mkv"), vec![0_u8; 1024]).unwrap();
    let db = memory_db();
    let manager = SourceManager::new(
        Arc::clone(&db),
        MemorySecretStore::new(),
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        Arc::new(FakeClock::new(1_700_000_000)),
    );
    let coordinator = Arc::new(ScanCoordinator::new(Arc::clone(&db)));
    let path = dir.path.to_string_lossy().to_string();
    let selections = [FolderSelection {
        path: "电影".into(),
        kind: FolderKind::Movie,
    }];
    let saved = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap()
        .save("Local", false, &selections)
        .await
        .unwrap();
    let id = saved.id;
    let rules = db.list_library_folders(id).unwrap();
    assert_eq!(
        scan(&coordinator, &manager, id).await.outcome,
        ScanOutcome::Completed
    );
    manager.remove_source(id).await.unwrap();
    assert!(db.get_source(id).unwrap().is_none());
    assert!(manager.source_status(id).await.unwrap().is_none());

    let readded = manager
        .connect(Draft::new(SourceKind::Local, &path))
        .await
        .unwrap()
        .save("Again", false, &selections)
        .await
        .unwrap();
    assert_eq!(readded.id, id);
    assert_eq!(db.list_library_folders(id).unwrap(), rules);
    let status = manager.source_status(id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::Online);
    assert!(status.last_connected_at_epoch_sec.is_some());
    assert_eq!(db.list_folder(id, "电影").unwrap().len(), 1);
    assert_eq!(
        scan(&coordinator, &manager, id).await.outcome,
        ScanOutcome::Completed
    );
    let source = db.get_source(id).unwrap().unwrap();
    assert!(source.available);
    assert_eq!(source.last_scan_status, Some(ScanStatus::Completed));
}
