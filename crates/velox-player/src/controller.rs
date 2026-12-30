//! Playback controller: drives `libmpv` through [`MpvBridge`], derives the
//! public state, and notifies [`PlayerListener`] without holding any locks.

use crate::config::PlayerConfig;
use crate::state::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use thiserror::Error;

/// Property format requested when observing an mpv property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropertyFormat {
    Flag,
    Int64,
    Double,
    String,
}

/// Value delivered by `on_property_changed`.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    /// mpv reported the property as unavailable (`MPV_FORMAT_NONE`).
    Unavailable,
    Flag(bool),
    Int64(i64),
    Double(f64),
    Text(String),
}

/// Reason attached to `MPV_EVENT_END_FILE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndFileReason {
    Eof,
    Stop,
    Quit,
    Error,
    Redirect,
    Unknown,
}

/// Raw mpv events forwarded by the native bridge.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerEvent {
    StartFile {
        entry_id: i64,
    },
    FileLoaded,
    Seek,
    PlaybackRestart,
    EndFile {
        entry_id: i64,
        reason: EndFileReason,
        error_code: i64,
    },
    Shutdown,
}

/// Seek precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SeekMode {
    /// Jump to the nearest keyframe. Intended for dragging.
    Fast,
    /// Frame-accurate seek. Intended for release/commit.
    Exact,
}

/// Parameters for opening a media URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadRequest {
    pub url: String,
    /// Optional start position in milliseconds.
    pub start_position_ms: Option<u64>,
    /// Start the new file paused (`pause=yes` in `loadfile` options).
    pub paused: bool,
}

/// Bridge to a platform-native `libmpv` handle.
///
/// Methods may be called from any thread and must be thread-safe. Calls can
/// block while talking to mpv, so the controller never holds a lock while
/// invoking them. A failed call returns an error string; the caller keeps its
/// last known state unless documented otherwise.
pub trait MpvBridge: Send + Sync {
    /// Sets an option before initialization.
    fn set_option(&self, name: &str, value: &str) -> Result<(), String>;
    /// Sets a string property after initialization.
    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String>;
    /// Sets a boolean property after initialization.
    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String>;
    /// Sets a double property after initialization.
    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String>;
    /// Runs an mpv command.
    fn command(&self, args: &[String]) -> Result<(), String>;
    /// Calls `mpv_initialize` on the native handle.
    fn initialize(&self) -> Result<(), String>;
    /// Registers a property observation after initialization.
    fn observe_property(&self, name: &str, format: PropertyFormat) -> Result<(), String>;
    /// Runs `loadfile` and returns the new `playlist_entry_id`.
    fn load_file(&self, args: &[String]) -> Result<i64, String>;
    /// Reads a property as a string for the information panel.
    fn get_property_string(&self, name: &str) -> Result<Option<String>, String>;
}

/// Listener for player updates.
///
/// Callbacks are serialized: notifications are queued under the controller
/// lock and drained by whichever thread is currently dispatching. No controller
/// lock is held while a callback runs, so callbacks may immediately call
/// controls such as `pause` or `load`; those calls enqueue further notifications
/// and return without nesting callbacks. Callbacks must not block indefinitely.
pub trait PlayerListener: Send + Sync {
    /// Called when anything other than position/buffer changed.
    fn on_state_changed(&self, state: &PlayerState);
    /// Called at most once every 250 ms, plus immediately on seek completion and
    /// pause changes.
    /// `open_id` identifies the explicit open that produced this position.
    fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64);
}

/// Controller error.
#[derive(Debug, Error)]
pub enum PlayerError {
    /// The native bridge rejected a call. The previous controller state is
    /// kept unless the failing operation documents a failed state.
    #[error("mpv bridge error: {0}")]
    Bridge(String),
    /// The operation is not valid in the current state.
    #[error("invalid player state: {0}")]
    InvalidState(String),
    /// An invalid argument was supplied.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

/// Properties observed after `initialize`, in registration order.
pub const OBSERVED_PROPERTIES: &[(&str, PropertyFormat)] = &[
    ("pause", PropertyFormat::Flag),
    ("eof-reached", PropertyFormat::Flag),
    ("paused-for-cache", PropertyFormat::Flag),
    ("seekable", PropertyFormat::Flag),
    ("mute", PropertyFormat::Flag),
    ("duration", PropertyFormat::Double),
    ("time-pos", PropertyFormat::Double),
    ("demuxer-cache-time", PropertyFormat::Double),
    ("container-fps", PropertyFormat::Double),
    ("audio-delay", PropertyFormat::Double),
    ("sub-delay", PropertyFormat::Double),
    ("volume", PropertyFormat::Double),
    ("speed", PropertyFormat::Double),
    ("chapter", PropertyFormat::Int64),
    ("track-list", PropertyFormat::String),
    ("chapter-list", PropertyFormat::String),
    ("video-params", PropertyFormat::String),
    ("media-title", PropertyFormat::String),
    ("hwdec-current", PropertyFormat::String),
];

struct Inner {
    raw: RawPlayerState,
    /// StartFile/EndFile events with an entry ID at or below this floor are stale.
    entry_floor: i64,
    /// Highest playlist entry ID observed so far (events or load results).
    max_entry_id: i64,
    /// Most recent accepted StartFile entry ID.
    last_start_entry_id: Option<i64>,
    /// Monotonic seek request number and the number observed when Seek arrived.
    seek_seq: u64,
    seek_started_seq: u64,
    seek_issued_at: Option<Instant>,
    last_emitted_state: Option<PlayerState>,
    last_position_emit: Option<Instant>,
    last_emitted_progress: Option<(u64, Option<u64>)>,
    notifications: VecDeque<Notification>,
    dispatching: bool,
}

enum Notification {
    State(Box<PlayerState>),
    Position(u64, Option<u64>, u64),
}

fn has_current_entry(inner: &Inner) -> bool {
    inner
        .last_start_entry_id
        .map(|entry_id| entry_id > inner.entry_floor)
        .unwrap_or(false)
}

/// Lightweight playback snapshot without track or chapter lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackSnapshot {
    pub status: PlaybackStatus,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub paused: bool,
    pub seeking: bool,
    /// Identifier of the current open, or zero when nothing is open.
    pub open_id: u64,
}

