//! The connections between the player and the local proxy can die while the
//! source is fine, as when a phone suspends the app. It may take the proxy's
//! listener with them. Playback carries on and the next file opens. Needs
//! `VELOX_LIBMPV`.

#[allow(dead_code)]
#[path = "../../tests/support/real_mpv.rs"]
mod mpv;
#[allow(dead_code)]
#[path = "../../tests/user/server.rs"]
mod server;

use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicUsize, Ordering};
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
struct Errors(Mutex<Vec<PlayerState>>, AtomicUsize);

impl PlayerListener for Errors {
    fn on_state_changed(&self, state: &PlayerState) {
        if state.status == PlaybackStatus::Loading {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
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
    server: Server,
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
            server,
            _dir: dir,
        };
        playing.plays_past(1_000);
        Some(playing)
    }

    fn open(&self) {
        let request = OpenRequest {
            file_id: Some(2),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        };
        self.session
            .open_url(&self.server.url(), request)
            .expect("open");
        self.plays_past(1_000);
    }

    fn loads(&self) -> usize {
        self.errors.1.load(Ordering::SeqCst)
    }

    /// Takes the sockets away as a system does to a suspended app: the app's
    /// side of them stays open and is of no use any more.
    fn reclaim(&self, how: Reclaim) {
        let port = self.proxy().addr().port();
        let null = std::fs::File::open("/dev/null").expect("null");
        let sockets = sockets_of(port);
        assert!(sockets.iter().any(|&(_, listening)| listening));
        for (fd, listening) in sockets {
            // Only sockets of this proxy, and each stays owned by its holder.
            match how {
                Reclaim::Replaced if listening => unsafe {
                    assert_eq!(libc::dup2(null.as_raw_fd(), fd), fd);
                },
                _ => unsafe {
                    libc::shutdown(fd, libc::SHUT_RDWR);
                },
            }
        }
        // The connections to the source go the same way.
        let url = self.server.url();
        let port: u16 = url
            .split(['/', ':'])
            .find_map(|part| part.parse().ok())
            .expect("server port");
        for (fd, _) in sockets_of(port) {
            if port_of(fd, libc::getpeername) == Some(port) {
                unsafe {
                    libc::shutdown(fd, libc::SHUT_RDWR);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    fn foreground(&self) {
        self.session.on_foreground().unwrap();
        self.session.test_settle();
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

#[derive(Clone, Copy)]
enum Reclaim {
    /// Every socket is shut down.
    Shut,
    /// The listener's descriptor no longer is a socket, so `accept` never says
    /// a word about it.
    Replaced,
}

/// The port at one end of an IPv4 socket, `getsockname` or `getpeername`.
fn port_of(
    fd: i32,
    call: unsafe extern "C" fn(
        libc::c_int,
        *mut libc::sockaddr,
        *mut libc::socklen_t,
    ) -> libc::c_int,
) -> Option<u16> {
    let mut address: libc::sockaddr_in = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of_val(&address) as libc::socklen_t;
    let done = unsafe { call(fd, std::ptr::addr_of_mut!(address).cast(), &mut len) };
    (done == 0 && i32::from(address.sin_family) == libc::AF_INET)
        .then(|| u16::from_be(address.sin_port))
}

/// The sockets of this process that listen on `port` or talk to it, and which
/// of them listen.
fn sockets_of(port: u16) -> Vec<(i32, bool)> {
    // A listener is bound to the port and has no peer. Not every system tells
    // that through `SO_ACCEPTCONN`.
    (3..4096)
        .filter_map(|fd| {
            let local = port_of(fd, libc::getsockname);
            let peer = port_of(fd, libc::getpeername);
            let listening = local == Some(port) && peer.is_none();
            (local == Some(port) || peer == Some(port)).then_some((fd, listening))
        })
        .collect()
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

#[test]
fn a_file_opens_after_the_sockets_were_shut_while_nothing_played() {
    let Some(playing) = Playing::start() else {
        return;
    };
    playing.session.stop().unwrap();
    playing.session.test_settle();
    playing.reclaim(Reclaim::Shut);
    // No word about coming back to the foreground.
    playing.open();
}

#[test]
fn playback_carries_on_after_the_sockets_were_shut() {
    let Some(playing) = Playing::start() else {
        return;
    };
    let at = playing.session.state().position_ms;
    playing.reclaim(Reclaim::Shut);
    playing.foreground();
    playing.plays_on_from(at);
}

#[test]
fn a_pause_is_kept_after_the_sockets_were_shut() {
    let Some(playing) = Playing::start() else {
        return;
    };
    playing.plays_past(5_000);
    playing.session.set_speed(1.25).unwrap();
    playing.session.pause().unwrap();
    let at = playing
        .wait("paused", |s| s.status == PlaybackStatus::Paused)
        .position_ms;
    std::thread::sleep(Duration::from_secs(2));
    playing.reclaim(Reclaim::Shut);
    playing.foreground();
    let state = playing.wait("loaded again", |s| {
        s.status == PlaybackStatus::Paused && !s.seeking
    });
    assert!(state.position_ms.abs_diff(at) < 1_500, "{at} {state:?}");
    assert_eq!(state.speed, 1.25);
    playing.session.play().unwrap();
    playing.plays_on_from(at);
}

#[test]
fn a_file_opens_after_the_sockets_were_replaced_while_nothing_played() {
    let Some(playing) = Playing::start() else {
        return;
    };
    playing.session.stop().unwrap();
    playing.session.test_settle();
    playing.reclaim(Reclaim::Replaced);
    // No word about coming back to the foreground.
    playing.open();
}

#[test]
fn playback_carries_on_after_the_sockets_were_replaced() {
    let Some(playing) = Playing::start() else {
        return;
    };
    let at = playing.session.state().position_ms;
    playing.reclaim(Reclaim::Replaced);
    playing.foreground();
    playing.plays_on_from(at);
}

#[test]
fn a_pause_is_kept_after_the_sockets_were_replaced() {
    let Some(playing) = Playing::start() else {
        return;
    };
    playing.plays_past(5_000);
    playing.session.set_speed(1.25).unwrap();
    playing.session.pause().unwrap();
    let at = playing
        .wait("paused", |s| s.status == PlaybackStatus::Paused)
        .position_ms;
    std::thread::sleep(Duration::from_secs(2));
    playing.reclaim(Reclaim::Replaced);
    playing.foreground();
    let state = playing.wait("loaded again", |s| {
        s.status == PlaybackStatus::Paused && !s.seeking
    });
    assert!(state.position_ms.abs_diff(at) < 1_500, "{at} {state:?}");
    assert_eq!(state.speed, 1.25);
    playing.session.play().unwrap();
    playing.plays_on_from(at);
}

#[test]
fn coming_back_rebuilds_the_listener_with_nothing_playing() {
    let Some(playing) = Playing::start() else {
        return;
    };
    playing.session.stop().unwrap();
    playing.session.test_settle();
    playing.reclaim(Reclaim::Replaced);
    let address = playing.proxy().addr();
    assert!(std::net::TcpStream::connect(address).is_err());
    playing.foreground();
    assert_eq!(playing.proxy().addr(), address);
    std::net::TcpStream::connect(address).expect("listening");
}

#[test]
fn coming_back_to_a_sound_listener_loads_nothing_again() {
    let Some(playing) = Playing::start() else {
        return;
    };
    let loads = playing.loads();
    let at = playing.session.state().position_ms;
    for _ in 0..20 {
        playing.session.on_background().unwrap();
        playing.foreground();
    }
    playing.plays_past(at + 2_000);
    assert_eq!(playing.loads(), loads);
}

/// What the check before opening adds. Run with `--nocapture` to see it.
#[test]
fn checking_a_sound_listener_is_quick() {
    let Some(playing) = Playing::start() else {
        return;
    };
    let proxy = playing.proxy();
    let mut took: Vec<Duration> = (0..200)
        .map(|_| {
            let started = Instant::now();
            playing.session.test_block_on(proxy.ensure_alive()).unwrap();
            started.elapsed()
        })
        .collect();
    took.sort();
    println!(
        "ensure_alive: median {:?}, worst {:?}",
        took[100], took[199]
    );
    assert!(took[100] < Duration::from_millis(50));
}
