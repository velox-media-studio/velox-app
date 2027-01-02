use crate::common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{
    check_pattern, check_repeated_pattern, delete_file_via_smb, write_file_via_smb, TestEnv,
    ENCRYPTED_SHARE, GUEST_SHARE, HIDDEN_SHARE, MAIN_SHARE, RESTRICTED_SHARE,
};
use reqwest::Client;
use sha2::{Digest, Sha256};
use velox_protocol::{EntryKind, ErrorCategory, FileSystem, LocalRangeProxy, ReadAheadConfig};
use velox_smb::SmbAuth;

async fn with_timeout<T>(
    duration: Duration,
    fut: impl std::future::Future<Output = T>,
) -> Result<T, &'static str> {
    tokio::time::timeout(duration, fut)
        .await
        .map_err(|_| "operation timed out in test")
}

fn assert_no_secret(err: &velox_smb::ProtocolError, env: &TestEnv) {
    let text = err.to_string();
    assert!(!text.contains(&env.password));
    assert!(!text.contains(&env.user));
    assert!(!text.contains(&env.restricted_password));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_matrix_and_error_mapping() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let auth = env.auth();

    // Valid username/password.
    let fs = env.main_fs();
    with_timeout(Duration::from_secs(20), fs.check())
        .await
        .expect("check timed out")
        .expect("valid credentials should connect");

    // Domain in username and domain field.
    if let Some(domain) = &env.domain {
        let domain_auth = SmbAuth::credentials_with_domain(&env.user, &env.password, domain);
        let fs_domain = env.fs(
            env.port,
            MAIN_SHARE,
            domain_auth,
            "",
            Duration::from_secs(10),
        );
        fs_domain.check().await.expect("domain login should work");
    }

    // Wrong password -> Unauthorized and no account/secret in error.
    let bad = env.fs(
        env.port,
        MAIN_SHARE,
        SmbAuth::credentials(&env.user, "definitely-wrong-password"),
        "",
        Duration::from_secs(5),
    );
    let err = with_timeout(Duration::from_secs(15), bad.check())
        .await
        .expect("wrong password timed out")
        .expect_err("wrong password must fail");
    assert_eq!(err.category(), ErrorCategory::Unauthorized);
    assert_no_secret(&err, &env);

    // Guest / empty password path on the guest share.
    let guest = env.fs(
        env.port,
        GUEST_SHARE,
        SmbAuth::Guest,
        "",
        Duration::from_secs(10),
    );
    guest.check().await.expect("guest login should work");
    let public = guest
        .read_small("public.txt", 1024)
        .await
        .expect("guest read");
    assert_eq!(&public[..], b"guest-public");

    // Empty-password account: Samba may reject blank NTLMv2 logins, map the
    // login to guest (denied on media), or accept it; all are clear outcomes and
    // never leak secrets. Anonymous/empty-password guest login is covered above.
    let empty = env.fs(
        env.port,
        MAIN_SHARE,
        SmbAuth::credentials(&env.empty_user, ""),
        "",
        Duration::from_secs(5),
    );
    match with_timeout(Duration::from_secs(15), empty.check())
        .await
        .expect("empty-password check timed out")
    {
        Ok(()) => {}
        Err(err) => {
            assert!(
                matches!(
                    err.category(),
                    ErrorCategory::Unauthorized | ErrorCategory::PermissionDenied
                ),
                "{err}"
            );
            assert_no_secret(&err, &env);
        }
    }

    // No permission on restricted share -> PermissionDenied.
    let restricted = env.fs(
        env.port,
        RESTRICTED_SHARE,
        env.restricted_auth(),
        "",
        Duration::from_secs(5),
    );
    let err = restricted
        .check()
        .await
        .expect_err("restricted user must be denied");
    assert_eq!(err.category(), ErrorCategory::PermissionDenied, "{err}");
    assert_no_secret(&err, &env);

    // Disabled / locked account -> Unauthorized.
    if !env.disabled_password.is_empty() {
        let disabled = env.fs(
            env.port,
            MAIN_SHARE,
            SmbAuth::credentials(&env.disabled_user, &env.disabled_password),
            "",
            Duration::from_secs(5),
        );
        let err = disabled
            .check()
            .await
            .expect_err("disabled account must fail");
        assert_eq!(err.category(), ErrorCategory::Unauthorized, "{err}");
        assert_no_secret(&err, &env);
    }

    // Missing share -> NotFound.
    let missing = env.fs(
        env.port,
        "share-that-does-not-exist",
        auth,
        "",
        Duration::from_secs(5),
    );
    let err = missing.check().await.expect_err("missing share must fail");
    assert_eq!(err.category(), ErrorCategory::NotFound, "{err}");
}

