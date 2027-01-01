use crate::common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::{TestEnv, MAIN_SHARE};
use tokio_util::sync::CancellationToken;
use velox_model::library::{SourceInput, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, FileSystem, MediaSource, ProtocolError};
use velox_scan::{scan_source, ScanOptions, ScanOutcome};
use velox_smb::SmbFileSystem;
use velox_storage::VeloxDatabase;

struct TriggerFs {
    inner: Arc<SmbFileSystem>,
    env: Arc<TestEnv>,
    port: u16,
    triggered: Arc<AtomicBool>,
}

impl FileSystem for TriggerFs {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        let inner = Arc::clone(&self.inner);
        let env = Arc::clone(&self.env);
        let port = self.port;
        let triggered = Arc::clone(&self.triggered);
        let path_owned = path.to_string();
        Box::pin(async move {
            if !path_owned.is_empty() && !triggered.swap(true, Ordering::SeqCst) {
                let task = tokio::task::spawn_blocking(move || {
                    let _ = env.ctl("stop", port);
                    let _ = env.hide_share(port, MAIN_SHARE);
                    let _ = env.ctl("start", port);
                    let restore_env = Arc::clone(&env);
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(500));
                        let _ = restore_env.show_share(port, MAIN_SHARE);
                    });
                });
                let _ = task.await;
            }
            inner.list(&path_owned).await
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        self.inner.stat(path)
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        self.inner.open(path)
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<bytes::Bytes, ProtocolError>> {
        self.inner.read_small(path, max_bytes)
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        self.inner.check()
    }
}

struct ShareRestore {
    env: Arc<TestEnv>,
    port: u16,
}

impl Drop for ShareRestore {
    fn drop(&mut self) {
        let _ = self.env.show_share(self.port, MAIN_SHARE);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scan_survives_share_disappearing_and_returning() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let Some(port) = env.control_port else {
        eprintln!("skipping scan disconnect test: VELOX_SMB_TEST_CONTROL_PORT is not set");
        return;
    };
    if !env.has_ctl() {
        eprintln!("skipping scan disconnect test: VELOX_SMB_TEST_SAMBA_CTL is not set");
        return;
    }
    let env = Arc::new(env);
    let _ = env.ctl("start", port);
    let _ = env.show_share(port, MAIN_SHARE);
    let _restore = ShareRestore {
        env: Arc::clone(&env),
        port,
    };

    let db = Arc::new(VeloxDatabase::open(":memory:").expect("open db"));
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Smb,
            name: "smb-scan".to_string(),
            address: format!("smb://{}:{}", env.host, port),
            options: String::new(),
            credential_ref: None,
        })
        .expect("create source")
        .id;
    let fs = Arc::new(env.fs(port, MAIN_SHARE, env.auth(), "scan", Duration::from_secs(3)));
    let options = ScanOptions {
        max_concurrent_folders: 1,
        retry_base_delay: Duration::from_millis(50),
        retry_max_delay: Duration::from_millis(50),
        max_retries: 20,
        ..Default::default()
    };

    let first = scan_source(
        Arc::clone(&fs) as Arc<dyn FileSystem>,
        Arc::clone(&db),
        source,
        "",
        options.clone(),
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("first scan");
    assert_eq!(first.outcome, ScanOutcome::Completed, "{:?}", first.failure);
    assert_eq!(first.files_new, 6);

    let triggered = Arc::new(AtomicBool::new(false));
    let trigger_fs = Arc::new(TriggerFs {
        inner: Arc::clone(&fs),
        env: Arc::clone(&env),
        port,
        triggered: Arc::clone(&triggered),
    });
    let second = scan_source(
        trigger_fs as Arc<dyn FileSystem>,
        Arc::clone(&db),
        source,
        "",
        options,
        CancellationToken::new(),
        |_| {},
    )
    .await
    .expect("second scan");
    assert!(
        triggered.load(Ordering::SeqCst),
        "share hide did not trigger"
    );
    assert_eq!(
        second.outcome,
        ScanOutcome::Completed,
        "scan failed/offline: {:?}",
        second.failure
    );
    assert_eq!(second.files_marked_missing, 0);
    assert!(
        second.unreadable_folders.is_empty(),
        "{:?}",
        second.unreadable_folders
    );
    for i in 0..6 {
        let folder = format!("f{i:02}");
        let files = db.list_folder(source, &folder).expect("list folder");
        assert_eq!(files.len(), 1, "folder {folder} lost its file");
    }
}
