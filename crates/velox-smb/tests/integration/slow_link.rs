//! A real server behind a relay that goes silent, resets, or crawls.

use crate::common;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
    /// Until then CREATE and READ requests are held back, as by a disk that
    /// has to spin up. Signing in and ECHO are answered as usual.
    asleep_until: Mutex<Option<tokio::time::Instant>>,
    held: AtomicU64,
}

impl Faults {
    fn everything_open(&self) -> u64 {
        self.accepted.load(Ordering::SeqCst)
    }

    fn sleep_for(&self, time: Duration) {
        *self.asleep_until.lock().unwrap() = Some(tokio::time::Instant::now() + time);
    }
}

/// Carries requests to the server one message at a time, holding back those
/// that need a sleeping disk.
async fn carry_requests(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    faults: Arc<Faults>,
    number: u64,
) {
    const CREATE: u16 = 5;
    const READ: u16 = 8;
    let (send, mut queued) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        while let Some(message) = queued.recv().await {
            if to.write_all(&message).await.is_err() {
                return;
            }
        }
    });
    let mut pending = Vec::new();
    let mut buf = vec![0u8; 8 * 1024];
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
        pending.extend_from_slice(&buf[..n]);
        while pending.len() >= 4 {
            let length = u32::from_be_bytes([0, pending[1], pending[2], pending[3]]) as usize;
            if pending.len() < 4 + length {
                break;
            }
            let message: Vec<u8> = pending.drain(..4 + length).collect();
            // The command sits 12 bytes into the SMB2 header.
            let command = (message.len() >= 18 && &message[4..8] == b"\xfeSMB")
                .then(|| u16::from_le_bytes([message[16], message[17]]));
            let wake = *faults.asleep_until.lock().unwrap();
            match wake {
                Some(wake)
                    if matches!(command, Some(CREATE | READ))
                        && tokio::time::Instant::now() < wake =>
                {
                    faults.held.fetch_add(1, Ordering::SeqCst);
                    let send = send.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep_until(wake).await;
                        let _ = send.send(message);
                    });
                }
                _ => {
                    let _ = send.send(message);
                }
            }
        }
    }
}

async fn carry_replies(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    faults: Arc<Faults>,
    number: u64,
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
        swallowing |= n >= 4096 && faults.swallow_reads.load(Ordering::SeqCst);
        if swallowing {
            continue;
        }
        let rate = faults.rate.load(Ordering::SeqCst);
        if rate > 0 {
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
            tokio::spawn(carry_requests(
                client_read,
                server_write,
                shared.clone(),
                number,
            ));
            tokio::spawn(carry_replies(
                server_read,
                client_write,
                shared.clone(),
                number,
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

const SPIN_UP: Duration = Duration::from_secs(15);

/// Watches for the source ever saying that the server cannot be reached.
fn watch_unreachable(source: &Arc<dyn MediaSource>) -> Arc<AtomicBool> {
    let said = Arc::new(AtomicBool::new(false));
    let (source, seen) = (Arc::clone(source), Arc::clone(&said));
    tokio::spawn(async move {
        loop {
            seen.fetch_or(source.is_unreachable(), Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    said
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_file_waits_for_a_sleeping_disk() {
    let Some(file) = open("asleep-reading", 256 * 1024, Duration::from_secs(10)).await else {
        return;
    };
    file.source.read_at(0, 4096).await.unwrap();
    let said_unreachable = watch_unreachable(&file.source);
    file.faults.sleep_for(SPIN_UP);
    let started = Instant::now();
    let data = file.source.read_at(4096, 65536).await.unwrap();
    assert!(started.elapsed() >= SPIN_UP - Duration::from_secs(1));
    assert!(file.faults.held.load(Ordering::SeqCst) > 0);
    assert_eq!(&data[..], &file.content[4096..4096 + 65536]);
    assert!(!said_unreachable.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_opens_once_a_sleeping_disk_has_spun_up() {
    let Some(env) = TestEnv::load() else {
        return;
    };
    let path = "rw/asleep-opening.bin";
    let content: Vec<u8> = (0..256 * 1024).map(|i| (i * 37 % 251) as u8).collect();
    let _ = delete_file_via_smb(&env, env.port, path).await;
    write_file_via_smb(&env, env.port, path, &content)
        .await
        .expect("seed file");
    let (port, faults) = relay((env.host.clone(), env.port)).await;
    let fs = env.fs(port, MAIN_SHARE, env.auth(), "", Duration::from_secs(10));
    faults.sleep_for(SPIN_UP);
    let started = Instant::now();
    let source = fs.open(path).await.expect("open a sleeping file");
    let said_unreachable = watch_unreachable(&source);
    let data = source.read_at(0, 65536).await.unwrap();
    assert!(started.elapsed() >= SPIN_UP - Duration::from_secs(1));
    assert!(faults.held.load(Ordering::SeqCst) > 0);
    assert_eq!(&data[..], &content[..65536]);
    assert!(!said_unreachable.load(Ordering::SeqCst));
}
