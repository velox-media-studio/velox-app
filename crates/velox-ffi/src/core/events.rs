//! UniFFI callback bridge for [`velox_core::CoreListener`].

use velox_core::{CoreListener, ScanState};
use velox_sources::SourceStatusInfo;

use super::types::{FfiScanState, FfiSourceStatus};

/// Changes reported by the core.
///
/// Calls arrive one at a time on a dedicated thread with no lock held, so a
/// callback may call back into the core. Do not wait synchronously for the
/// main thread inside a callback: hand the value over and return.
#[uniffi::export(callback_interface)]
pub trait FfiCoreListener: Send + Sync {
    /// The library database changed; reload what is on screen.
    fn on_library_changed(&self, revision: u64);
    /// A source's connection state changed.
    fn on_source_changed(&self, status: FfiSourceStatus);
    /// A scan moved on. The final state of every scan is always delivered.
    fn on_scan_changed(&self, state: FfiScanState);
}

pub(crate) struct ListenerAdapter(pub(crate) Box<dyn FfiCoreListener>);

impl CoreListener for ListenerAdapter {
    fn on_library_changed(&self, revision: u64) {
        self.0.on_library_changed(revision);
    }

    fn on_source_changed(&self, status: SourceStatusInfo) {
        self.0.on_source_changed(status.into());
    }

    fn on_scan_changed(&self, state: ScanState) {
        self.0.on_scan_changed(state.into());
    }
}
