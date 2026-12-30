mod common;

use std::net::ToSocketAddrs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use velox_model::library::SourceKind;
use velox_protocol::FileSystem;
use velox_smb::{SmbAuth, SmbConfig, SmbFileSystem};
use velox_sources::*;
use velox_storage::VeloxDatabase;

struct SmbEnv {
    host: String,
    port: u16,
    user: String,
    password: String,
    restricted_user: String,
    restricted_password: String,
    samba_dir: PathBuf,
    control_port: Option<u16>,
    ctl: Option<String>,
}

fn required_mode() -> bool {
    std::env::var("VELOX_SMB_TEST_REQUIRED")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn load_env(test: &str) -> Option<SmbEnv> {
    let host = match std::env::var("VELOX_SMB_TEST_HOST") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            if required_mode() {
                panic!("VELOX_SMB_TEST_REQUIRED is set but VELOX_SMB_TEST_HOST is missing");
            }
            eprintln!(
                "skipping {test}: VELOX_SMB_TEST_HOST is not set; a real SMB server is required"
            );
            return None;
        }
    };
    let password = std::env::var("VELOX_SMB_TEST_PASSWORD").unwrap_or_else(|_| {
        if required_mode() {
            panic!("VELOX_SMB_TEST_REQUIRED is set but VELOX_SMB_TEST_PASSWORD is missing");
        }
        eprintln!("skipping {test}: VELOX_SMB_TEST_PASSWORD is not set");
        String::new()
    });
    if password.is_empty() && !required_mode() {
        return None;
    }
    let samba_dir = std::env::var("VELOX_SMB_TEST_SAMBA_DIR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_default();
    if required_mode() && samba_dir.as_os_str().is_empty() {
        panic!("VELOX_SMB_TEST_REQUIRED is set but VELOX_SMB_TEST_SAMBA_DIR is missing");
    }
    Some(SmbEnv {
        host,
        port: std::env::var("VELOX_SMB_TEST_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1445),
        user: std::env::var("VELOX_SMB_TEST_USER").unwrap_or_else(|_| "alice".into()),
        password,
        restricted_user: std::env::var("VELOX_SMB_TEST_RESTRICTED_USER")
            .unwrap_or_else(|_| "bob".into()),
        restricted_password: std::env::var("VELOX_SMB_TEST_RESTRICTED_PASSWORD")
            .unwrap_or_default(),
        samba_dir,
        control_port: std::env::var("VELOX_SMB_TEST_CONTROL_PORT")
            .ok()
            .and_then(|v| v.parse().ok()),
        ctl: std::env::var("VELOX_SMB_TEST_SAMBA_CTL")
            .ok()
            .filter(|v| !v.is_empty()),
    })
}

impl SmbEnv {
    fn address(&self, port: u16) -> String {
        format!("smb://{}:{}/", self.host, port)
    }

    fn log_path(&self, port: u16) -> PathBuf {
        self.samba_dir
            .join("samba")
            .join(port.to_string())
            .join("log")
            .join("smbd.log")
    }

    fn failed_login_count(&self, port: u16) -> Option<usize> {
        let path = self.log_path(port);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => {
                let output = Command::new("sudo")
                    .arg("-n")
                    .arg("cat")
                    .arg(&path)
                    .output()
                    .ok()?;
                if !output.status.success() {
                    return None;
                }
                String::from_utf8_lossy(&output.stdout).into_owned()
            }
        };
        Some(
            text.lines()
                .filter(|line| {
                    line.contains("Auth: [")
                        && (line.contains("NT_STATUS_LOGON_FAILURE")
                            || line.contains("NT_STATUS_WRONG_PASSWORD"))
                })
                .count(),
        )
    }

    fn wait_for_failed_logins(&self, port: u16, target: usize) -> usize {
        let started = Instant::now();
        loop {
            let count = self.failed_login_count(port).unwrap_or(0);
            if count >= target || started.elapsed() > Duration::from_secs(5) {
                return count;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn auth(&self) -> SmbAuth {
        SmbAuth::credentials(&self.user, &self.password)
    }

    fn ctl(&self, command: &str, port: u16) -> bool {
        let Some(script) = &self.ctl else {
            return false;
        };
        Command::new(script)
            .arg(command)
            .arg(port.to_string())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

fn smb_manager(db: Arc<VeloxDatabase>, store: Arc<dyn SecretStore>) -> Arc<SourceManager> {
    SourceManager::new(
        db,
        store,
        PathLocalRoots::boxed(),
        SourceManagerConfig::default(),
        RealClock::boxed(),
    )
}

fn smb_options(_env: &SmbEnv, username: &str) -> String {
    SourceOptions {
        username: Some(username.to_string()),
        login_method: Some(LoginMethod::SmbCredentials),
        ..Default::default()
    }
    .to_json_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whole_server_lists_shares_hidden_direct_path_and_permissions() {
    let _limit = time_limit();
    let Some(env) = load_env("whole server SMB test") else {
        return;
    };
    let db = memory_db();
    let store = MemorySecretStore::new();
    let manager = smb_manager(Arc::clone(&db), store.clone());
    let address = env.address(env.port);
    let connection = manager
        .connect(
            Draft::new(SourceKind::Smb, &address)
                .with_username(&env.user)
                .with_password(&env.password),
        )
        .await
        .expect("connect whole server");
    assert_eq!(connection.login_method(), Some(LoginMethod::SmbCredentials));
    let listing = connection
        .list_folder("", FolderQuery::default())
        .await
        .unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    for expected in ["media", "restricted", "guest"] {
        assert!(
            names.contains(&expected),
            "missing share {expected}: {names:?}"
        );
    }
    assert!(
        names.iter().all(|name| !name.ends_with('$')),
        "hidden shares must not be listed at root: {names:?}"
    );
    let saved = connection
        .save("NAS", false, &[])
        .await
        .expect("save whole server source");
    assert!(saved.address.starts_with("smb://"));

    // Three shares accessible by path, hidden share accessible directly too.
    let mut cursor = manager
        .open_folder(
            saved.id,
            "media",
            FolderQuery {
                show_all: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.complete);
    assert!(snapshot.entries.iter().any(|e| e.name == "visible.txt"));
    let visible = manager
        .read_small(saved.id, "media/visible.txt", 1024)
        .await
        .unwrap();
    assert_eq!(&visible[..], b"visible");
    let guest = manager
        .read_small(saved.id, "guest/public.txt", 1024)
        .await
        .unwrap();
    assert_eq!(&guest[..], b"guest-public");
    // Restricted share is readable by alice; hidden share works only by direct path.
    let restricted = manager
        .open_folder(saved.id, "restricted", FolderQuery::default())
        .await
        .unwrap();
    drop(restricted);
    let hidden = manager
        .read_small(saved.id, "hidden$/hidden.txt", 1024)
        .await
        .unwrap();
    assert_eq!(&hidden[..], b"hidden-share");

    // Bob cannot open the restricted share as a whole-server source.
    manager.remove_source(saved.id).await.unwrap();
    let bob = manager
        .connect(
            Draft::new(SourceKind::Smb, &address)
                .with_username(&env.restricted_user)
                .with_password(&env.restricted_password),
        )
        .await
        .expect("bob connects to server");
    let bob_source = bob.save("Bob NAS", false, &[]).await.unwrap();
    let mut cursor = manager
        .open_folder(bob_source.id, "restricted", FolderQuery::default())
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    match err {
        SourceError::PermissionDenied { account } => {
            assert_eq!(account.as_deref(), Some(env.restricted_user.as_str()));
        }
        other => panic!("expected permission denied, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_sends_only_one_smb_login_across_50_operations() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB wrong password login test") else {
        return;
    };
    let address = env.address(env.port);
    let db = memory_db();
    let store = MemorySecretStore::new();
    let reference = new_secret_reference();
    store
        .save(&reference, &Secret::new("definitely-wrong-password"))
        .unwrap();
    let source_id = add_source(
        &db,
        SourceKind::Smb,
        "Wrong",
        &address,
        &smb_options(&env, &env.user),
        Some(&reference),
        &[],
    )
    .id;
    let before = env.failed_login_count(env.port).unwrap_or(0);
    let manager = smb_manager(Arc::clone(&db), store.clone());
    let mut handles = Vec::new();
    for _ in 0..50 {
        let manager = Arc::clone(&manager);
        handles.push(tokio::spawn(async move {
            let mut cursor = manager
                .open_folder(source_id, "", FolderQuery::default())
                .await?;
            let error = match cursor.next().await {
                Some(Err(error)) => error,
                other => panic!("expected error, got {other:?}"),
            };
            Err::<(), _>(error)
        }));
    }
    for handle in handles {
        let err = handle.await.unwrap().err().unwrap();
        assert_eq!(err, SourceError::WrongPassword);
    }
    let after = env.wait_for_failed_logins(env.port, before + 1);
    assert_eq!(
        after.saturating_sub(before),
        1,
        "Samba must see exactly one failed login (before {before}, after {after}, log {:?}, exists={}, size={:?})",
        env.log_path(env.port),
        env.log_path(env.port).exists(),
        std::fs::metadata(env.log_path(env.port)).map(|m| m.len()).ok()
    );
    // Operations stay blocked without more network attempts.
    let err = manager
        .open_folder(source_id, "", FolderQuery::default())
        .await
        .err()
        .unwrap();
    assert_eq!(err, SourceError::WrongPassword);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(env.failed_login_count(env.port).unwrap_or(after), after);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smb_filesystem_shares_wrong_password_cooldown_across_connection_slots() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB shared auth cooldown test") else {
        return;
    };
    let before = env.failed_login_count(env.port).unwrap_or(0);
    let config = SmbConfig::new(
        &env.host,
        "media",
        SmbAuth::credentials(&env.user, "another-wrong-password"),
    )
    .with_port(env.port)
    .with_timeout(Duration::from_secs(5));
    let fs = Arc::new(SmbFileSystem::new(config).unwrap());
    let mut handles = Vec::new();
    for index in 0..6 {
        let fs = Arc::clone(&fs);
        handles.push(tokio::spawn(async move {
            if index % 2 == 0 {
                let _ = fs.list("").await;
            } else {
                let _ = fs.open("visible.txt").await;
            }
        }));
    }
    for handle in handles {
        let _ = handle.await;
    }
    let after = env.wait_for_failed_logins(env.port, before + 1);
    assert_eq!(
        after.saturating_sub(before),
        1,
        "whole SmbFileSystem shares one login-failure gate"
    );
    // New operations during cooldown do not dial at all.
    let _ = fs.list("").await;
    let _ = fs.open("visible.txt").await;
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(env.failed_login_count(env.port).unwrap_or(after), after);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_restart_marks_offline_then_recovers_and_manager_restart_restores_source() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB restart recovery test") else {
        return;
    };
    let Some(control_port) = env.control_port else {
        eprintln!("skipping SMB restart test: VELOX_SMB_TEST_CONTROL_PORT is not set");
        return;
    };
    if env.ctl.is_none() {
        eprintln!("skipping SMB restart test: VELOX_SMB_TEST_SAMBA_CTL is not set");
        return;
    }
    let db = memory_db();
    let store = MemorySecretStore::new();
    let manager = smb_manager(Arc::clone(&db), store.clone());
    let address = env.address(control_port);
    let connection = manager
        .connect(
            Draft::new(SourceKind::Smb, &address)
                .with_username(&env.user)
                .with_password(&env.password),
        )
        .await
        .expect("connect control server");
    let saved = connection.save("Restart NAS", false, &[]).await.unwrap();

    assert!(env.ctl("stop", control_port), "stop Samba control port");
    std::thread::sleep(Duration::from_millis(300));
    let mut cursor = manager
        .open_folder(
            saved.id,
            "media",
            FolderQuery {
                show_all: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let err = cursor.next().await.unwrap().unwrap_err();
    assert_eq!(err, SourceError::Offline);
    let status = manager.source_status(saved.id).await.unwrap().unwrap();
    assert_eq!(status.state, SourceState::Offline);
    let _ = db.set_source_available(saved.id, true);

    assert!(env.ctl("start", control_port), "start Samba control port");
    // Give Samba a moment to accept connections.
    let started = Instant::now();
    loop {
        match manager.check(saved.id, false).await {
            Ok(info) if info.state == SourceState::Online => break,
            _ if started.elapsed() < Duration::from_secs(10) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            other => panic!("SMB did not recover after restart: {other:?}"),
        }
    }
    let mut cursor = manager
        .open_folder(
            saved.id,
            "media",
            FolderQuery {
                show_all: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.entries.iter().any(|e| e.name == "visible.txt"));
    drop(cursor);

    // Recreating the manager restores the saved source with its secret.
    let restarted = smb_manager(Arc::clone(&db), store.clone());
    let list = restarted.list_sources().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        db.get_source(list[0].source_id).unwrap().unwrap().name,
        "Restart NAS"
    );
    assert!(list[0].last_connected_at_epoch_sec.is_some());
    let mut cursor = restarted
        .open_folder(
            saved.id,
            "media",
            FolderQuery {
                show_all: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let snapshot = cursor.next().await.unwrap().unwrap();
    assert!(snapshot.entries.iter().any(|e| e.name == "visible.txt"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smb_server_composite_respects_hidden_and_share_configuration() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB composite direct page test") else {
        return;
    };
    // Directly exercise composite filesystem stat/check/read on a configured share.
    let auth = env.auth();
    let fs = SmbServerFileSystem::new(env.host.clone(), env.port, auth, Duration::from_secs(10));
    fs.check().await.expect("composite check");
    let root = fs.stat("").await.unwrap();
    assert_eq!(root.kind, velox_protocol::EntryKind::Directory);
    let media = fs.stat("media").await.unwrap();
    assert_eq!(media.kind, velox_protocol::EntryKind::Directory);
    let data = fs.read_small("media/visible.txt", 1024).await.unwrap();
    assert_eq!(&data[..], b"visible");
    let mut listing = fs.list("media").await.unwrap();
    let mut count = 0usize;
    while let Some(batch) = listing.next_batch().await {
        for entry in batch.unwrap() {
            assert!(entry.path.starts_with("media/"));
            count += 1;
        }
    }
    assert!(count > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smb_server_shares_wrong_password_gate_across_shares() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB shared share auth gate test") else {
        return;
    };
    let before = env.failed_login_count(env.port).unwrap_or(0);
    let wrong = SmbAuth::credentials(&env.user, "certainly-wrong-password");
    let fs = SmbServerFileSystem::new(env.host.clone(), env.port, wrong, Duration::from_secs(5));
    let first = fs.check().await;
    assert!(matches!(
        first,
        Err(velox_protocol::ProtocolError::Unauthorized)
    ));
    // Accessing a share reuses the same rejection record without dialing.
    let second = fs.list("media").await;
    assert!(matches!(
        second,
        Err(velox_protocol::ProtocolError::Unauthorized)
    ));
    let third = fs.open("media/visible.txt").await;
    assert!(matches!(
        third,
        Err(velox_protocol::ProtocolError::Unauthorized)
    ));
    std::thread::sleep(Duration::from_millis(250));
    let after = env.wait_for_failed_logins(env.port, before + 1);
    assert_eq!(
        after.saturating_sub(before),
        1,
        "shares must share one rejected-password record"
    );
}

fn wait_tcp(host: &str, port: u16, timeout: Duration) -> bool {
    let started = Instant::now();
    while started.elapsed() < timeout {
        let addr = format!("{host}:{port}");
        if std::net::TcpStream::connect_timeout(
            &addr
                .to_socket_addrs()
                .ok()
                .and_then(|mut iter| iter.next())
                .unwrap_or_else(|| "127.0.0.1:1".parse().unwrap()),
            Duration::from_millis(200),
        )
        .is_ok()
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smb_four_slots_recover_concurrently_after_server_restart() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB four-slot parallel recovery test") else {
        return;
    };
    let Some(control_port) = env.control_port else {
        eprintln!("skipping SMB four-slot recovery test: VELOX_SMB_TEST_CONTROL_PORT is not set");
        return;
    };
    if env.ctl.is_none() {
        eprintln!("skipping SMB four-slot recovery test: VELOX_SMB_TEST_SAMBA_CTL is not set");
        return;
    }
    let config = SmbConfig::new(&env.host, "media", env.auth())
        .with_port(control_port)
        .with_max_connections(4)
        .with_timeout(Duration::from_secs(3));
    let fs = Arc::new(SmbFileSystem::new(config).unwrap());
    let _ = fs.list("").await.unwrap().next_batch().await;
    let mut media = Vec::new();
    for _ in 0..3 {
        media.push(fs.open("visible.txt").await.unwrap());
    }
    assert!(env.ctl("stop", control_port));
    std::thread::sleep(Duration::from_millis(300));
    assert!(env.ctl("start", control_port));
    assert!(wait_tcp(&env.host, control_port, Duration::from_secs(5)));
    let started = Instant::now();
    let mut tasks = Vec::new();
    for index in 0..4 {
        let fs = Arc::clone(&fs);
        tasks.push(tokio::spawn(async move {
            if index == 0 {
                let _ = fs.list("").await.unwrap().next_batch().await;
            } else {
                let _ = fs.open("visible.txt").await.unwrap();
            }
        }));
    }
    tokio::time::timeout(Duration::from_secs(6), async {
        for task in tasks {
            task.await.unwrap();
        }
    })
    .await
    .expect("four slots did not recover in parallel");
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "four slots recovered sequentially: {:?}",
        started.elapsed()
    );
    drop(media);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smb_pool_reaper_stops_when_no_connections_live() {
    let _limit = time_limit();
    let Some(env) = load_env("SMB reaper stop test") else {
        return;
    };
    let baseline = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    let config = SmbConfig::new(&env.host, "media", env.auth())
        .with_port(env.port)
        .with_idle_timeout(Duration::from_millis(120));
    let fs = SmbFileSystem::new(config).unwrap();
    let _ = fs.list("").await.unwrap().next_batch().await;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
            <= baseline
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "reaper task stayed alive without live connections"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    drop(fs);
}
