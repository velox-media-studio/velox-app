//! File-backed [`SecretStore`] for the CLI.
//!
//! Keeps source credentials out of the SQLite library database by storing them
//! in a separate `0600` file alongside the database.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use velox_sources::{Secret, SecretStore, SecretStoreError};

pub struct FileSecretStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileSecretStore {
    pub fn new(path: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            path,
            lock: Mutex::new(()),
        })
    }

    fn read_map(&self) -> Result<BTreeMap<String, String>, SecretStoreError> {
        match fs::read_to_string(&self.path) {
            Ok(content) if content.trim().is_empty() => Ok(BTreeMap::new()),
            Ok(content) => serde_json::from_str(&content)
                .map_err(|err| SecretStoreError::Other(err.to_string())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(err) => Err(SecretStoreError::Other(err.to_string())),
        }
    }

    fn write_map(&self, map: &BTreeMap<String, String>) -> Result<(), SecretStoreError> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| SecretStoreError::Other(err.to_string()))?;
            }
        }
        let encoded = serde_json::to_vec_pretty(map)
            .map_err(|err| SecretStoreError::Other(err.to_string()))?;
        let tmp = temp_sibling(&self.path);
        {
            let mut file = create_private_file(&tmp)?;
            file.write_all(&encoded)
                .map_err(|err| SecretStoreError::Other(err.to_string()))?;
            file.sync_all()
                .map_err(|err| SecretStoreError::Other(err.to_string()))?;
        }
        fs::rename(&tmp, &self.path).map_err(|err| {
            let _ = fs::remove_file(&tmp);
            SecretStoreError::Other(err.to_string())
        })
    }
}

fn temp_sibling(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| "secrets.json".into());
    name.push(format!(".tmp.{}", std::process::id()));
    path.with_file_name(name)
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> Result<fs::File, SecretStoreError> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|err| SecretStoreError::Other(err.to_string()))
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> Result<fs::File, SecretStoreError> {
    fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|err| SecretStoreError::Other(err.to_string()))
}

impl SecretStore for FileSecretStore {
    fn load(&self, reference: &str) -> Result<Option<Secret>, SecretStoreError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let map = self.read_map()?;
        Ok(map.get(reference).map(|value| Secret::new(value.clone())))
    }

    fn save(&self, reference: &str, secret: &Secret) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut map = self.read_map()?;
        map.insert(reference.to_string(), secret.expose().to_string());
        self.write_map(&map)
    }

    fn delete(&self, reference: &str) -> Result<(), SecretStoreError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let mut map = self.read_map()?;
        if map.remove(reference).is_some() {
            self.write_map(&map)?;
        }
        Ok(())
    }

    fn list(&self) -> Result<Vec<String>, SecretStoreError> {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let map = self.read_map()?;
        Ok(map.into_keys().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn persists_and_deletes_secrets_with_private_mode() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("velox-secrets-{}-{nanos}", std::process::id()));
        let path = dir.join("secrets.json");

        let store = FileSecretStore::new(path.clone());
        assert_eq!(store.list().unwrap(), Vec::<String>::new());

        store
            .save("velox.source.1", &Secret::new("hunter2"))
            .unwrap();
        let loaded = store.load("velox.source.1").unwrap().unwrap();
        assert_eq!(loaded.expose(), "hunter2");
        assert_eq!(store.list().unwrap(), vec!["velox.source.1".to_string()]);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        store.delete("velox.source.1").unwrap();
        assert!(store.load("velox.source.1").unwrap().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
