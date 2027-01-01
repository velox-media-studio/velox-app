use crate::common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{delete_file_via_smb, write_file_via_smb, TestEnv, MAIN_SHARE};
use velox_protocol::{ErrorCategory, FileSystem};

fn deterministic(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i as u64 * 37 + seed as u64 * 11) % 251) as u8)
        .collect()
}

struct CtlEnv {
    env: TestEnv,
    port: u16,
}

impl CtlEnv {
    fn load(test: &str) -> Option<Self> {
        let env = TestEnv::load()?;
        let Some(port) = env.control_port else {
            eprintln!("skipping {test}: VELOX_SMB_TEST_CONTROL_PORT is not set");
            return None;
        };
        if !env.has_ctl() {
            eprintln!("skipping {test}: VELOX_SMB_TEST_SAMBA_CTL is not set");
            return None;
        }
        Some(Self { env, port })
    }
}

struct ThawGuard<'a> {
    env: &'a TestEnv,
    port: u16,
    armed: bool,
}

impl Drop for ThawGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.env.ctl("thaw", self.port);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_flight_read_fails_clearly_then_next_read_reconnects_and_reopens() {
    let Some(ctx) = CtlEnv::load("disconnect reconnect test") else {
        return;
    };
    let env = &ctx.env;
    let port = ctx.port;
    let path = "rw/reconnect-test.bin";
    let content = deterministic(256 * 1024, 1);
    let _ = delete_file_via_smb(env, port, path).await;
    write_file_via_smb(env, port, path, &content)
        .await
        .expect("seed reconnect file");

    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(2));
    let source = fs.open(path).await.expect("open reconnect file");
    let first = source.read_at(0, 4096).await.expect("first read");
    assert_eq!(&first[..], &content[..4096]);

    // Stop the server while the handle is open; concurrent reads must fail
    // promptly with Interrupted or Unreachable and must not hang.
    env.ctl("stop", port).expect("stop server");
    let started = Instant::now();
    let mut futures = Vec::new();
    for i in 0..4u64 {
        futures.push(source.read_at(i * 1024, 1024));
    }
    let results = tokio::time::timeout(Duration::from_secs(6), async {
        let mut errors = Vec::new();
        for fut in futures {
            match fut.await {
                Ok(_) => errors.push(None),
                Err(e) => errors.push(Some(e)),
            }
        }
        errors
    })
    .await
    .expect("reads hung after server stop");
    let elapsed = started.elapsed();
    assert!(
        results.iter().all(|e| matches!(
            e.as_ref().map(|err| err.category()),
            Some(ErrorCategory::Interrupted) | Some(ErrorCategory::Unreachable)
        )),
        "unexpected read results: {results:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "took too long: {elapsed:?}"
    );

    env.ctl("start", port).expect("start server");
    // Next read automatically logs in again, reopens, and verifies the file.
    let recovered = tokio::time::timeout(Duration::from_secs(6), source.read_at(4096, 4096))
        .await
        .expect("reconnect read hung")
        .expect("reconnect read failed");
    assert_eq!(&recovered[..], &content[4096..8192]);

    // Concurrent reads after recovery also succeed (only one reopen needed;
    // the single-dial guarantee is covered by unit tests).
    let mut joins = Vec::new();
    for i in 0..8u64 {
        let src = Arc::clone(&source);
        joins.push(tokio::spawn(async move {
            src.read_at(i * 2048, 2048)
                .await
                .expect("post reconnect read")
        }));
    }
    for (i, join) in joins.into_iter().enumerate() {
        let data = join.await.expect("join");
        assert_eq!(&data[..], &content[i * 2048..(i + 1) * 2048]);
    }

    drop(source);
    let _ = delete_file_via_smb(env, port, path).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reopen_after_disconnect_returns_source_changed_for_size_or_mtime() {
    let Some(ctx) = CtlEnv::load("source changed test") else {
        return;
    };
    let env = &ctx.env;
    let port = ctx.port;

    // Size changed while disconnected.
    let path_size = "rw/changed-size.bin";
    let content = deterministic(64 * 1024, 2);
    let _ = delete_file_via_smb(env, port, path_size).await;
    write_file_via_smb(env, port, path_size, &content)
        .await
        .expect("seed size file");
    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(2));
    let source = fs.open(path_size).await.expect("open size file");
    let _ = source.read_at(0, 1024).await.expect("first read");
    env.ctl("stop", port).expect("stop");
    let _ = source.read_at(1024, 1024).await.expect_err("dead read");
    env.ctl("start", port).expect("start");
    let changed = deterministic(128 * 1024, 3);
    write_file_via_smb(env, port, path_size, &changed)
        .await
        .expect("rewrite larger");
    let err = tokio::time::timeout(Duration::from_secs(6), source.read_at(0, 1024))
        .await
        .expect("reopen hung")
        .expect_err("changed size must fail");
    assert!(
        matches!(err, velox_smb::ProtocolError::SourceChanged),
        "expected SourceChanged, got {err:?}"
    );
    drop(source);
    let _ = delete_file_via_smb(env, port, path_size).await;

    // Same size, modified timestamp changed while disconnected.
    let path_time = "rw/changed-time.bin";
    let content = deterministic(64 * 1024, 4);
    let _ = delete_file_via_smb(env, port, path_time).await;
    write_file_via_smb(env, port, path_time, &content)
        .await
        .expect("seed time file");
    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(2));
    let source = fs.open(path_time).await.expect("open time file");
    let _ = source.read_at(0, 1024).await.expect("first read");
    env.ctl("stop", port).expect("stop");
    let _ = source.read_at(1024, 1024).await.expect_err("dead read");
    env.ctl("start", port).expect("start");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let mut rewritten = content.clone();
    rewritten[0] ^= 0xff;
    write_file_via_smb(env, port, path_time, &rewritten)
        .await
        .expect("rewrite same size");
    let err = tokio::time::timeout(Duration::from_secs(6), source.read_at(0, 1024))
        .await
        .expect("reopen hung")
        .expect_err("changed time must fail");
    assert!(
        matches!(err, velox_smb::ProtocolError::SourceChanged),
        "expected SourceChanged, got {err:?}"
    );
    drop(source);
    let _ = delete_file_via_smb(env, port, path_time).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn network_stop_for_ten_seconds_times_out_and_recovers() {
    let Some(ctx) = CtlEnv::load("network stop test") else {
        return;
    };
    let env = &ctx.env;
    let port = ctx.port;
    let path = "rw/network-stop.bin";
    let content = deterministic(64 * 1024, 5);
    let _ = delete_file_via_smb(env, port, path).await;
    write_file_via_smb(env, port, path, &content)
        .await
        .expect("seed network test file");

    // Use a 2s operation timeout so the test is bounded; the default 10s
    // timeout is covered by a unit test.
    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(2));
    let source = fs.open(path).await.expect("open network file");
    let _ = source.read_at(0, 1024).await.expect("first read");

    // The rule: a read ends once nothing has arrived for the time limit and no
    // new connection can be made either. It is not a limit on the whole read.
    assert!(!source.is_unreachable());
    env.ctl("freeze", port).expect("freeze server");
    let mut guard = ThawGuard {
        env,
        port,
        armed: true,
    };
    let started = Instant::now();
    let read = tokio::time::timeout(Duration::from_secs(6), source.read_at(1024, 1024))
        .await
        .expect("read hung while network frozen");
    let elapsed = started.elapsed();
    let frozen_at = Instant::now();
    // Keep the network stopped for a full 10 seconds.
    if elapsed < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_secs(10) - elapsed).await;
    }
    env.ctl("thaw", port).expect("thaw server");
    guard.armed = false;
    let err = read.expect_err("frozen read must time out");
    assert!(
        matches!(err, velox_smb::ProtocolError::Timeout(d) if d == Duration::from_secs(2)),
        "unexpected error {err:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(1800) && elapsed <= Duration::from_secs(5),
        "timeout not bounded as configured: {elapsed:?}"
    );
    assert!(source.is_unreachable(), "no new connection was possible");
    let _ = frozen_at;

    let recovered = tokio::time::timeout(Duration::from_secs(6), source.read_at(1024, 1024))
        .await
        .expect("post-thaw read hung")
        .expect("post-thaw read failed");
    assert_eq!(&recovered[..], &content[1024..2048]);
    assert!(!source.is_unreachable());
    drop(source);
    let _ = delete_file_via_smb(env, port, path).await;
}