/// Stateful playback controller.
///
/// All public methods are thread-safe. Control methods never hold internal
/// locks while calling the bridge or the listener; they are safe to call from
/// inside a listener callback.
pub struct PlaybackController {
    bridge: Arc<dyn MpvBridge>,
    listener: Arc<dyn PlayerListener>,
    config: Mutex<PlayerConfig>,
    inner: Mutex<Inner>,
    #[cfg(test)]
    after_drain_hook: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl PlaybackController {
    /// Creates a controller and initializes the bridge.
    ///
    /// Order is fixed by Rust: apply options, call `initialize`, then register
    /// observed properties. Can be called from any thread and blocks while the
    /// bridge executes those calls. On error no controller is returned and the
    /// bridge may be partially initialized.
    pub fn new(
        bridge: Arc<dyn MpvBridge>,
        config: PlayerConfig,
        listener: Arc<dyn PlayerListener>,
    ) -> Result<Self, PlayerError> {
        for (name, value) in config.to_mpv_options() {
            bridge
                .set_option(&name, &value)
                .map_err(PlayerError::Bridge)?;
        }
        bridge.initialize().map_err(PlayerError::Bridge)?;
        for &(name, format) in OBSERVED_PROPERTIES {
            bridge
                .observe_property(name, format)
                .map_err(PlayerError::Bridge)?;
        }
        let initial_state = PlayerState::default();
        Ok(Self {
            bridge,
            listener,
            config: Mutex::new(config),
            inner: Mutex::new(Inner {
                raw: RawPlayerState::default(),
                entry_floor: 0,
                max_entry_id: 0,
                last_start_entry_id: None,
                seek_seq: 0,
                seek_started_seq: 0,
                seek_issued_at: None,
                last_emitted_state: Some(initial_state),
                last_position_emit: None,
                last_emitted_progress: Some((0, None)),
                notifications: VecDeque::new(),
                dispatching: false,
            }),
            #[cfg(test)]
            after_drain_hook: Mutex::new(None),
        })
    }

    fn lock_inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_config(&self) -> MutexGuard<'_, PlayerConfig> {
        self.config
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn drain_notifications(&self) {
        /// Resets `dispatching` when a listener panics.
        struct DispatchGuard<'a> {
            controller: &'a PlaybackController,
            active: bool,
        }
        impl Drop for DispatchGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    self.controller.lock_inner().dispatching = false;
                }
            }
        }

        let mut guard = DispatchGuard {
            controller: self,
            active: true,
        };
        loop {
            let next = {
                let mut inner = self.lock_inner();
                match inner.notifications.pop_front() {
                    Some(notification) => Some(notification),
                    None => {
                        inner.dispatching = false;
                        guard.active = false;
                        None
                    }
                }
            };
            let Some(notification) = next else {
                break;
            };
            match notification {
                Notification::State(state) => self.listener.on_state_changed(&state),
                Notification::Position(position_ms, buffered_ms, open_id) => {
                    self.listener
                        .on_position_changed(position_ms, buffered_ms, open_id);
                }
            }
        }
        #[cfg(test)]
        {
            let hook = self
                .after_drain_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(hook) = hook {
                hook();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_after_drain_hook(&self, hook: Option<Box<dyn Fn() + Send>>) {
        *self
            .after_drain_hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook;
    }

    /// Returns the current public state. Non-blocking; takes the internal lock.
    pub fn state(&self) -> Result<PlayerState, PlayerError> {
        let inner = self.lock_inner();
        Ok(derive_state(&inner.raw))
    }

    /// Returns a lightweight snapshot without cloning tracks or chapters.
    pub fn snapshot(&self) -> Result<PlaybackSnapshot, PlayerError> {
        let inner = self.lock_inner();
        Ok(snapshot_state(&inner.raw))
    }

    /// Ignores events still to arrive for the entry loaded so far. Call it
    /// before replacing that entry when work between the two must not see them.
    pub fn discard_pending_events(&self) {
        let mut inner = self.lock_inner();
        inner.entry_floor = inner.entry_floor.max(inner.max_entry_id);
    }

    /// Reads the current `track-list` directly from mpv without using the cache.
    pub fn read_track_list(&self) -> Result<Vec<MediaTrack>, PlayerError> {
        match self
            .bridge
            .get_property_string("track-list")
            .map_err(PlayerError::Bridge)?
        {
            Some(text) => Ok(parse_track_list(&text).unwrap_or_default()),
            None => Ok(Vec::new()),
        }
    }

    /// Updates the remote source connection state and notifies listeners.
    ///
    /// Thread-safe and non-blocking; listener callbacks run on the calling
    /// thread after the internal lock is released.
    pub fn set_connection(&self, connection: ConnectionState) -> Result<(), PlayerError> {
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.connection = connection;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Updates the connection state only while `open_id` is still the current
    /// open and `still_current` returns true. Returns whether it was applied.
    ///
    /// `still_current` runs under the controller lock, so it must not call back
    /// into this controller. Thread-safe and non-blocking; listener callbacks
    /// run on the calling thread after the internal lock is released.
    pub fn set_connection_if(
        &self,
        open_id: u64,
        connection: ConnectionState,
        still_current: impl FnOnce() -> bool,
    ) -> bool {
        let should_dispatch = {
            let mut inner = self.lock_inner();
            if inner.raw.open_id != open_id || !still_current() {
                return false;
            }
            inner.raw.connection = connection;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        true
    }

    /// Reads an arbitrary property for the information panel.
    ///
    /// Thread-safe and does not hold locks while calling the bridge; may block
    /// in the native bridge. Returns `Ok(None)` when mpv reports the property
    /// unavailable.
    pub fn get_property_string(&self, name: &str) -> Result<Option<String>, PlayerError> {
        self.bridge
            .get_property_string(name)
            .map_err(PlayerError::Bridge)
    }

    /// Applies a new configuration after initialization using property writes.
    ///
    /// Thread-safe; blocks while calling the bridge for each option. On error
    /// some options may already have been applied and the stored configuration
    /// is left unchanged.
    pub fn update_config(&self, config: PlayerConfig) -> Result<(), PlayerError> {
        let previous = self.lock_config().to_mpv_options();
        let options = config.to_mpv_options();
        for (name, value) in options {
            if previous.get(&name) == Some(&value) {
                continue;
            }
            self.bridge
                .set_property_string(&name, &value)
                .map_err(PlayerError::Bridge)?;
        }
        *self.lock_config() = config;
        Ok(())
    }

    /// Loads a URL with `replace`. The optional `start` and `pause=yes/no`
    /// options travel in the fourth `loadfile` argument so they only affect
    /// this file.
    ///
    /// Thread-safe; blocks during the bridge's `load_file` call. On bridge
    /// failure the state becomes `Error(Other)` and an error is returned.
    pub fn load(&self, request: &LoadRequest) -> Result<(), PlayerError> {
        let open_id = self.lock_inner().raw.open_id;
        self.load_with_options(request, &[], open_id)
    }

    /// Loads a URL with extra single-file `loadfile` options such as `aid` or
    /// `audio-delay`. Options only apply to this file. `open_id` is attached
    /// to every state and position published for it.
    pub fn load_with_options(
        &self,
        request: &LoadRequest,
        extra_options: &[(String, String)],
        open_id: u64,
    ) -> Result<(), PlayerError> {
        let start = request.start_position_ms;
        let mut options = String::new();
        if let Some(position_ms) = start {
            options.push_str(&format!("start={:.3},", position_ms as f64 / 1000.0));
        }
        for (key, value) in extra_options {
            options.push_str(&format!("{key}={value},"));
        }
        options.push_str(if request.paused {
            "pause=yes"
        } else {
            "pause=no"
        });
        options = options.trim_end_matches(',').to_string();
        // Preserve existing formatting for the standard start/pause options.
        if start.is_none() && extra_options.is_empty() {
            options = if request.paused {
                "pause=yes".into()
            } else {
                "pause=no".into()
            };
        }
        let args = vec![
            "loadfile".to_string(),
            request.url.clone(),
            "replace".to_string(),
            "-1".to_string(),
            options,
        ];

        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.entry_floor = inner.max_entry_id;
            inner.seek_issued_at = None;
            inner
                .raw
                .begin_load(&request.url, start, request.paused, open_id);
            notifications_for(&mut inner, true)
        };
        if should_dispatch {
            self.drain_notifications();
        }

        match self.bridge.load_file(&args) {
            Ok(entry_id) => {
                let should_dispatch = {
                    let mut inner = self.lock_inner();
                    if entry_id > inner.max_entry_id {
                        inner.max_entry_id = entry_id;
                    }
                    if inner.raw.phase == PlaybackPhase::Idle && entry_id > inner.entry_floor {
                        inner.entry_floor = entry_id;
                    }
                    notifications_for(&mut inner, false)
                };
                if should_dispatch {
                    self.drain_notifications();
                }
                Ok(())
            }
            Err(message) => {
                let should_dispatch = {
                    let mut inner = self.lock_inner();
                    inner.raw.phase = PlaybackPhase::Failed;
                    inner.raw.error = Some(PlayerErrorInfo {
                        kind: PlayerErrorKind::Other,
                        code: 0,
                        message: message.clone(),
                    });
                    notifications_for(&mut inner, false)
                };
                if should_dispatch {
                    self.drain_notifications();
                }
                Err(PlayerError::Bridge(message))
            }
        }
    }

    /// Reopens the current URL at the current displayed position.
    ///
    /// Thread-safe; blocks like [`Self::load`]. Returns `InvalidState` when no
    /// file is loaded and `Bridge` when reopening fails.
    pub fn retry(&self) -> Result<(), PlayerError> {
        let (url, position_ms, paused) = {
            let inner = self.lock_inner();
            let state = derive_state(&inner.raw);
            let Some(url) = state.current_url.clone() else {
                return Err(PlayerError::InvalidState("no current URL to retry".into()));
            };
            (url, state.position_ms, state.paused)
        };
        self.load(&LoadRequest {
            url,
            start_position_ms: Some(position_ms),
            paused,
        })
    }

    /// Stops playback and returns to `Idle`.
    ///
    /// Thread-safe; blocks on the bridge command. On bridge failure state is
    /// unchanged and an error is returned.
    pub fn stop(&self) -> Result<(), PlayerError> {
        self.bridge
            .command(&["stop".to_string()])
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            let raised_floor = inner
                .max_entry_id
                .max(inner.last_start_entry_id.unwrap_or(0));
            if raised_floor > inner.entry_floor {
                inner.entry_floor = raised_floor;
            }
            inner.seek_issued_at = None;
            inner.raw.phase = PlaybackPhase::Idle;
            inner.raw.current_url = None;
            inner.raw.open_id = 0;
            inner.raw.eof_reached = false;
            inner.raw.paused = false;
            inner.raw.seeking = false;
            inner.raw.pending_seek_ms = None;
            inner.raw.error = None;
            notifications_for(&mut inner, true)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Starts/resumes playback. When the file ended, seeks to the beginning
    /// before resuming.
    ///
    /// Thread-safe; blocks on bridge calls. On bridge failure state is
    /// unchanged.
    pub fn play(&self) -> Result<(), PlayerError> {
        let at_end = {
            let inner = self.lock_inner();
            derive_state(&inner.raw).status == PlaybackStatus::Ended
        };
        if at_end {
            self.seek_to(0, SeekMode::Exact)?;
        }
        self.set_pause_property(false, true)
    }

    /// Pauses playback.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged.
    pub fn pause(&self) -> Result<(), PlayerError> {
        self.set_pause_property(true, true)
    }

    /// Toggles pause using the mpv `pause` boolean, independent of playback
    /// status (so it also works while loading or buffering). When playback has
    /// ended, it restarts from the beginning instead.
    ///
    /// Thread-safe; blocks on the bridge property write or seek command. On
    /// failure state is unchanged.
    pub fn toggle_play_pause(&self) -> Result<(), PlayerError> {
        let state = self
            .state()
            .map_err(|e| PlayerError::InvalidState(e.to_string()))?;
        if state.paused || state.status == PlaybackStatus::Ended {
            self.play()
        } else {
            self.pause()
        }
    }

    fn set_pause_property(&self, paused: bool, force_position: bool) -> Result<(), PlayerError> {
        self.bridge
            .set_property_bool("pause", paused)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.paused = paused;
            if !paused {
                inner.raw.eof_reached = false;
            }
            notifications_for(&mut inner, force_position)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Seeks to an absolute position in milliseconds.
    ///
    /// `Fast` uses keyframes for dragging; `Exact` is frame accurate. Until
    /// `PlaybackRestart` arrives the state keeps displaying the target
    /// position. Thread-safe; blocks on the bridge command. On failure the
    /// pending seek is cancelled and state is unchanged.
    pub fn seek_to(&self, position_ms: u64, mode: SeekMode) -> Result<(), PlayerError> {
        let flags = match mode {
            SeekMode::Fast => "absolute+keyframes",
            SeekMode::Exact => "absolute+exact",
        };
        let args = vec![
            "seek".to_string(),
            format!("{:.3}", position_ms as f64 / 1000.0),
            flags.to_string(),
        ];
        self.issue_seek(args, position_ms)
    }

    /// Seeks relative to the current displayed position.
    ///
    /// Thread-safe; blocks on the bridge command. Negative deltas seek
    /// backwards. On failure pending seek state is cancelled.
    pub fn seek_relative(&self, delta_ms: i64, mode: SeekMode) -> Result<(), PlayerError> {
        let flags = match mode {
            SeekMode::Fast => "relative+keyframes",
            SeekMode::Exact => "relative+exact",
        };
        let target = {
            let inner = self.lock_inner();
            let state = derive_state(&inner.raw);
            let current = state.position_ms;
            let target = if delta_ms >= 0 {
                current.saturating_add(delta_ms as u64)
            } else {
                current.saturating_sub(delta_ms.unsigned_abs())
            };
            match state.duration_ms {
                Some(duration) => target.min(duration),
                None => target,
            }
        };
        let args = vec![
            "seek".to_string(),
            format!("{:.3}", delta_ms as f64 / 1000.0),
            flags.to_string(),
        ];
        self.issue_seek(args, target)
    }

    fn issue_seek(&self, args: Vec<String>, target_ms: u64) -> Result<(), PlayerError> {
        let (
            previous_pending,
            previous_seeking,
            previous_eof,
            previous_started,
            previous_issued,
            base_seq,
        ) = {
            let mut inner = self.lock_inner();
            if !inner.raw.seekable {
                return Err(PlayerError::InvalidState(
                    "stream is not seekable".to_string(),
                ));
            }
            let previous = (
                inner.raw.pending_seek_ms,
                inner.raw.seeking,
                inner.raw.eof_reached,
                inner.seek_started_seq,
                inner.seek_issued_at,
                inner.seek_seq,
            );
            inner.seek_seq = inner.seek_seq.wrapping_add(1);
            inner.seek_issued_at = Some(Instant::now());
            inner.raw.pending_seek_ms = Some(target_ms);
            inner.raw.seeking = true;
            inner.raw.eof_reached = false;
            previous
        };
        match self.bridge.command(&args) {
            Ok(()) => {
                let should_dispatch = {
                    let mut inner = self.lock_inner();
                    inner.seek_issued_at = Some(Instant::now());
                    notifications_for(&mut inner, true)
                };
                if should_dispatch {
                    self.drain_notifications();
                }
                Ok(())
            }
            Err(message) => {
                let mut inner = self.lock_inner();
                inner.raw.pending_seek_ms = previous_pending;
                inner.raw.seeking = previous_seeking;
                inner.raw.eof_reached = previous_eof;
                inner.seek_started_seq = previous_started;
                inner.seek_seq = base_seq;
                inner.seek_issued_at = previous_issued;
                Err(PlayerError::Bridge(message))
            }
        }
    }

    /// Sets playback speed, clamped to 0.25..=4.0.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged.
    pub fn set_speed(&self, speed: f64) -> Result<(), PlayerError> {
        if !speed.is_finite() {
            return Err(PlayerError::InvalidArgument("speed must be finite".into()));
        }
        let speed = speed.clamp(0.25, 4.0);
        self.bridge
            .set_property_double("speed", speed)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.speed = speed;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Sets volume, clamped to 0.0..=130.0.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged.
    pub fn set_volume(&self, volume: f64) -> Result<(), PlayerError> {
        if !volume.is_finite() {
            return Err(PlayerError::InvalidArgument("volume must be finite".into()));
        }
        let volume = volume.clamp(0.0, 130.0);
        self.bridge
            .set_property_double("volume", volume)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.volume = volume;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Sets mute state.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged.
    pub fn set_muted(&self, muted: bool) -> Result<(), PlayerError> {
        self.bridge
            .set_property_bool("mute", muted)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.muted = muted;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Selects an audio track by mpv track ID.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged and an error is returned.
    pub fn select_audio_track(&self, track_id: i64) -> Result<(), PlayerError> {
        self.bridge
            .set_property_string("aid", &track_id.to_string())
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            for track in &mut inner.raw.tracks {
                if track.track_type == TrackType::Audio {
                    track.is_selected = track.id == track_id;
                }
            }
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Selects the primary subtitle track, or disables subtitles with `None`.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged and an error is returned.
    pub fn select_subtitle_track(&self, track_id: Option<i64>) -> Result<(), PlayerError> {
        let value = track_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "no".to_string());
        self.bridge
            .set_property_string("sid", &value)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            for track in &mut inner.raw.tracks {
                if track.track_type != TrackType::Subtitle {
                    continue;
                }
                if Some(track.id) == track_id {
                    track.is_selected = true;
                    track.subtitle_role = Some(SubtitleRole::Primary);
                } else if track.subtitle_role != Some(SubtitleRole::Secondary) {
                    track.is_selected = false;
                    track.subtitle_role = None;
                }
            }
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Selects the secondary subtitle track, or disables it with `None`.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged and an error is returned.
    pub fn select_secondary_subtitle(&self, track_id: Option<i64>) -> Result<(), PlayerError> {
        let value = track_id
            .map(|id| id.to_string())
            .unwrap_or_else(|| "no".to_string());
        self.bridge
            .set_property_string("secondary-sid", &value)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            for track in &mut inner.raw.tracks {
                if track.track_type != TrackType::Subtitle {
                    continue;
                }
                if Some(track.id) == track_id {
                    track.is_selected = true;
                    track.subtitle_role = Some(SubtitleRole::Secondary);
                } else if track.subtitle_role == Some(SubtitleRole::Secondary) {
                    track.subtitle_role = if track.is_selected {
                        Some(SubtitleRole::Primary)
                    } else {
                        None
                    };
                }
            }
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Adds an external subtitle file with optional title/language.
    ///
    /// `select=true` selects it immediately; otherwise mpv's `auto` flag is
    /// used. Thread-safe; blocks on the bridge command. On failure state is
    /// unchanged.
    pub fn add_external_subtitle(
        &self,
        url: &str,
        title: &str,
        language: &str,
        select: bool,
    ) -> Result<(), PlayerError> {
        let args = vec![
            "sub-add".to_string(),
            url.to_string(),
            if select { "select" } else { "auto" }.to_string(),
            title.to_string(),
            language.to_string(),
        ];
        self.bridge.command(&args).map_err(PlayerError::Bridge)
    }

    /// Sets audio delay in milliseconds.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged and an error is returned.
    pub fn set_audio_delay(&self, delay_ms: i64) -> Result<(), PlayerError> {
        self.bridge
            .set_property_double("audio-delay", delay_ms as f64 / 1000.0)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.audio_delay_ms = delay_ms;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Sets primary subtitle delay in milliseconds.
    ///
    /// Thread-safe; blocks on the bridge property write. On failure state is
    /// unchanged and an error is returned.
    pub fn set_subtitle_delay(&self, delay_ms: i64) -> Result<(), PlayerError> {
        self.bridge
            .set_property_double("sub-delay", delay_ms as f64 / 1000.0)
            .map_err(PlayerError::Bridge)?;
        let should_dispatch = {
            let mut inner = self.lock_inner();
            inner.raw.subtitle_delay_ms = delay_ms;
            notifications_for(&mut inner, false)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Seeks to the start of chapter `index` (0-based).
    ///
    /// Thread-safe; blocks on the bridge command. Returns `InvalidArgument`
    /// when the chapter does not exist; on bridge failure the previous state is
    /// kept and a `Bridge` error is returned.
    pub fn seek_to_chapter(&self, index: u32) -> Result<(), PlayerError> {
        let start_ms = {
            let inner = self.lock_inner();
            inner
                .raw
                .chapters
                .get(index as usize)
                .map(|chapter| chapter.start_ms)
                .ok_or_else(|| PlayerError::InvalidArgument(format!("unknown chapter {index}")))?
        };
        self.seek_to(start_ms, SeekMode::Exact)
    }

    /// Handles a property change forwarded by the native bridge.
    ///
    /// Must be called on the native event thread. Callbacks are executed on
    /// this same thread without holding locks; can be called from inside a
    /// bridge method.
    pub fn on_property_changed(&self, name: &str, value: PropertyValue) -> Result<(), PlayerError> {
        let should_dispatch = {
            let mut inner = self.lock_inner();
            let mut force_position = false;
            let ignore = name == "eof-reached" && !has_current_entry(&inner);
            let mut progress_only = false;
            if !ignore {
                if name == "time-pos" {
                    handle_time_pos(&mut inner, value, &mut force_position);
                    progress_only = !force_position;
                } else {
                    apply_property_change(&mut inner.raw, name, value, &mut force_position);
                    progress_only = name == "demuxer-cache-time" && !force_position;
                }
            }
            if progress_only {
                notifications_for_progress(&mut inner)
            } else {
                notifications_for(&mut inner, force_position)
            }
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }

    /// Handles an mpv event forwarded by the native bridge.
    ///
    /// Must be called on the native event thread. Callbacks are executed on
    /// this same thread without holding locks; can be called from inside a
    /// bridge method.
    pub fn on_event(&self, event: PlayerEvent) -> Result<(), PlayerError> {
        let should_dispatch = {
            let mut inner = self.lock_inner();
            let mut force_position = false;
            match event {
                PlayerEvent::StartFile { entry_id } => {
                    if entry_id > inner.entry_floor {
                        inner.last_start_entry_id = Some(entry_id);
                        if entry_id > inner.max_entry_id {
                            inner.max_entry_id = entry_id;
                        }
                    }
                }
                PlayerEvent::FileLoaded => {
                    if has_current_entry(&inner) {
                        inner.raw.phase = PlaybackPhase::Loaded;
                        inner.raw.error = None;
                        inner.raw.position_ms = inner.raw.requested_start_ms;
                        inner.raw.buffered_ms = None;
                    }
                }
                PlayerEvent::Seek => {
                    if has_current_entry(&inner) {
                        inner.raw.seeking = true;
                        inner.seek_started_seq = inner.seek_seq;
                    }
                }
                PlayerEvent::PlaybackRestart => {
                    if has_current_entry(&inner) {
                        if inner.raw.pending_seek_ms.is_some() {
                            if inner.seek_started_seq == inner.seek_seq {
                                if let Some(target) = inner.raw.pending_seek_ms.take() {
                                    inner.raw.position_ms = target;
                                }
                                inner.raw.seeking = false;
                                inner.seek_issued_at = None;
                                force_position = true;
                            }
                        } else {
                            inner.raw.seeking = false;
                            force_position = true;
                        }
                    }
                }
                PlayerEvent::EndFile {
                    entry_id,
                    reason,
                    error_code,
                } => {
                    if entry_id > inner.entry_floor {
                        if entry_id > inner.max_entry_id {
                            inner.max_entry_id = entry_id;
                        }
                        match reason {
                            EndFileReason::Stop | EndFileReason::Quit | EndFileReason::Redirect => {
                            }
                            EndFileReason::Unknown => {
                                inner.raw.phase = PlaybackPhase::Failed;
                                inner.raw.error = Some(PlayerErrorInfo {
                                    kind: PlayerErrorKind::Other,
                                    code: error_code,
                                    message: if error_code == 0 {
                                        "unknown end-file reason".to_string()
                                    } else {
                                        mpv_error_text(error_code)
                                    },
                                });
                                inner.raw.seeking = false;
                                inner.raw.pending_seek_ms = None;
                                inner.seek_issued_at = None;
                            }
                            EndFileReason::Error => {
                                inner.raw.phase = PlaybackPhase::Failed;
                                inner.raw.error = Some(error_from_mpv(error_code));
                                inner.raw.seeking = false;
                                inner.raw.pending_seek_ms = None;
                                inner.seek_issued_at = None;
                            }
                            EndFileReason::Eof => {
                                finish_eof(&mut inner.raw);
                            }
                        }
                    }
                }
                PlayerEvent::Shutdown => {
                    let raised_floor = inner
                        .max_entry_id
                        .max(inner.last_start_entry_id.unwrap_or(0));
                    if raised_floor > inner.entry_floor {
                        inner.entry_floor = raised_floor;
                    }
                    inner.seek_issued_at = None;
                    inner.raw.phase = PlaybackPhase::Idle;
                    inner.raw.current_url = None;
                    inner.raw.open_id = 0;
                    inner.raw.eof_reached = false;
                    inner.raw.seeking = false;
                    inner.raw.pending_seek_ms = None;
                    inner.raw.error = None;
                    force_position = true;
                }
            }
            notifications_for(&mut inner, force_position)
        };
        if should_dispatch {
            self.drain_notifications();
        }
        Ok(())
    }
}

fn apply_property_change(
    raw: &mut RawPlayerState,
    name: &str,
    value: PropertyValue,
    force_position: &mut bool,
) {
    if raw.phase == PlaybackPhase::Failed && matches!(value, PropertyValue::Unavailable) {
        return;
    }
    match name {
        "pause" => {
            if let PropertyValue::Flag(paused) = value {
                raw.paused = paused;
                *force_position = true;
            }
        }
        "eof-reached" => match value {
            PropertyValue::Flag(true) => {
                if raw.phase == PlaybackPhase::Loaded {
                    finish_eof(raw);
                }
            }
            PropertyValue::Flag(false) => {
                raw.eof_reached = false;
            }
            _ => {}
        },
        "paused-for-cache" => {
            if let PropertyValue::Flag(buffering) = value {
                raw.buffering = buffering;
            }
        }
        "seekable" => {
            if let PropertyValue::Flag(seekable) = value {
                raw.seekable = seekable;
            }
        }
        "mute" => {
            if let PropertyValue::Flag(muted) = value {
                raw.muted = muted;
            }
        }
        "duration" => {
            raw.duration_ms = property_double_ms(value);
        }

        "demuxer-cache-time" => {
            raw.buffered_ms = property_double_ms(value);
        }
        "container-fps" => {
            raw.container_fps = match value {
                PropertyValue::Double(fps) if fps.is_finite() && fps > 0.0 => Some(fps),
                _ => None,
            };
        }
        "audio-delay" => {
            raw.audio_delay_ms = property_double_ms_i64(value);
        }
        "sub-delay" => {
            raw.subtitle_delay_ms = property_double_ms_i64(value);
        }
        "volume" => {
            if let PropertyValue::Double(volume) = value {
                if volume.is_finite() {
                    raw.volume = volume;
                }
            }
        }
        "speed" => {
            if let PropertyValue::Double(speed) = value {
                if speed.is_finite() && speed > 0.0 {
                    raw.speed = speed;
                }
            }
        }
        "chapter" => {
            raw.current_chapter = match value {
                PropertyValue::Int64(index) if index >= 0 => Some(index as u32),
                _ => None,
            };
        }
        "track-list" => match value {
            PropertyValue::Text(text) => {
                if let Some(tracks) = parse_track_list(&text) {
                    raw.tracks = tracks;
                }
            }
            PropertyValue::Unavailable => raw.tracks.clear(),
            _ => {}
        },
        "chapter-list" => match value {
            PropertyValue::Text(text) => {
                if let Some(chapters) = parse_chapter_list(&text) {
                    raw.chapters = chapters;
                }
            }
            PropertyValue::Unavailable => raw.chapters.clear(),
            _ => {}
        },
        "video-params" => match value {
            PropertyValue::Text(text) => {
                if let Some(params) = parse_video_params(&text) {
                    raw.video_params = params;
                }
            }
            PropertyValue::Unavailable => raw.video_params = RawVideoParams::default(),
            _ => {}
        },
        "media-title" => match value {
            PropertyValue::Text(text) if !text.is_empty() => raw.title = Some(text),
            PropertyValue::Text(_) | PropertyValue::Unavailable => raw.title = None,
            _ => {}
        },
        "hwdec-current" => match value {
            PropertyValue::Text(text) if text != "no" && !text.is_empty() => {
                raw.hwdec_active = Some(text)
            }
            PropertyValue::Text(_) | PropertyValue::Unavailable => raw.hwdec_active = None,
            _ => {}
        },
        _ => {}
    }
}

fn handle_time_pos(inner: &mut Inner, value: PropertyValue, force_position: &mut bool) {
    let PropertyValue::Double(seconds) = value else {
        // An unavailable time-pos (for example while a failing file closes) must
        // keep the last known position for retry and progress saving.
        return;
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return;
    }
    let position_ms = (seconds * 1000.0).round() as u64;
    if inner.raw.pending_seek_ms.is_some() {
        let seek_not_started = inner.seek_started_seq != inner.seek_seq;
        let timed_out = inner
            .seek_issued_at
            .map(|issued| issued.elapsed() >= Duration::from_secs(1))
            .unwrap_or(false);
        if seek_not_started && timed_out {
            inner.raw.pending_seek_ms = None;
            inner.raw.seeking = false;
            inner.seek_issued_at = None;
            inner.raw.position_ms = position_ms;
            *force_position = true;
        }
    } else {
        inner.raw.position_ms = position_ms;
    }
}

fn finish_eof(raw: &mut RawPlayerState) {
    raw.eof_reached = true;
    if is_interrupted_at_eof(raw) {
        raw.phase = PlaybackPhase::Failed;
        raw.error = Some(PlayerErrorInfo {
            kind: PlayerErrorKind::Interrupted,
            code: 0,
            message: "playback interrupted before the end of the file".to_string(),
        });
        raw.seeking = false;
        raw.pending_seek_ms = None;
    } else if raw.phase == PlaybackPhase::Loading || raw.phase == PlaybackPhase::Idle {
        raw.phase = PlaybackPhase::Loaded;
    }
}

fn property_double_ms(value: PropertyValue) -> Option<u64> {
    match value {
        PropertyValue::Double(seconds) if seconds.is_finite() && seconds >= 0.0 => {
            Some((seconds * 1000.0).round() as u64)
        }
        _ => None,
    }
}

fn property_double_ms_i64(value: PropertyValue) -> i64 {
    match value {
        PropertyValue::Double(seconds) if seconds.is_finite() => (seconds * 1000.0).round() as i64,
        _ => 0,
    }
}

fn snapshot_state(raw: &RawPlayerState) -> PlaybackSnapshot {
    let raw_position = |raw: &RawPlayerState| {
        let pos = raw.pending_seek_ms.unwrap_or(raw.position_ms);
        match raw.duration_ms {
            Some(duration) => pos.min(duration),
            None => pos,
        }
    };
    match raw.phase {
        PlaybackPhase::Idle => PlaybackSnapshot {
            status: PlaybackStatus::Idle,
            position_ms: 0,
            duration_ms: None,
            paused: raw.paused,
            seeking: false,
            open_id: raw.open_id,
        },
        PlaybackPhase::Loading => PlaybackSnapshot {
            status: PlaybackStatus::Loading,
            position_ms: raw.requested_start_ms,
            duration_ms: None,
            paused: raw.paused,
            seeking: raw.seeking || raw.pending_seek_ms.is_some(),
            open_id: raw.open_id,
        },
        PlaybackPhase::Failed => PlaybackSnapshot {
            status: PlaybackStatus::Error,
            position_ms: raw_position(raw),
            duration_ms: raw.duration_ms,
            paused: raw.paused,
            seeking: raw.seeking || raw.pending_seek_ms.is_some(),
            open_id: raw.open_id,
        },
        PlaybackPhase::Loaded => PlaybackSnapshot {
            status: if raw.eof_reached {
                PlaybackStatus::Ended
            } else if raw.paused {
                PlaybackStatus::Paused
            } else if raw.buffering {
                PlaybackStatus::Buffering
            } else {
                PlaybackStatus::Playing
            },
            position_ms: raw_position(raw),
            duration_ms: raw.duration_ms,
            paused: raw.paused,
            seeking: raw.seeking || raw.pending_seek_ms.is_some(),
            open_id: raw.open_id,
        },
    }
}

fn progress_for_raw(raw: &RawPlayerState) -> (u64, Option<u64>) {
    let position = match raw.phase {
        PlaybackPhase::Idle => 0,
        PlaybackPhase::Loading => raw.requested_start_ms,
        PlaybackPhase::Failed | PlaybackPhase::Loaded => {
            let pos = raw.pending_seek_ms.unwrap_or(raw.position_ms);
            match raw.duration_ms {
                Some(duration) => pos.min(duration),
                None => pos,
            }
        }
    };
    let buffered = match raw.phase {
        PlaybackPhase::Idle | PlaybackPhase::Loading => None,
        PlaybackPhase::Failed | PlaybackPhase::Loaded => raw.buffered_ms,
    };
    (position, buffered)
}

fn notifications_for_progress(inner: &mut Inner) -> bool {
    let progress = progress_for_raw(&inner.raw);
    let progress_changed = inner.last_emitted_progress != Some(progress);
    let now = Instant::now();
    let due = inner
        .last_position_emit
        .map(|last| now.duration_since(last) >= Duration::from_millis(250))
        .unwrap_or(true);
    if progress_changed && due {
        inner.last_position_emit = Some(now);
        inner.last_emitted_progress = Some(progress);
        inner.notifications.push_back(Notification::Position(
            progress.0,
            progress.1,
            inner.raw.open_id,
        ));
    }
    if !inner.notifications.is_empty() && !inner.dispatching {
        inner.dispatching = true;
        true
    } else {
        false
    }
}

fn notifications_for(inner: &mut Inner, force_position: bool) -> bool {
    let state = derive_state(&inner.raw);
    let progress = (state.position_ms, state.buffered_ms);

    let state_changed = match &inner.last_emitted_state {
        Some(previous) => !same_non_progress_state(previous, &state),
        None => true,
    };
    let changed_state = if state_changed {
        inner.last_emitted_state = Some(state.clone());
        Some(state)
    } else {
        None
    };
    let progress_changed = inner.last_emitted_progress != Some(progress);
    let now = Instant::now();
    let due = inner
        .last_position_emit
        .map(|last| now.duration_since(last) >= Duration::from_millis(250))
        .unwrap_or(true);
    let position = if force_position || (progress_changed && due) {
        inner.last_position_emit = Some(now);
        inner.last_emitted_progress = Some(progress);
        Some(progress)
    } else {
        None
    };

    if let Some(state) = changed_state {
        inner
            .notifications
            .retain(|notification| !matches!(notification, Notification::State(_)));
        inner
            .notifications
            .push_back(Notification::State(Box::new(state)));
    }
    if let Some((position_ms, buffered_ms)) = position {
        inner.notifications.push_back(Notification::Position(
            position_ms,
            buffered_ms,
            inner.raw.open_id,
        ));
    }

    if !inner.notifications.is_empty() && !inner.dispatching {
        inner.dispatching = true;
        true
    } else {
        false
    }
}
