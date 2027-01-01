pub mod buffer;
pub mod error;
pub mod fs;
pub mod http;
pub mod link;
pub mod proxy;
pub mod source;
pub mod tls;
pub mod webdav;

use std::sync::{Mutex, MutexGuard};

pub use buffer::{ReadAheadBuffer, ReadAheadConfig, ReadStats, SourceHealth};
pub use error::{CertificateInfo, ErrorCategory, ProtocolError};
pub use fs::{
    path_segments, DirEntries, DirEntry, EntryKind, FileSystem, LocalFileSystem, DEFAULT_LIST_BATCH,
};
pub use http::{Auth, HttpClient, HttpConfig, HttpMediaSource, HttpProbe};
pub use link::{Demand, LanePolicy, LinkReport, LinkState, Step, MAX_LANES};
pub use proxy::{LocalRangeProxy, ProxyAddrStatus, ProxyError, SourceEnd};
pub use source::{guess_mime, LocalFileSource, MediaSource};
pub use webdav::WebDavFileSystem;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
