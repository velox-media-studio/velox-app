//! Reading what the files are, in the background.

use std::sync::Arc;

use velox_library::{MediaInfoFiles, ScanActivity};
use velox_protocol::FileSystem;
use velox_sources::SourceManager;

use super::types::FfiScanPhase;
use super::FfiCore;

/// Opens files through the source manager.
pub(super) struct SourceFileSystems(pub(super) Arc<SourceManager>);

impl MediaInfoFiles for SourceFileSystems {
    fn file_system(&self, source_id: u64) -> Arc<dyn FileSystem> {
        self.0.file_system(source_id)
    }
}

pub(super) fn scan_activity(phase: &FfiScanPhase) -> ScanActivity {
    match phase {
        FfiScanPhase::Queued | FfiScanPhase::Listing => ScanActivity::Listing,
        FfiScanPhase::Identifying {
            listing_done: false,
            ..
        } => ScanActivity::Listing,
        FfiScanPhase::Identifying { .. } => ScanActivity::Identifying,
        FfiScanPhase::Completed { .. } | FfiScanPhase::Failed { .. } | FfiScanPhase::Cancelled => {
            ScanActivity::Idle
        }
    }
}

#[uniffi::export]
impl FfiCore {
    /// Reads these files before the others: their resolution, HDR format,
    /// codecs, sound, length and tracks. For what a page is showing. Returns
    /// at once; the results arrive as library changes. Files already read are
    /// ignored, and the newest call goes first.
    pub fn read_media_info(&self, file_ids: Vec<u64>) {
        if !self.shared.is_closed() {
            self.shared.media_info.request(file_ids);
        }
    }

    /// Tell the core when the network is one the user pays by the byte for.
    /// Only the files asked for with `read_media_info` are then read from
    /// servers. Local folders are read as usual.
    pub fn set_network_metered(&self, metered: bool) {
        if !self.shared.is_closed() {
            self.shared.media_info.set_metered(metered);
        }
    }
}
