//! Reading media file headers in the background.

use std::sync::Arc;

use velox_library::{MediaInfoFiles, ScanActivity};
use velox_protocol::FileSystem;
use velox_sources::SourceManager;

use crate::scan::ScanPhase;

/// Opens files through the source manager.
pub(crate) struct SourceFileSystems(pub(crate) Arc<SourceManager>);

impl MediaInfoFiles for SourceFileSystems {
    fn file_system(&self, source_id: u64) -> Arc<dyn FileSystem> {
        self.0.file_system(source_id)
    }
}

pub(crate) fn scan_activity(phase: &ScanPhase) -> ScanActivity {
    match phase {
        ScanPhase::Queued | ScanPhase::Listing => ScanActivity::Listing,
        ScanPhase::Identifying {
            listing_done: false,
            ..
        } => ScanActivity::Listing,
        ScanPhase::Identifying { .. } => ScanActivity::Identifying,
        ScanPhase::Completed { .. } | ScanPhase::Failed { .. } | ScanPhase::Cancelled => {
            ScanActivity::Idle
        }
    }
}
