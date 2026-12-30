//! Shell-side descriptor ownership. Every preparation duplicates the source
//! descriptor, so a retry or reload gets a fresh handle.

use crate::core::types::DescriptorId;
use crate::session::{MediaLocation, ResolvedMedia};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Duplicated descriptors the shell still owns (not yet handed to the player).
/// Used by the shell workers once the public API is wired to the core.
#[derive(Default)]
pub(crate) struct Descriptors {
    next: AtomicU64,
    open: HashMap<DescriptorId, i32>,
    /// Passed to a load: the player may own these although it has not said so.
    passed: HashSet<DescriptorId>,
}

impl Descriptors {
    /// Copies the descriptor held by `media` and returns its id and player URL.
    /// Called on every `Prepare`; the original stays usable for later retries.
    #[cfg(unix)]
    pub(crate) fn duplicate(
        &mut self,
        media: &ResolvedMedia,
    ) -> Result<(DescriptorId, String), String> {
        use std::os::fd::{AsFd, IntoRawFd};
        let MediaLocation::Fd { fd, .. } = &media.location else {
            return Err("media is not a descriptor".into());
        };
        let copy = fd
            .as_fd()
            .try_clone_to_owned()
            .map_err(|error| format!("duplicate descriptor: {error}"))?;
        let raw = copy.into_raw_fd();
        let id = DescriptorId(self.next.fetch_add(1, Ordering::Relaxed) + 1);
        self.open.insert(id, raw);
        Ok((id, format!("fdclose://{raw}")))
    }

    #[cfg(not(unix))]
    pub(crate) fn duplicate(
        &mut self,
        _media: &ResolvedMedia,
    ) -> Result<(DescriptorId, String), String> {
        Err("descriptors are only supported on Unix".into())
    }

    /// Records that a load was given this descriptor.
    pub(crate) fn pass_to_player(&mut self, id: DescriptorId) {
        self.passed.insert(id);
    }

    /// Closes one duplicated descriptor. Returns false if it was already gone.
    pub(crate) fn release(&mut self, id: DescriptorId) -> bool {
        self.passed.remove(&id);
        #[cfg(unix)]
        if let Some(raw) = self.open.remove(&id) {
            use std::os::unix::io::FromRawFd;
            drop(unsafe { std::fs::File::from_raw_fd(raw) });
            return true;
        }
        #[cfg(not(unix))]
        if self.open.remove(&id).is_some() {
            return true;
        }
        false
    }

    /// Finds the id of a duplicated descriptor by its raw file descriptor.
    pub(crate) fn id_for_raw(&self, raw: i32) -> Option<DescriptorId> {
        self.open
            .iter()
            .find_map(|(id, &value)| (value == raw).then_some(*id))
    }

    /// Forgets a descriptor the player took ownership of, without closing it.
    pub(crate) fn remove_taken(&mut self, id: DescriptorId) -> bool {
        self.passed.remove(&id);
        self.open.remove(&id).is_some()
    }

    /// Closes what only the shell can own, after a close that timed out. A
    /// descriptor passed to a load may be the player's by now; leaking it is
    /// harmless next to closing a number the process has since reused.
    pub(crate) fn close_unpassed(&mut self) {
        let ids = self.open.keys().filter(|id| !self.passed.contains(id));
        for id in ids.copied().collect::<Vec<_>>() {
            self.release(id);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.open.len()
    }
}

/// Takes over a descriptor number passed in by the caller. A number that is not
/// open is refused and left alone: wrapping it would abort the process.
#[cfg(unix)]
pub(crate) fn adopt(fd: i32) -> Result<std::os::unix::io::OwnedFd, crate::SessionError> {
    use std::os::unix::io::FromRawFd;
    // SAFETY: F_GETFD only reads the flags of whatever `fd` names.
    if fd < 0 || unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
        return Err(crate::SessionError::InvalidArgument {
            field: "fd",
            reason: "not an open descriptor".into(),
        });
    }
    // SAFETY: the number is open and the caller hands it over.
    Ok(unsafe { std::os::unix::io::OwnedFd::from_raw_fd(fd) })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::{FromRawFd, IntoRawFd};
    use std::path::Path;

    fn open_fds(path: &Path) -> usize {
        let meta = std::fs::metadata(path).expect("metadata");
        let target = (meta.dev(), meta.ino());
        std::fs::read_dir("/dev/fd")
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                            return false;
                        };
                        if name.parse::<i32>().is_err() {
                            return false;
                        }
                        std::fs::File::open(format!("/dev/fd/{name}"))
                            .and_then(|file| file.metadata())
                            .map(|meta| (meta.dev(), meta.ino()) == target)
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn every_prepare_gets_a_fresh_descriptor_and_retry_succeeds() {
        let dir = std::env::temp_dir().join(format!("velox-descriptors-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("source.bin");
        std::fs::write(&path, b"descriptor source").expect("write");
        let baseline = open_fds(&path);
        let meta = std::fs::metadata(&path).expect("metadata");
        let expected = (meta.dev(), meta.ino());

        let source = std::fs::File::open(&path).expect("open source");
        let owned = unsafe { std::os::unix::io::OwnedFd::from_raw_fd(source.into_raw_fd()) };
        let media = ResolvedMedia::new(
            MediaLocation::Fd {
                fd: owned,
                filename: Some("source.bin".into()),
            },
            "source.bin",
        );
        let mut descriptors = Descriptors::default();
        let (first, first_url) = descriptors.duplicate(&media).expect("first prepare");
        let (second, second_url) = descriptors.duplicate(&media).expect("retry prepare");
        assert_ne!(first, second);
        assert_ne!(first_url, second_url);
        assert_eq!(descriptors.len(), 2);
        assert!(open_fds(&path) >= baseline + 3, "source and two copies");

        for (id, url) in [(first, &first_url), (second, &second_url)] {
            let raw: i32 = url
                .strip_prefix("fdclose://")
                .expect("fdclose url")
                .parse()
                .expect("raw fd");
            let file = unsafe { std::fs::File::from_raw_fd(raw) };
            let got = file.metadata().expect("fstat");
            assert_eq!((got.dev(), got.ino()), expected);
            std::mem::forget(file);
            assert!(descriptors.release(id));
            assert!(!descriptors.release(id), "released twice");
        }
        drop(media);
        assert_eq!(open_fds(&path), baseline, "open descriptors leaked");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
