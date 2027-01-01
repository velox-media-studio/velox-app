//! Source connection layer: address canonicalization, credentials, options,
//! draft connections, connection management, online status, folder browsing,
//! folder suggestions and summaries for local, WebDAV, SMB, Jellyfin and Emby
//! sources.

pub mod address;
pub mod backend;
pub mod browse;
pub mod cache;
pub mod clock;
pub mod connect;
mod db_async;
pub mod error;
pub mod local;
pub mod manager;
pub mod media_server;
pub mod notify;
pub mod options;
pub mod secret;
pub mod smb_server;
pub mod suggest;
pub mod summarize;

pub use address::{ParsedAddress, SourceAddress};
pub use backend::{local_fs, BackendFactory, BackendSpec, BuiltFs, SystemBackendFactory};
pub use browse::{
    FileCategory, FolderCursor, FolderEntry, FolderQuery, FolderSnapshot, FolderSort, RefreshError,
    MAX_FOLDER_ENTRIES,
};
pub use cache::DirectoryCache;
pub use clock::{Clock, FakeClock, RealClock};
pub use connect::{Draft, DraftConnection, FolderSelection};
pub use error::{AddressErrorCode, SourceError};
pub use local::{LocalRoot, LocalRootGuard, LocalRoots, PathLocalRoots};
pub use manager::{
    ConnectionUpdate, LocalFile, SourceManager, SourceManagerConfig, SourceState, SourceStatusInfo,
};
pub use media_server::{
    image_path, is_disc_path, video_path, MediaServerFileSystem, ServerImage, ServerLibrary,
    ServerProblem,
};
pub use notify::{SourceStatusListener, StatusNotifier};
pub use options::{LoginMethod, SourceOptions};
pub use secret::{
    new_secret_reference, MemorySecretStore, Secret, SecretService, SecretStore, SecretStoreError,
    SECRET_REFERENCE_PREFIX,
};
pub use smb_server::SmbServerFileSystem;
pub use suggest::{suggest_folders_with_fs, FolderSuggestions, SuggestedFolder};
pub use summarize::{FolderSummarizer, FolderSummary, SummaryCache};

#[cfg(test)]
mod state_race_tests;