#[tokio::test]
async fn list_shares_includes_hidden_marker() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let server = format!("{}:{}", env.host, env.port);
    let shares = with_timeout(
        Duration::from_secs(20),
        velox_smb::list_shares(&server, &env.auth()),
    )
    .await
    .expect("list_shares timed out")
    .expect("list_shares failed");

    let by_name = |name: &str| shares.iter().find(|s| s.name == name);
    for expected in [
        MAIN_SHARE,
        RESTRICTED_SHARE,
        GUEST_SHARE,
        HIDDEN_SHARE,
        ENCRYPTED_SHARE,
    ] {
        assert!(
            by_name(expected).is_some(),
            "missing share {expected}: {shares:?}"
        );
    }
    assert!(
        shares.iter().any(|s| s.name.ends_with('$') && s.hidden),
        "hidden share must be marked hidden"
    );
    assert!(by_name(HIDDEN_SHARE).unwrap().hidden);
    assert!(!by_name(MAIN_SHARE).unwrap().hidden);
    assert!(!shares.iter().any(|s| s.name.eq_ignore_ascii_case("IPC$")));

    let bad = velox_smb::list_shares(&server, &SmbAuth::credentials(&env.user, "wrong-password"))
        .await
        .expect_err("wrong credentials must not list shares");
    assert_eq!(bad.category(), ErrorCategory::Unauthorized);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn directory_listing_is_batched_for_10000_entries() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = env.main_fs();
    let started = Instant::now();
    let mut listing = with_timeout(Duration::from_secs(10), fs.list("bigdir"))
        .await
        .expect("list call timed out")
        .expect("list failed");
    let first = with_timeout(Duration::from_secs(10), listing.next_batch())
        .await
        .expect("first batch timed out")
        .expect("first batch missing")
        .expect("first batch failed");
    let first_at = started.elapsed();
    assert!(!first.is_empty());
    assert!(first.len() <= velox_protocol::DEFAULT_LIST_BATCH);
    let mut count = first.len();
    let mut batches = 1usize;
    while let Some(batch) = listing.next_batch().await {
        let batch = batch.expect("listing failed");
        assert!(!batch.is_empty());
        assert!(batch.len() <= velox_protocol::DEFAULT_LIST_BATCH);
        count += batch.len();
        batches += 1;
    }
    let total = started.elapsed();
    assert_eq!(count, 10_000);
    assert!(batches > 1, "listing must be split into multiple batches");
    assert!(
        first_at < Duration::from_secs(5),
        "first batch too slow: {first_at:?}"
    );
    eprintln!(
        "10000-entry directory: first_batch={} entries in {:?}, total={} batches, {:?}",
        first.len(),
        first_at,
        batches,
        total
    );

    // Dropping a listing early cancels its producer and a later listing works.
    let mut early = fs.list("bigdir").await.expect("second list");
    let _ = early.next_batch().await.expect("second first batch");
    drop(early);
    let mut again = fs.list("bigdir").await.expect("third list");
    let batch = again.next_batch().await.expect("batch").expect("ok");
    assert!(!batch.is_empty());
}

