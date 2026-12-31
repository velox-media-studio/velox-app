//! A real server behind a relay that goes silent, resets, or crawls.

mod common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{delete_file_via_smb, write_file_via_smb, TestEnv, MAIN_SHARE};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use velox_protocol::{FileSystem, MediaSource, ProtocolError};

#[derive(Default)]
struct Faults {
    /// Connections numbered below this carry nothing any more.
    silent_below: AtomicU64,
    /// Connections numbered below this are closed.
    closed_below: AtomicU64,
    accepted: AtomicU64,
    refuse_new: AtomicBool,
    /// A connection goes silent at the first large reply: it signs in and
    /// opens files, and no read is ever answered.
    swallow_reads: AtomicBool,
    /// Bytes per second from the server, zero for no limit.
    rate: AtomicU64,
}

impl Faults {
    fn everything_open(&self) -> u64 {
        self.accepted.load(Ordering::SeqCst)
    }
}

async fn carry(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    faults: Arc<Faults>,
    number: u64,
    limited: bool,
) {
    let mut buf = vec![0u8; 8 * 1024];
    let mut swallowing = false;
    loop {
        if number < faults.closed_below.load(Ordering::SeqCst) {
            return;
        }
        let read = tokio::time::timeout(Duration::from_millis(50), from.read(&mut buf)).await;
        let n = match read {
            Err(_) => continue,
            Ok(Ok(0)) | Ok(Err(_)) => return,
            Ok(Ok(n)) => n,
        };
        if number < faults.silent_below.load(Ordering::SeqCst) {
            continue;
        }
        swallowing |= limited && n >= 4096 && faults.swallow_reads.load(Ordering::SeqCst);
        if swallowing {
            continue;
        }
        let rate = faults.rate.load(Ordering::SeqCst);
        if limited && rate > 0 {
            tokio::time::sleep(Duration::from_secs_f64(n as f64 / rate as f64)).await;
        }
        if to.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

async fn relay(upstream: (String, u16)) -> (u16, Arc<Faults>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let faults = Arc::new(Faults::default());
    let shared = Arc::clone(&faults);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            if shared.refuse_new.load(Ordering::SeqCst) {
                continue;
            }
            let number = shared.accepted.fetch_add(1, Ordering::SeqCst);
            let server = TcpStream::connect((upstream.0.as_str(), upstream.1))
                .await
                .unwrap();
            let (client_read, client_write) = client.into_split();
            let (server_read, server_write) = server.into_split();
            tokio::spawn(carry(
                client_read,
                server_write,
                shared.clone(),
                number,
                false,
            ));
            tokio::spawn(carry(
                server_read,
                client_write,
                shared.clone(),
                number,
                true,
            ));
        }
    });
    (port, faults)
}

struct Opened {
    source: Arc<dyn MediaSource>,
    content: Vec<u8>,
    faults: Arc<Faults>,
}

