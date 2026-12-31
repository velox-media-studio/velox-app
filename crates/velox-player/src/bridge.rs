//! The contract between the session and a platform-native `libmpv` handle:
//! the calls it makes, the events it receives, and what it tells the UI.

use crate::state::PlayerState;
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

/// Bridge to a platform-native `libmpv` handle.
///
/// Methods may be called from any thread and must be thread-safe. Calls can
/// block while talking to mpv, so no lock is held while invoking them. A failed call returns an error string; the caller keeps its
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
/// Callbacks are serialized and run on a thread of their own with no lock held,
/// so they may call controls such as `pause` or `open`. They must not block
/// indefinitely.
pub trait PlayerListener: Send + Sync {
    /// Called when anything other than position/buffer changed.
    fn on_state_changed(&self, state: &PlayerState);
    /// Called at most once every 250 ms, plus immediately on seek completion and
    /// pause changes.
    fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64);
}

/// Error from the player or its bridge.
#[derive(Debug, Error)]
pub enum PlayerError {
    /// The native bridge rejected a call. The previous state is kept unless the failing operation documents a failed state.
    #[error("mpv bridge error: {0}")]
    Bridge(String),
    /// The operation is not valid in the current state.
    #[error("invalid player state: {0}")]
    InvalidState(String),
    /// An invalid argument was supplied.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}
