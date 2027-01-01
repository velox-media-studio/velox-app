use std::path::PathBuf;
use std::sync::Arc;

use velox_player::{
    linux_wayland_hdr_options, linux_x11_options, MpvBridge, MpvCBridge, MpvEventSink,
    PlayerConfig, PlayerEvent, PlayerListener, PlayerPlatform, PlayerState, PropertyValue,
    SeekMode,
};
use velox_session::{OpenRequest, PlayerSession, SessionOptions, StartAt};

use crate::player_surface::LinuxVideoBackend;

struct LinuxEventSink(std::sync::Weak<PlayerSession>);

impl MpvEventSink for LinuxEventSink {
    fn on_event(&self, event: PlayerEvent) {
        if let Some(session) = self.0.upgrade() {
            let _ = session.on_event(event);
        }
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        if let Some(session) = self.0.upgrade() {
            let _ = session.on_property_changed(name, value);
        }
    }
}

struct LinuxListener {
    on_state: Arc<dyn Fn(&PlayerState) + Send + Sync>,
}

impl PlayerListener for LinuxListener {
    fn on_state_changed(&self, state: &PlayerState) {
        (self.on_state)(state);
    }

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

/// Owns the direct Rust `MpvCBridge` + `PlayerSession` for the Linux GTK4 shell
/// (zero FFI overhead).
///
/// - On Wayland, configures `vo=gpu-next` + `gpu-context=waylandvk` +
///   `target-colorspace-hint=yes` (`wp_color_management_v1` BT.2020 PQ/HLG +
///   Dolby Vision Profile 5/8 RPU reshaping).
/// - On X11, configures `vo=gpu-next` + `gpu-context=x11vk` + `--wid` so
///   `libplacebo` Dolby Vision & HDR tone mapping stay active.
pub struct LinuxPlayerEngine {
    mpv: Arc<MpvCBridge>,
    session: Arc<PlayerSession>,
    _sink: Arc<LinuxEventSink>,
}

impl LinuxPlayerEngine {
    pub fn start(
        backend: LinuxVideoBackend,
        x11_wid: Option<i64>,
        cache_dir: PathBuf,
        on_state: impl Fn(&PlayerState) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let initial_wid = match backend {
            LinuxVideoBackend::X11Wid => x11_wid,
            LinuxVideoBackend::WaylandSubsurface | LinuxVideoBackend::Unknown => None,
        };
        let mpv = MpvCBridge::open_default(initial_wid, cfg!(debug_assertions))?;

        let extra_opts = match backend {
            LinuxVideoBackend::WaylandSubsurface => linux_wayland_hdr_options(),
            LinuxVideoBackend::X11Wid => linux_x11_options(),
            LinuxVideoBackend::Unknown => Vec::new(),
        };
        for (name, value, optional) in extra_opts {
            if optional {
                let _ = mpv.try_set_option(name, value);
            } else {
                mpv.set_option(name, value)
                    .map_err(|e| format!("mpv option {name}={value}: {e}"))?;
            }
        }

        let config = PlayerConfig::for_platform(PlayerPlatform::Linux);
        let options = SessionOptions::new(config, cache_dir);
        let bridge: Arc<dyn MpvBridge> = Arc::clone(&mpv) as Arc<dyn MpvBridge>;
        let listener = Arc::new(LinuxListener {
            on_state: Arc::new(on_state),
        });
        let session = PlayerSession::with_options(bridge, listener, options)
            .map_err(|e| format!("PlayerSession init failed: {e}"))?;

        let sink = Arc::new(LinuxEventSink(Arc::downgrade(&session)));
        mpv.start_event_loop(Arc::downgrade(&sink));

        Ok(Self {
            mpv,
            session,
            _sink: sink,
        })
    }

    pub fn open_local(&self, path: &str) -> Result<u64, String> {
        let candidate = PathBuf::from(path);
        let absolute = if candidate.is_absolute() {
            candidate
        } else {
            std::fs::canonicalize(&candidate).unwrap_or(candidate)
        };
        let request = OpenRequest {
            start_at: StartAt::Resume,
            ..OpenRequest::default()
        };
        self.session
            .open_local(absolute, request)
            .map_err(|e| e.to_string())
    }

    pub fn toggle_pause(&self) {
        let _ = self.session.toggle_play_pause();
    }

    pub fn seek_relative_ms(&self, delta_ms: i64) {
        let _ = self.session.seek_relative(delta_ms, SeekMode::Fast);
    }

    /// Reads `(wl_display, wl_surface)` when running on the Wayland subsurface
    /// patched `libmpv` from `velox-mpv-builds`.
    #[allow(dead_code)]
    pub fn wayland_handles(&self) -> Option<(i64, i64)> {
        self.mpv.wayland_handles().ok()
    }

    pub fn shutdown(&self) {
        let _ = self.session.close();
        self.mpv.terminate();
    }
}

impl Drop for LinuxPlayerEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}
