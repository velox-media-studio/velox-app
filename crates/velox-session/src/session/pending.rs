//! Opens that have work to do before there is anything to load.

use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_protocol::MediaSource;

use super::{CurrentMedia, OpenRequest, PlayerSession, SessionError};

/// Something that must stay alive while a local file is current, for example a
/// folder grant. It is dropped when other media replaces the file, on `stop`
/// and on `close`, or right away if the file never loads.
pub type MediaHold = Box<dyn std::any::Any + Send + Sync>;

/// A place in line for an open. Any later open, `stop` or `close` cancels it,
/// and a cancelled one never loads anything.
pub struct PendingOpen {
    generation: u64,
    cancel: CancellationToken,
}

impl PendingOpen {
    /// Fires when this open no longer counts.
    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl PlayerSession {
    /// Claims the next open. This cancels the opens still waiting; what is
    /// playing now carries on until the new media is loaded.
    pub fn begin_open(&self) -> Result<PendingOpen, SessionError> {
        self.check_open()?;
        let (generation, cancel) = self.begin_probe()?;
        Ok(PendingOpen { generation, cancel })
    }

    /// Loads a local file for a pending open and returns its `open_id`, which
    /// is given out on loading, so a cancelled open never takes one.
    /// See [`PlayerSession::open_local`].
    pub fn open_pending_local(
        &self,
        pending: PendingOpen,
        path: PathBuf,
        hold: Option<MediaHold>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        if !path.is_absolute() {
            return Err(SessionError::InvalidArgument {
                field: "path",
                reason: "local path must be absolute".into(),
            });
        }
        let _op = self.lock_ops();
        self.take_turn(&pending)?;
        let url = path.to_string_lossy().into_owned();
        let media = CurrentMedia::LocalPath(path.clone(), hold);
        self.open_internal(media, url, request, Some(path))
    }

    /// Loads a media source for a pending open and returns its `open_id`. See
    /// [`PlayerSession::open_source`].
    pub fn open_pending_source(
        &self,
        pending: PendingOpen,
        source: Arc<dyn MediaSource>,
        filename: &str,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        let _op = self.lock_ops();
        self.take_turn(&pending)?;
        let (token, url) = self.register_proxy_source(source, filename)?;
        let media = CurrentMedia::Proxy { token };
        self.open_internal(media, url, request, None)
    }

    /// Checked under the operation lock, right before loading.
    fn take_turn(&self, pending: &PendingOpen) -> Result<(), SessionError> {
        if pending.cancel.is_cancelled() || !self.probe_is_current(pending.generation) {
            return Err(SessionError::Cancelled);
        }
        self.finish_probe(pending.generation);
        self.check_open()
    }
}