async fn open(test: &str, len: usize, timeout: Duration) -> Option<Opened> {
    let env = TestEnv::load()?;
    let path = format!("rw/{test}.bin");
    let content: Vec<u8> = (0..len).map(|i| (i * 37 % 251) as u8).collect();
    let _ = delete_file_via_smb(&env, env.port, &path).await;
    write_file_via_smb(&env, env.port, &path, &content)
        .await
        .expect("seed file");
    let (port, faults) = relay((env.host.clone(), env.port)).await;
    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", timeout);
    let source = fs.open(&path).await.expect("open through the relay");
    Some(Opened {
        source,
        content,
        faults,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silently_dead_connection_is_replaced_within_seconds() {
    let Some(file) = open("silent-link", 1024 * 1024, Duration::from_secs(10)).await else {
        return;
    };
    let first = file.source.read_at(0, 4096).await.unwrap();
    assert_eq!(&first[..], &file.content[..4096]);

    let open_now = file.faults.everything_open();
    file.faults.silent_below.store(open_now, Ordering::SeqCst);
    let started = Instant::now();
    let (a, b) = tokio::join!(
        file.source.read_at(4096, 256 * 1024),
        file.source.read_at(4096 + 256 * 1024, 256 * 1024),
    );
    // Well short of the ten seconds a single request is given.
    assert!(started.elapsed() < Duration::from_secs(9));
    assert_eq!(&a.unwrap()[..], &file.content[4096..4096 + 256 * 1024]);
    assert_eq!(
        &b.unwrap()[..],
        &file.content[4096 + 256 * 1024..4096 + 512 * 1024]
    );
    assert!(file.source.reconnects().0 >= 1);
    assert!(!file.source.is_unreachable());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_connection_is_not_reported_to_the_reader() {
    let Some(file) = open("reset-link", 256 * 1024, Duration::from_secs(10)).await else {
        return;
    };
    file.source.read_at(0, 4096).await.unwrap();
    let open_now = file.faults.everything_open();
    file.faults.closed_below.store(open_now, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let data = file.source.read_at(4096, 65536).await.unwrap();
    assert_eq!(&data[..], &file.content[4096..4096 + 65536]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_read_is_not_cut_off_by_a_total_time_limit() {
    let Some(file) = open("slow-link", 1024 * 1024, Duration::from_secs(3)).await else {
        return;
    };
    file.faults.rate.store(200 * 1024, Ordering::SeqCst);
    let started = Instant::now();
    let data = file.source.read_at(0, 1024 * 1024).await.unwrap();
    assert!(started.elapsed() > Duration::from_secs(4));
    assert_eq!(&data[..], &file.content[..]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_cannot_be_reached_is_said_to_be_unreachable() {
    let Some(file) = open("gone-link", 256 * 1024, Duration::from_secs(20)).await else {
        return;
    };
    file.source.read_at(0, 4096).await.unwrap();
    file.faults.refuse_new.store(true, Ordering::SeqCst);
    let open_now = file.faults.everything_open();
    file.faults.silent_below.store(open_now, Ordering::SeqCst);
    let source = Arc::clone(&file.source);
    let read = tokio::spawn(async move { source.read_at(4096, 4096).await });
    let started = Instant::now();
    while !file.source.is_unreachable() {
        assert!(started.elapsed() < Duration::from_secs(15), "never said so");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    read.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_frozen_server_fails_the_read_within_the_configured_time() {
    let Some(file) = open("frozen-link", 256 * 1024, Duration::from_secs(2)).await else {
        return;
    };
    file.source.read_at(0, 4096).await.unwrap();
    // New connections are taken and never answered either.
    file.faults.silent_below.store(u64::MAX, Ordering::SeqCst);
    let started = Instant::now();
    let read = tokio::time::timeout(Duration::from_secs(8), file.source.read_at(4096, 4096));
    let err = read.await.expect("read hung").expect_err("nothing answers");
    let elapsed = started.elapsed();
    assert!(matches!(err, ProtocolError::Timeout(_)), "{err:?}");
    assert!(
        elapsed >= Duration::from_millis(1800) && elapsed <= Duration::from_secs(5),
        "not the configured time: {elapsed:?}"
    );

    // It answers again: the old connections stay dead, new ones work.
    let open_now = file.faults.everything_open();
    file.faults.silent_below.store(open_now, Ordering::SeqCst);
    let read = tokio::time::timeout(Duration::from_secs(8), file.source.read_at(4096, 4096));
    let data = read.await.expect("read hung").expect("read after recovery");
    assert_eq!(&data[..], &file.content[4096..8192]);
}

/// What probing and subtitle loading do: read the source with no buffer in
/// front of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_read_ends_when_reads_are_never_answered() {
    let Some(file) = open("mute-link", 256 * 1024, Duration::from_secs(1)).await else {
        return;
    };
    file.faults.swallow_reads.store(true, Ordering::SeqCst);
    let read = tokio::time::timeout(Duration::from_secs(20), file.source.read_at(0, 65536));
    let err = read
        .await
        .expect("read hung")
        .expect_err("no reply to reads");
    assert!(
        matches!(
            err,
            ProtocolError::Timeout(_) | ProtocolError::Interrupted(_)
        ),
        "{err:?}"
    );
}
