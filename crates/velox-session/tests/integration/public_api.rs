//! The public API: bad arguments and closing.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use velox_player::{MpvBridge, PlayerConfig, PlayerListener, PlayerState, PropertyFormat};
use velox_session::{OpenRequest, PlayerSession, StartAt};

struct Bridge;

impl MpvBridge for Bridge {
    fn set_option(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_property_string(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_property_bool(&self, _: &str, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn set_property_double(&self, _: &str, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn command(&self, _: &[String]) -> Result<(), String> {
        Ok(())
    }
    fn initialize(&self) -> Result<(), String> {
        Ok(())
    }
    fn observe_property(&self, _: &str, _: PropertyFormat) -> Result<(), String> {
        Ok(())
    }
    fn load_file(&self, _: &[String]) -> Result<i64, String> {
        Ok(1)
    }
    fn get_property_string(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
}

/// A listener that needs something its caller may be holding, like a
/// `runOnMainThreadBlocking` in an app.
#[derive(Default)]
struct Gated {
    calls: AtomicUsize,
    gate: Mutex<()>,
    entered: Mutex<Option<mpsc::Sender<()>>>,
}

impl PlayerListener for Gated {
    fn on_state_changed(&self, _: &PlayerState) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(entered) = self.entered.lock().unwrap().take() {
            let _ = entered.send(());
        }
        let _held = self.gate.lock().unwrap();
    }
    fn on_position_changed(&self, _: u64, _: Option<u64>, _: u64) {}
}

fn session(listener: Arc<dyn PlayerListener>) -> Arc<PlayerSession> {
    let dir = std::env::temp_dir().join(format!("velox-public-api-{}", std::process::id()));
    PlayerSession::new(Arc::new(Bridge), PlayerConfig::default(), listener, dir).unwrap()
}

fn request() -> OpenRequest {
    OpenRequest {
        file_id: None,
        title: None,
        start_at: StartAt::Beginning,
        paused: false,
    }
}

/// Contract section 8: close waits at most 5 seconds.
#[test]
fn close_returns_while_a_listener_callback_is_blocked() {
    let listener = Arc::new(Gated::default());
    let (entered_tx, entered_rx) = mpsc::channel();
    *listener.entered.lock().unwrap() = Some(entered_tx);
    let session = session(listener.clone());
    let (locked_tx, locked_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let closer = {
        let (session, listener) = (session.clone(), listener.clone());
        std::thread::spawn(move || {
            // The "main thread": holds what the callback needs, then closes.
            let held = listener.gate.lock().unwrap();
            locked_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            session.close().unwrap();
            done_tx.send(()).unwrap();
            drop(held);
        })
    };
    locked_rx.recv().unwrap();
    session.open_local("/tmp/x.mkv", request()).unwrap();
    entered_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("callback");
    release_tx.send(()).unwrap();
    let closed = done_rx.recv_timeout(Duration::from_secs(20));
    assert!(
        closed.is_ok(),
        "close() still has not returned after 20 s (deadlock with the running callback)"
    );
    closer.join().unwrap();
    // The blocked call returns now and nothing follows it.
    drop(release_tx);
    let dropped = std::time::Instant::now();
    while Arc::strong_count(&listener) > 1 && dropped.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(listener.calls.load(Ordering::SeqCst), 1);
}

#[cfg(unix)]
#[test]
fn open_fd_with_minus_one_returns_an_error() {
    let session = session(Arc::new(Gated::default()));
    let result = session.open_fd(-1, request());
    assert!(result.is_err(), "{result:?}");
}

/// A stale descriptor number must be an error, not the end of the process.
#[cfg(unix)]
#[test]
fn open_fd_with_a_closed_descriptor_returns_an_error() {
    if std::env::var_os("VELOX_FD_CHILD").is_some() {
        let session = session(Arc::new(Gated::default()));
        assert!(session.open_fd(987_654, request()).is_err());
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "public_api::open_fd_with_a_closed_descriptor_returns_an_error",
            "--nocapture",
        ])
        .env("VELOX_FD_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "child died: {:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(unix)]
#[test]
fn add_subtitle_with_fd_minus_one_returns_an_error() {
    let session = session(Arc::new(Gated::default()));
    let location = velox_session::SubtitleLocation::Fd {
        fd: -1,
        filename: Some("a.srt".into()),
    };
    let result = session.add_subtitle(location, None, None, true);
    assert!(result.is_err(), "{result:?}");
}
