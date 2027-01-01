//! Database-backed progress store and the library-aware player constructor.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use velox_session::{PlayerSession, ProgressSample, ProgressStore, SessionOptions};
use velox_storage::VeloxDatabase;

use super::FfiLibrary;
use crate::{
    session_error, BridgeAdapter, FfiMpvBridge, FfiPlayerConfig, FfiPlayerListener,
    FfiPlayerSession, ListenerAdapter, VeloxFfiError,
};

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Saves playback progress into the library database.
///
/// `resume_position` uses the database's cross-version ownership rules and
/// `save` stores per-file state, including completed samples.
pub struct DatabaseProgressStore {
    db: Arc<VeloxDatabase>,
}

impl DatabaseProgressStore {
    /// Creates a store backed by `db`.
    pub fn new(db: Arc<VeloxDatabase>) -> Self {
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
            // Paused, closed or finished: send now rather than with the next
            // batch of positions.
            self.db.sync_flush();
        }
        Ok(())
    }
}

#[uniffi::export]
impl FfiPlayerSession {
    /// Creates a playback session whose resume positions and saved progress
    /// are stored in the library database.
    #[uniffi::constructor]
    pub fn with_library(
        config: FfiPlayerConfig,
        bridge: Box<dyn FfiMpvBridge>,
        listener: Box<dyn FfiPlayerListener>,
        cache_dir: String,
        library: Arc<FfiLibrary>,
    ) -> Result<Arc<Self>, VeloxFfiError> {
        let mut options = SessionOptions::new(config.into(), PathBuf::from(cache_dir));
        options.progress_store = Arc::new(DatabaseProgressStore::new(Arc::clone(&library.db)));
        let inner = PlayerSession::with_options(
            Arc::new(BridgeAdapter(bridge)),
            Arc::new(ListenerAdapter::new(listener)),
            options,
        )
        .map_err(session_error)?;
        #[cfg(unix)]
        inner.set_bar_search(Arc::new(velox_session::CFrameGrabberFactory::new()));
        Ok(Arc::new(Self {
            inner,
            library: Some(Arc::clone(&library.db)),
            #[cfg(unix)]
            native_mpv: None,
            #[cfg(unix)]
            _event_sink: None,
        }))
    }
}