#[tokio::test]
async fn unicode_names_are_preserved_and_openable() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = env.main_fs();

    // Starting path inside the share.
    let unicode_fs = env.fs(
        env.port,
        MAIN_SHARE,
        env.auth(),
        "unicode",
        Duration::from_secs(10),
    );
    let mut listing = unicode_fs.list("").await.expect("unicode list");
    let mut names = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        for entry in batch.expect("batch") {
            assert_eq!(entry.kind, EntryKind::File);
            assert_eq!(entry.path, entry.name);
            names.push(entry.name);
        }
    }
    names.sort();
    let expected = [
        "cafe\u{301}-nfd.txt",
        "café-nfc.txt",
        "emoji-😀.txt",
        "hash#percent%question?.txt",
        "mac-question?.txt",
        "pua-:\u{f03a}.txt",
        "space name.txt",
        "中文 文件.txt",
        "日本語のファイル.txt",
    ];
    let mut expected_vec: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
    expected_vec.sort();
    assert_eq!(names, expected_vec);

    for name in &expected_vec {
        let data = unicode_fs
            .read_small(name, 4096)
            .await
            .unwrap_or_else(|e| panic!("read_small {name:?} failed: {e}"));
        assert_eq!(
            &data[..],
            format!("content:{name}").as_bytes(),
            "name {name:?}"
        );
    }

    // Hidden flag from dot name and from SMB hidden attribute where available.
    let mut root = fs.list("").await.expect("root list");
    let mut dot_hidden = false;
    let mut visible_hidden = None;
    while let Some(batch) = root.next_batch().await {
        for entry in batch.expect("batch") {
            if entry.name == ".dot-hidden.txt" {
                dot_hidden = entry.hidden == Some(true);
            }
            if entry.name == "visible.txt" {
                visible_hidden = entry.hidden;
            }
        }
    }
    assert!(dot_hidden, "dot file must be hidden");
    assert_eq!(visible_hidden, Some(false));

    let stat_file = fs.stat("visible.txt").await.expect("stat file");
    assert_eq!(stat_file.kind, EntryKind::File);
    assert_eq!(stat_file.size, Some(7));
    assert!(stat_file.modified.is_some());
    assert_eq!(stat_file.hidden, Some(false));

    let stat_dir = fs.stat("subdir").await.expect("stat dir");
    assert_eq!(stat_dir.kind, EntryKind::Directory);
    assert_eq!(stat_dir.size, None);

    let stat_hidden = fs.stat(".dot-hidden.txt").await.expect("stat hidden");
    assert_eq!(stat_hidden.hidden, Some(true));

    let err = fs
        .stat("../outside")
        .await
        .expect_err(".. must be rejected");
    assert_eq!(err.category(), ErrorCategory::InvalidResponse);
    let err = fs.list("a//b").await.err().expect("empty segment rejected");
    assert_eq!(err.category(), ErrorCategory::InvalidResponse);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn release_folder_with_brackets_and_ampersand_lists_its_videos() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = env.main_fs();
    let folder =
        "release/[Group A&Group B]中文标题 abc op.Example [01-12][WebRip 1080p HEVC-10bit AAC]";
    let mut listing = fs.list(folder).await.expect("release folder list");
    let mut entries = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        entries.extend(batch.expect("batch"));
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(entries.len(), 3);
    for entry in &entries {
        assert_eq!(entry.kind, EntryKind::File);
        assert_eq!(entry.hidden, Some(false));
        assert_eq!(entry.path, format!("{folder}/{}", entry.name));
        let data = fs
            .read_small(&entry.path, 4096)
            .await
            .unwrap_or_else(|e| panic!("read_small {:?} failed: {e}", entry.name));
        assert_eq!(&data[..], entry.name.as_bytes());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_semantics_random_offsets_split_and_above_4g() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = Arc::new(env.main_fs());

    let source = fs.open("pattern.bin").await.expect("open pattern");
    assert_eq!(source.content_length(), 1024 * 1024);
    assert_eq!(source.content_type(), "application/octet-stream");

    let cases = [
        (0u64, 4096usize),
        (12345, 100_000),
        (1024 * 1024 - 4096, 4096),
        (1024 * 1024 - 10, 100),
    ];
    for (offset, len) in cases {
        let data = source
            .read_at(offset, len)
            .await
            .unwrap_or_else(|e| panic!("read at {offset} failed: {e}"));
        let expected_len = len.min((1024 * 1024 - offset) as usize);
        assert_eq!(data.len(), expected_len);
        assert!(check_pattern(offset, &data), "content mismatch at {offset}");
    }

    // Reads larger than the server's single read limit are split into
    // concurrent requests and reassembled in order.
    let whole = source.read_at(0, 1024 * 1024).await.expect("whole read");
    assert_eq!(whole.len(), 1024 * 1024);
    assert!(check_pattern(0, &whole));

    // Random offsets, concurrent reads from the same source and a second handle.
    let mut handles = Vec::new();
    for i in 0..16u64 {
        let src = Arc::clone(&source);
        let fs2 = Arc::clone(&fs);
        handles.push(tokio::spawn(async move {
            let offset = (i * 61_234 + 17) % (1024 * 1024 - 8192);
            let data = src.read_at(offset, 8192).await.expect("concurrent read");
            assert_eq!(data.len(), 8192);
            assert!(check_pattern(offset, &data));
        }));
        let second = fs2.open("pattern.bin").await.expect("second handle");
        let data = second
            .read_at((i * 4096) % 1024, 1024)
            .await
            .expect("two handles");
        assert!(check_pattern((i * 4096) % 1024, &data));
    }
    for h in handles {
        h.await.expect("join");
    }

    // A read larger than the server's single-request cap is split into
    // multiple simultaneous READs and assembled in order.
    let big = fs.open("big64m.bin").await.expect("open big64m");
    let large = big
        .read_at(0, 16 * 1024 * 1024)
        .await
        .expect("large split read");
    assert_eq!(large.len(), 16 * 1024 * 1024);
    assert!(check_repeated_pattern(0, &large));
    drop(big);

    // Above 4 GiB offset via sparse file.
    let sparse = fs.open("sparse5g.bin").await.expect("open sparse");
    assert_eq!(sparse.content_length(), 5 * 1024 * 1024 * 1024);
    let above = sparse
        .read_at(4 * 1024 * 1024 * 1024 + 12345, 14)
        .await
        .expect("above 4g read");
    assert_eq!(&above[..], b"ABOVE4GBABOVE4");
    let at1g = sparse
        .read_at(1024 * 1024 * 1024, 5)
        .await
        .expect("1g read");
    assert_eq!(&at1g[..], b"AT1GB");
    let start = sparse.read_at(0, 5).await.expect("start read");
    assert_eq!(&start[..], b"START");

    // read_small limits and errors.
    assert_eq!(
        &fs.read_small("empty.txt", 1024).await.expect("empty")[..],
        b""
    );
    assert_eq!(
        &fs.read_small("visible.txt", 1024).await.expect("small")[..],
        b"visible"
    );
    let too_large = fs
        .read_small("pattern.bin", 1024)
        .await
        .expect_err("too large");
    assert_eq!(too_large.category(), ErrorCategory::TooLarge);
    let missing = fs.read_small("nope.bin", 1024).await.expect_err("missing");
    assert_eq!(missing.category(), ErrorCategory::NotFound);

    // Directories and invalid paths.
    let dir_err = fs.open("subdir").await.err().expect("open dir");
    assert_eq!(dir_err.category(), ErrorCategory::Unsupported);
    let missing_err = fs.open("missing.mkv").await.err().expect("open missing");
    assert_eq!(missing_err.category(), ErrorCategory::NotFound);
    let invalid_err = fs
        .open("subdir/../visible.txt")
        .await
        .err()
        .expect("open dotdot");
    assert_eq!(invalid_err.category(), ErrorCategory::InvalidResponse);
}

