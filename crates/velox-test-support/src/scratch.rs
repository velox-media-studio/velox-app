//! A directory for a test that writes a large database.

use std::path::{Path, PathBuf};

/// `root/name`, emptied when taken and removed when dropped, also by a failing
/// test. The name is fixed, so an interrupted run leaves one copy at most.
///
/// Integration tests pass `env!("CARGO_TARGET_TMPDIR")`, which keeps the files
/// inside the checkout's `target/`.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    pub fn new(root: impl AsRef<Path>, name: &str) -> Self {
        let path = root.as_ref().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch dir");
        Self(path)
    }

    /// Where the database goes.
    pub fn db(&self) -> PathBuf {
        self.0.join("library.sqlite")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
