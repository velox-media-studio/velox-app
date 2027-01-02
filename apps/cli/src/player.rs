//! Real `libmpv` + `PlayerSession` + `VeloxCore` playback runner for the CLI.
//!
//! Uses `MpvCBridge` directly against `libmpv`, `PlayerSession` with
//! `LocalRangeProxy`, companion subtitles, track memory, and SQLite progress
//! persistence (including bidirectional Jellyfin/Emby sync via `VeloxCore`).

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;
use velox_core::{play_target, PlayTarget, VeloxCore};
use velox_player::{
    default_platform, MpvBridge, MpvCBridge, MpvEventSink, PlaybackStatus, PlayerConfig,
    PlayerEvent, PlayerListener, PlayerState, PropertyValue,
};
use velox_session::{
    OpenRequest, PlayerSession, ProgressSample, ProgressStore, SessionOptions, StartAt,
};
use velox_storage::VeloxDatabase;

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Persists playback progress into the library database and flushes urgent updates.
struct DatabaseProgressStore {
    db: Arc<VeloxDatabase>,
}

impl DatabaseProgressStore {
    fn new(db: Arc<VeloxDatabase>) -> Self {
        Self { db }
    }
}

impl ProgressStore for DatabaseProgressStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        self.db
            .resume_position(file_id)
            .ok()
            .flatten()
            .map(|position| position.position_ms)
    }

    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        let duration_ms = sample.duration_ms.unwrap_or(0);
        let urgent = sample.urgent || sample.completed;
        let saved = if urgent {
            self.db.save_play_state(
                sample.file_id,
                sample.position_ms,
                duration_ms,
                sample.completed,
                now_epoch_sec(),
            )
        } else {
            self.db.save_playing_position(
                sample.file_id,
                sample.position_ms,
                duration_ms,
                now_epoch_sec(),
            )
        };
        saved.map_err(|error| error.to_string())?;
        if urgent {
            self.db.sync_flush();
        }
        Ok(())
    }
}

struct CliEventSink {
    session: Weak<PlayerSession>,
    tx: mpsc::UnboundedSender<SessionSignal>,
}

impl MpvEventSink for CliEventSink {
    fn on_event(&self, event: PlayerEvent) {
        let is_shutdown = matches!(event, PlayerEvent::Shutdown);
        if let Some(session) = self.session.upgrade() {
            let _ = session.on_event(event);
        }
        if is_shutdown {
            let _ = self.tx.send(SessionSignal::Ended);
        }
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        if let Some(session) = self.session.upgrade() {
            let _ = session.on_property_changed(name, value);
        }
    }
}

#[derive(Debug)]
enum SessionSignal {
    Ended,
    Failed(String),
}

struct CliPlayerListener {
    tx: mpsc::UnboundedSender<SessionSignal>,
}

impl PlayerListener for CliPlayerListener {
    fn on_state_changed(&self, state: &PlayerState) {
        match state.status {
            PlaybackStatus::Ended => {
                let _ = self.tx.send(SessionSignal::Ended);
            }
            PlaybackStatus::Error => {
                let message = state
                    .error
                    .as_ref()
                    .map(|err| err.message.clone())
                    .or_else(|| state.open_error.as_ref().map(|err| err.message.clone()))
                    .unwrap_or_else(|| "playback failed".to_string());
                let _ = self.tx.send(SessionSignal::Failed(message));
            }
            _ => {}
        }
    }

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

pub enum CliPlayRequest {
    LocalFile(PathBuf),
    Target(PlayTarget),
}

pub async fn run_playback(
    core: Arc<VeloxCore>,
    cache_dir: PathBuf,
    request: CliPlayRequest,
    start_at: StartAt,
    paused: bool,
) -> Result<(), String> {
    let mpv = MpvCBridge::open_default(None, cfg!(debug_assertions))
        .map_err(|err| format!("failed to open libmpv: {err}"))?;

    // Enable mpv's own window and OSC/keyboard controls when running standalone from CLI.
    let _ = mpv.try_set_option("force-window", "yes");
    let _ = mpv.try_set_option("osc", "yes");
    let _ = mpv.try_set_option("input-default-bindings", "yes");
    let _ = mpv.try_set_option("input-vo-keyboard", "yes");

    let config = PlayerConfig::for_platform(default_platform());
    let mut options = SessionOptions::new(config, cache_dir);
    options.progress_store = Arc::new(DatabaseProgressStore::new(Arc::clone(core.db())));

    let (tx, mut rx) = mpsc::unbounded_channel();
    let bridge: Arc<dyn MpvBridge> = Arc::clone(&mpv) as Arc<dyn MpvBridge>;
    let listener = Arc::new(CliPlayerListener { tx: tx.clone() });
    let session = PlayerSession::with_options(bridge, listener, options)
        .map_err(|err| format!("failed to initialize PlayerSession: {err}"))?;

    let sink = Arc::new(CliEventSink {
        session: Arc::downgrade(&session),
        tx,
    });
    mpv.start_event_loop(Arc::downgrade(&sink));

    match request {
        CliPlayRequest::LocalFile(path) => {
            let absolute = if path.is_absolute() {
                path
            } else {
                std::fs::canonicalize(&path)
                    .map_err(|err| format!("cannot open '{}': {err}", path.display()))?
            };
            let open_request = OpenRequest {
                start_at,
                paused,
                ..OpenRequest::default()
            };
            session
                .open_local(absolute, open_request)
                .map_err(|err| format!("failed to open local file: {err}"))?;
        }
        CliPlayRequest::Target(target) => {
            play_target(&core, &session, target, start_at, paused)
                .await
                .map_err(|err| format!("failed to open playback target: {err}"))?;
        }
    }

    let outcome = match rx.recv().await {
        Some(SessionSignal::Ended) | None => Ok(()),
        Some(SessionSignal::Failed(msg)) => Err(msg),
    };

    let _ = session.close();
    drop(sink);
    drop(mpv);
    outcome
}