#[tokio::test]
async fn protocol_variants_signing_encryption_and_smb1() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let auth = env.auth();

    for (label, port) in [
        ("SMB 2.0.2", env.smb202_port),
        ("SMB 2.1", env.smb210_port),
        ("SMB 3.0", env.smb300_port),
        ("SMB 3.1.1", env.smb311_port),
        ("signing required", env.signing_port),
        ("encryption required", env.encryption_port),
    ] {
        let Some(port) = port else {
            eprintln!("skipping protocol variant {label}: port env is not set");
            continue;
        };
        let fs = env.fs(port, MAIN_SHARE, auth.clone(), "", Duration::from_secs(10));
        with_timeout(Duration::from_secs(20), fs.check())
            .await
            .unwrap_or_else(|_| panic!("{label} check timed out"))
            .unwrap_or_else(|e| panic!("{label} check failed: {e}"));
        let src = fs
            .open("pattern.bin")
            .await
            .unwrap_or_else(|e| panic!("{label} open failed: {e}"));
        let data = src
            .read_at(100, 4096)
            .await
            .unwrap_or_else(|e| panic!("{label} read failed: {e}"));
        assert_eq!(data.len(), 4096);
        assert!(check_pattern(100, &data), "{label} content mismatch");
    }

    // Share-level encryption on the normal port.
    let encrypted = env.fs(
        env.port,
        ENCRYPTED_SHARE,
        auth.clone(),
        "",
        Duration::from_secs(10),
    );
    assert_eq!(
        &encrypted
            .read_small("secret.txt", 1024)
            .await
            .expect("encrypted share read")[..],
        b"encrypted-content"
    );

    // SMB1-only server must report NotSupportedServer explicitly.
    if let Some(port) = env.smb1_port {
        let fs = env.fs(port, MAIN_SHARE, auth.clone(), "", Duration::from_secs(5));
        let err = with_timeout(Duration::from_secs(15), fs.check())
            .await
            .expect("SMB1-only check timed out")
            .expect_err("SMB1-only server must be rejected");
        assert_eq!(err.category(), ErrorCategory::Unsupported, "{err}");
        assert!(
            matches!(err, velox_smb::ProtocolError::NotSupportedServer(_)),
            "{err:?}"
        );
        assert!(err.to_string().to_ascii_lowercase().contains("smb1"));

        let server = format!("{}:{}", env.host, port);
        let shares = with_timeout(
            Duration::from_secs(15),
            velox_smb::list_shares(&server, &auth),
        )
        .await
        .expect("list shares timed out");
        let shares_err = shares.expect_err("SMB1-only share listing must fail");
        assert!(matches!(
            shares_err,
            velox_smb::ProtocolError::NotSupportedServer(_)
        ));
    } else {
        eprintln!("skipping SMB1-only check: VELOX_SMB_TEST_SMB1_PORT is not set");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn filesystem_listing_and_open_via_proxy_matches_hash() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = env.main_fs();
    let expected = String::from_utf8(
        fs.read_small("playback.bin.sha256", 1024)
            .await
            .expect("hash file")
            .to_vec(),
    )
    .expect("utf8 hash");
    let source = fs.open("playback.bin").await.expect("open playback");
    assert_eq!(source.content_length(), 8 * 1024 * 1024);

    let proxy = LocalRangeProxy::start().await.expect("proxy start");
    let (token, url) = proxy
        .register_source(source, ReadAheadConfig::default())
        .await;
    let client = Client::builder().no_proxy().build().expect("client");
    let mut response = client.get(&url).send().await.expect("proxy GET");
    assert_eq!(response.status(), 200);
    let mut hasher = Sha256::new();
    let mut received = 0u64;
    while let Some(chunk) = response.chunk().await.expect("chunk") {
        received += chunk.len() as u64;
        hasher.update(&chunk);
    }
    let actual: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(received, 8 * 1024 * 1024);
    assert_eq!(actual, expected.trim());
    eprintln!("proxy playback: {received} bytes sha256={actual}");
    proxy.unregister_source(&token).await;
    proxy.shutdown();
}

