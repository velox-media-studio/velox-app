use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use velox_protocol::{FileSystem, LocalFileSystem};

use crate::error::{AddressErrorCode, SourceError};

/// Guard returned with a locally authorized root. Dropping it returns the
/// platform grant (for example a security-scoped bookmark).
pub struct LocalRootGuard {
    release: Option<Box<dyn FnOnce() + Send + Sync>>,
}

impl LocalRootGuard {
    pub fn new(release: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self {
            release: Some(Box::new(release)),
        }
    }
}

impl fmt::Debug for LocalRootGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalRootGuard").finish()
    }
}

impl Drop for LocalRootGuard {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

/// Result of resolving a local source address through platform authorization.
pub struct LocalRoot {
    pub fs: Arc<dyn FileSystem>,
    /// Real path when playback can hand it directly to the player.
    pub real_path: Option<PathBuf>,
    /// Authorization guard released when the source is removed or replaced.
    pub guard: Option<LocalRootGuard>,
}

/// Platform hook that resolves opaque local source addresses into a rooted
/// filesystem plus optional direct path and release guard.
pub trait LocalRoots: Send + Sync {
    fn resolve(&self, address: &str) -> Result<LocalRoot, SourceError>;
}

/// Default local resolver: the address is an absolute filesystem path.
#[derive(Debug, Default, Clone, Copy)]
pub struct PathLocalRoots;

impl PathLocalRoots {
    pub fn boxed() -> Arc<dyn LocalRoots> {
        Arc::new(Self)
    }
}

impl LocalRoots for PathLocalRoots {
    fn resolve(&self, address: &str) -> Result<LocalRoot, SourceError> {
        let path = Path::new(address);
        if address.trim().is_empty() || !path.is_absolute() {
            return Err(SourceError::InvalidAddress {
                code: AddressErrorCode::InvalidPath,
            });
        }
        let fs: Arc<dyn FileSystem> = Arc::new(LocalFileSystem::new(path));
        Ok(LocalRoot {
            fs,
            real_path: Some(path.to_path_buf()),
            guard: None,
        })
    }
}
