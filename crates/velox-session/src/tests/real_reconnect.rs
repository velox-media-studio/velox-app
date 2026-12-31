//! The connections between the player and the local proxy can die while the
//! source is fine, as when a phone suspends the app. The player connects again
//! and nobody notices. Needs `VELOX_LIBMPV`.

#[allow(dead_code)]
#[path = "../../tests/support/real_mpv.rs"]
mod mpv;
#[allow(dead_code)]
#[path = "../../tests/user/server.rs"]
mod server;

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use velox_player::{
    MpvBridge, PlaybackStatus, PlayerConfig, PlayerEvent, PlayerListener, PlayerPlatform,
    PlayerState, PropertyValue,
};
use velox_protocol::LocalRangeProxy;

use crate::{OpenRequest, PlayerSession, SessionOptions, StartAt};
use mpv::{require_libmpv, EventSink, RealMpvBridge, TestDir};
use server::Server;

#[derive(Default)]
struct Errors(Mutex<Vec<PlayerState>>);

impl PlayerListener for Errors {
    fn on_state_changed(&self, state: &PlayerState) {
        if state.status == PlaybackStatus::Error {
            self.0.lock().unwrap().push(state.clone());
        }
    }
    fn on_position_changed(&self, _: u64, _: Option<u64>, _: u64) {}
}

struct Sink(Arc<PlayerSession>);

impl EventSink for Sink {
    fn on_event(&self, event: PlayerEvent) {
        let _ = self.0.on_event(event);
    }
    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        let _ = self.0.on_property_changed(name, value);
    }
}

/// A 60 second file behind buffers of about one megabyte, a few seconds each.
struct Playing {
    session: Arc<PlayerSession>,
    mpv: Arc<RealMpvBridge>,
    errors: Arc<Errors>,
    pump: Option<JoinHandle<()>>,
    _server: Server,
    _dir: TestDir,
}

impl Playing {
    fn start() -> Option<Self> {
        let library = require_libmpv()?;
        let dir = TestDir::new("reconnect");
        let mpv = Arc::new(RealMpvBridge::new(&library).expect("libmpv"));
        let errors = Arc::new(Errors::default());
        let mut options = SessionOptions::new(
            PlayerConfig::for_platform(PlayerPlatform::Linux),
            dir.path().join("cache"),
        );
        options.player.demuxer_max_bytes_mb = 1;
        options.read_ahead.chunk_size = 256 * 1024;
        options.read_ahead.max_cached_bytes = 1024 * 1024;
        options.read_ahead.prefetch_chunks = 2;
        let session = PlayerSession::with_options(
            Arc::clone(&mpv) as Arc<dyn MpvBridge>,
            Arc::clone(&errors) as _,
            options,
        )
        .expect("session");
        let pump = mpv.spawn_pump(Arc::new(Sink(Arc::clone(&session))));
        let server = Server::new(wav(60_000));
        let request = OpenRequest {
            file_id: Some(1),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        };
        session.open_url(&server.url(), request).expect("open");
        let playing = Self {
            session,
            mpv,
            errors,
            pump: Some(pump),
            _server: server,
            _dir: dir,
        };
        playing.plays_past(1_000);
        Some(playing)
    }

    fn proxy(&self) -> Arc<LocalRangeProxy> {
        self.session.test_proxy_arc().expect("proxy")
    }

    fn wait(&self, what: &str, done: impl Fn(&PlayerState) -> bool) -> PlayerState {
        let started = Instant::now();
        loop {
            let state = self.session.state();
            if done(&state) {
                return state;
            }
            let errors = self.errors.0.lock().unwrap();
            assert!(errors.is_empty(), "{what}: {:?}", errors.first());
            drop(errors);
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "{what}: {state:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn plays_past(&self, position_ms: u64) -> PlayerState {
        self.wait(&format!("playing past {position_ms}"), |s| {
            s.status == PlaybackStatus::Playing && !s.seeking && s.position_ms >= position_ms
        })
    }

    /// Plays on well past everything that was buffered at `position_ms`.
    fn plays_on_from(&self, position_ms: u64) {
        self.plays_past(position_ms + 15_000);
        assert!(self.errors.0.lock().unwrap().is_empty());
    }

    /// Cuts every connection and closes the listener, then listens again on
    /// the same port.
    fn suspend(&self) {
        let proxy = self.proxy();
        let port = proxy.addr();
        self.session
            .test_block_on(proxy.test_pause_listener())
            .unwrap();
        proxy.test_cut_connections();
        std::thread::sleep(Duration::from_millis(500));
        self.session.on_foreground().unwrap();
        self.session.test_settle();
        assert_eq!(proxy.addr(), port);
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        let _ = self.session.close();
        self.mpv.quit();
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

/// 192 KB a second.
fn wav(ms: u64) -> Vec<u8> {
    let data = (ms * 192) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&48_000u32.to_le_bytes());
    out.extend_from_slice(&192_000u32.to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.resize(44 + data as usize, 0);
    out
}

#[test]
fn cut_connections_while_playing_go_unnoticed() {
    let Some(playing) = Playing::start() else {
        return;
    };
    let at = playing.session.state().position_ms;
    playing.suspend();
    playing.plays_on_from(at);
}

#[test]
fn cut_connections_during_a_long_pause_go_unnoticed() {
    let Some(playing) = Playing::start() else {
        return;
    };
    playing.session.pause().unwrap();
    let at = playing
        .wait("paused", |s| s.status == PlaybackStatus::Paused)
        .position_ms;
    // Long enough for the buffers to fill and the connection to rest.
    std::thread::sleep(Duration::from_secs(2));
    playing.suspend();
    std::thread::sleep(Duration::from_secs(30));
    assert_eq!(playing.session.state().status, PlaybackStatus::Paused);
    playing.session.play().unwrap();
    playing.plays_on_from(at);
}

#[test]
fn a_proxy_on_a_new_port_carries_on() {
    let Some(playing) = Playing::start() else {
        return;
    };
    let proxy = playing.proxy();
    let port = proxy.addr();
    let at = playing.session.state().position_ms;
    playing
        .session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(port).unwrap();
    proxy.test_cut_connections();
    playing.session.on_foreground().unwrap();
    playing.session.test_settle();
    assert_ne!(proxy.addr(), port);
    playing.plays_on_from(at);
    drop(occupied);
}