async fn read_all_for_speed(source: &Arc<dyn velox_protocol::MediaSource>) -> Duration {
    let total = source.content_length();
    let chunk = 1024 * 1024usize;
    let started = Instant::now();
    let mut offset = 0u64;
    while offset < total {
        let len = (total - offset).min(chunk as u64) as usize;
        let data = source
            .read_at(offset, len)
            .await
            .unwrap_or_else(|e| panic!("speed read at {offset}: {e}"));
        assert_eq!(data.len(), len);
        if offset == 0 {
            assert!(check_pattern(0, &data[..4096]));
        }
        offset += len as u64;
    }
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scanning_four_large_folders_does_not_slow_playback() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = Arc::new(env.main_fs());
    let source = fs.open("big64m.bin").await.expect("open big64m");
    let total_bytes = source.content_length() as f64;

    // Warm up.
    let _ = read_all_for_speed(&source).await;

    let mut baseline = Vec::new();
    for _ in 0..3 {
        let elapsed = read_all_for_speed(&source).await;
        baseline.push(total_bytes / elapsed.as_secs_f64());
    }
    baseline.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let baseline_median = baseline[1];

    let pause_ms: u64 = std::env::var("VELOX_SMB_TEST_SCAN_PAUSE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let stop = Arc::new(AtomicBool::new(false));
    let scans = Arc::new(AtomicUsize::new(0));
    let dirs = ["bigdir", "bigdir_b", "bigdir_c", "bigdir_d"];
    let mut tasks = Vec::new();
    for dir in dirs {
        let fs = Arc::clone(&fs);
        let stop = Arc::clone(&stop);
        let scans = Arc::clone(&scans);
        tasks.push(tokio::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                if let Ok(mut listing) = fs.list(dir).await {
                    let mut entries = 0usize;
                    while let Some(batch) = listing.next_batch().await {
                        match batch {
                            Ok(b) => {
                                entries += b.len();
                                // Consume each batch at a steady pace so this
                                // test exercises concurrent SMB I/O rather
                                // than starving the single test machine's CPU.
                                if pause_ms > 0 {
                                    tokio::time::sleep(Duration::from_millis(pause_ms)).await;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    if entries == 0 {
                        break;
                    }
                }
                scans.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }

    // Let the scanners get going.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut scanned = Vec::new();
    for _ in 0..3 {
        let elapsed = read_all_for_speed(&source).await;
        scanned.push(total_bytes / elapsed.as_secs_f64());
    }
    stop.store(true, Ordering::Relaxed);
    for task in tasks {
        let _ = task.await;
    }
    scanned.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let scanned_median = scanned[1];
    let drop_ratio = 1.0 - (scanned_median / baseline_median);
    eprintln!(
        "playback throughput baseline={:.1} MB/s scanned={:.1} MB/s drop={:.1}% scans={} pause_ms={}",
        baseline_median / 1048576.0,
        scanned_median / 1048576.0,
        drop_ratio * 100.0,
        scans.load(Ordering::Relaxed),
        pause_ms
    );
    assert!(
        scans.load(Ordering::Relaxed) > 0,
        "directory scans did not run"
    );
    assert!(
        drop_ratio <= 0.30,
        "playback slowed by {:.1}% while scanning (baseline={:.1} MB/s, scanned={:.1} MB/s)",
        drop_ratio * 100.0,
        baseline_median / 1048576.0,
        scanned_median / 1048576.0
    );
}

async fn wait_handles_at_most(env: &TestEnv, port: u16, max: usize, wait: Duration) -> usize {
    let deadline = Instant::now() + wait;
    loop {
        let count = env.handles(port).expect("handle query");
        if count <= max {
            return count;
        }
        if Instant::now() >= deadline {
            return count;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_reads_keep_connection_usable_and_do_not_leak_handles() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = Arc::new(env.main_fs());
    let source = fs.open("big64m.bin").await.expect("open big64m");

    if env.has_ctl() {
        let before = env.handles(env.port).expect("handles");
        assert!(before <= 1, "unexpected handles before test: {before}");
    }

    for round in 0..8u64 {
        let mut futures = Vec::new();
        for i in 0..16u64 {
            let src = Arc::clone(&source);
            let offset = ((round * 7 + i * 3) % 50) * 1024 * 1024;
            let task = tokio::spawn(async move { src.read_at(offset, 2 * 1024 * 1024).await });
            futures.push(task);
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
        for (i, task) in futures.into_iter().enumerate() {
            if i % 2 == 0 {
                task.abort();
            } else {
                let _ = task.await;
            }
        }
    }

    // Same connection and same source still return correct bytes.
    let after = source.read_at(0, 4096).await.expect("read after cancel");
    assert!(check_pattern(0, &after));
    {
        let small_source = fs.open("pattern.bin").await.expect("same fs still works");
        let small = small_source.read_at(0, 4096).await.expect("small read");
        assert!(check_pattern(0, &small));
    }

    if env.has_ctl() {
        let during = wait_handles_at_most(&env, env.port, 1, Duration::from_secs(3)).await;
        assert_eq!(during, 1, "expected only the open source handle");
        drop(source);
        let ended = wait_handles_at_most(&env, env.port, 0, Duration::from_secs(3)).await;
        assert_eq!(ended, 0, "closing the source left handles open");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_close_1000_times_leaves_no_server_handles() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let fs = env.main_fs();
    if env.has_ctl() {
        let _ = wait_handles_at_most(&env, env.port, 0, Duration::from_secs(2)).await;
    }
    for i in 0..1000u64 {
        let source = fs.open("visible.txt").await.expect("open visible");
        if i % 100 == 0 {
            let data = source.read_at(0, 7).await.expect("read visible");
            assert_eq!(&data[..], b"visible");
        }
        drop(source);
    }
    if env.has_ctl() {
        let remaining = wait_handles_at_most(&env, env.port, 0, Duration::from_secs(5)).await;
        assert_eq!(
            remaining, 0,
            "server still has open handles after 1000 cycles"
        );
    } else {
        eprintln!("skipping handle-count assertion: VELOX_SMB_TEST_SAMBA_CTL is not set");
    }
}

#[tokio::test]
async fn share_access_allows_other_readers_writers_renames() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let path = "rw/share-access-test.bin";
    let _ = delete_file_via_smb(&env, env.port, path).await;
    let content: Vec<u8> = (0..65536).map(|i| (i * 37 % 251) as u8).collect();
    write_file_via_smb(&env, env.port, path, &content)
        .await
        .expect("seed writable file");

    let fs = env.main_fs();
    let source = fs.open(path).await.expect("open writable file");
    let data = source.read_at(0, 1024).await.expect("read first");
    assert_eq!(&data[..], &content[..1024]);

    // Another client can open the same file for read+write and can rename and
    // delete it while our source is open.
    let new_path = "rw/share-access-renamed.bin";
    let _ = delete_file_via_smb(&env, env.port, new_path).await;

    let auth_cfg = smb2::ClientConfig {
        addr: format!("{}:{}", env.host, env.port),
        username: env.user.clone(),
        password: env.password.clone(),
        domain: env.domain.clone().unwrap_or_default(),
        timeout: Duration::from_secs(10),
        response_timeout: Some(Duration::from_secs(10)),
        auto_reconnect: false,
        compression: false,
        dfs_enabled: false,
        require_encryption: false,
        ..Default::default()
    };
    let mut other = smb2::SmbClient::connect(auth_cfg)
        .await
        .expect("second client");
    let tree = other.connect_share(MAIN_SHARE).await.expect("second tree");
    let (file_id, _) = tree
        .open_file_readwrite(other.connection_mut(), path)
        .await
        .expect("open second writer while source open");
    tree.close_handle(other.connection_mut(), file_id)
        .await
        .expect("close second writer");
    tree.rename(other.connection_mut(), path, new_path)
        .await
        .expect("rename while open");
    let still_open = source.read_at(1024, 1024).await.expect("read after rename");
    assert_eq!(&still_open[..], &content[1024..2048]);
    tree.delete_file(other.connection_mut(), new_path)
        .await
        .expect("delete while open");
    let _ = tree.disconnect(other.connection_mut()).await;
    drop(source);
    let _ = delete_file_via_smb(&env, env.port, path).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metadata_and_playback_use_separate_connections_and_idle_closes_them() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    if !env.has_ctl() {
        eprintln!("skipping idle connection test: VELOX_SMB_TEST_SAMBA_CTL is not set");
        return;
    }
    // Start from no sessions for this test server.
    let deadline = Instant::now() + Duration::from_secs(3);
    while env.sessions(env.port).unwrap_or(0) != 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let fs = velox_smb::SmbFileSystem::new(
        velox_smb::SmbConfig::new(&env.host, MAIN_SHARE, env.auth())
            .with_port(env.port)
            .with_timeout(Duration::from_secs(3))
            .with_max_connections(3)
            .with_idle_timeout(Duration::from_millis(300)),
    )
    .expect("config");
    let _ = fs.list("subdir").await.expect("metadata list");
    let s1 = fs.open("visible.txt").await.expect("open 1");
    let s2 = fs.open("pattern.bin").await.expect("open 2");
    let s3 = fs.open("visible.txt").await.expect("open 3");
    let sessions = env.sessions(env.port).expect("sessions");
    assert!(
        sessions >= 2,
        "metadata and playback must use separate connections: {sessions}"
    );
    assert!(
        sessions <= 3,
        "connection total must respect the default cap: {sessions}"
    );
    drop(s1);
    drop(s2);
    drop(s3);

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut remaining = env.sessions(env.port).unwrap_or(usize::MAX);
    while remaining != 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
        remaining = env.sessions(env.port).unwrap_or(usize::MAX);
    }
    assert_eq!(remaining, 0, "idle connections were not closed");
}

struct ShowShareGuard<'a> {
    env: &'a TestEnv,
    port: u16,
    share: &'static str,
}

impl Drop for ShowShareGuard<'_> {
    fn drop(&mut self) {
        let _ = self.env.show_share(self.port, self.share);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_share_on_reconnect_is_unreachable_except_check() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let Some(port) = env.control_port else {
        eprintln!("skipping missing-share test: VELOX_SMB_TEST_CONTROL_PORT is not set");
        return;
    };
    if !env.has_ctl() {
        eprintln!("skipping missing-share test: VELOX_SMB_TEST_SAMBA_CTL is not set");
        return;
    }
    let _ = env.ctl("start", port);
    let _ = env.show_share(port, MAIN_SHARE);
    let _guard = ShowShareGuard {
        env: &env,
        port,
        share: MAIN_SHARE,
    };

    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(3));
    fs.check().await.expect("initial check should work");

    env.ctl("stop", port).expect("stop server");
    env.hide_share(port, MAIN_SHARE).expect("hide share");
    env.ctl("start", port).expect("start server without share");

    let err = fs.list("").await.err().expect("list must fail");
    assert!(
        matches!(err, velox_smb::ProtocolError::Unreachable(_)),
        "list missing share should be Unreachable, got {err:?}"
    );
    let err = fs.stat("pattern.bin").await.expect_err("stat must fail");
    assert!(
        matches!(err, velox_smb::ProtocolError::Unreachable(_)),
        "stat missing share should be Unreachable, got {err:?}"
    );
    let err = fs.open("pattern.bin").await.err().expect("open must fail");
    assert!(
        matches!(err, velox_smb::ProtocolError::Unreachable(_)),
        "open missing share should be Unreachable, got {err:?}"
    );
    let err = fs
        .read_small("visible.txt", 1024)
        .await
        .expect_err("read_small must fail");
    assert!(
        matches!(err, velox_smb::ProtocolError::Unreachable(_)),
        "read_small missing share should be Unreachable, got {err:?}"
    );

    let fresh = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(3));
    let check_err = fresh.check().await.expect_err("check must fail");
    assert!(
        matches!(check_err, velox_smb::ProtocolError::NotFound(_)),
        "check missing share should be NotFound, got {check_err:?}"
    );
    let check_err = fs.check().await.expect_err("existing check must fail");
    assert!(
        matches!(check_err, velox_smb::ProtocolError::NotFound(_)),
        "existing check missing share should be NotFound, got {check_err:?}"
    );

    env.show_share(port, MAIN_SHARE).expect("restore share");
    tokio::time::timeout(Duration::from_secs(5), fs.check())
        .await
        .expect("recovery check timed out")
        .expect("check should recover after share returns");
}
