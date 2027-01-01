//! Source-backed single-file playback UniFFI wrapper over `velox-core`.

use std::sync::Arc;

use super::{FfiCore, FfiSourceError};
use crate::{FfiPlayerSession, FfiStartAt};

#[uniffi::export]
impl FfiPlayerSession {
    /// Plays a file of a source and returns its `open_id`, the same one the
    /// other `open_*` methods return and states and positions carry.
    ///
    /// A file of a local folder is read directly,
    /// with its companion subtitles; anything else streams through the local
    /// proxy. Without `file_id` the file is looked up, and recorded outside
    /// the library if it is new, so that progress is kept.
    ///
    /// While a file that streams is loaded, pictures are read from its source
    /// one at a time, so that they do not compete with it. That ends on its
    /// own when playback stops, fails or ends, or other media takes over.
    ///
    /// Connecting happens on the core's threads. Any later open, `stop` or
    /// `shutdown` on the session makes this fail with `Cancelled` or `Closed`
    /// and load nothing. What happens after loading arrives on the listener.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_source_file(
        &self,
        core: Arc<FfiCore>,
        source_id: u64,
        path: String,
        file_id: Option<u64>,
        title: Option<String>,
        start_at: FfiStartAt,
        paused: bool,
    ) -> Result<u64, FfiSourceError> {
        Ok(velox_core::open_source_file(
            &core.inner,
            &self.inner,
            source_id,
            path,
            file_id,
            title,
            start_at.into(),
            paused,
        )
        .await?)
    }
}
