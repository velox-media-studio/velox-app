//! Local artwork cache and local image discovery.

use reqwest::Client;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};
use thiserror::Error;
use tokio::sync::Semaphore;
use velox_model::library::ImageKind;

/// Maximum accepted image size (20 MiB).
pub const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum accepted image pixel count (100 million pixels).
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;
/// Maximum simultaneous image downloads.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 4;
const NOT_FOUND_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const OFFLINE_TTL: Duration = Duration::from_secs(20);
const OTHER_FAILURE_TTL: Duration = Duration::from_secs(10 * 60);
const ORPHAN_AGE: Duration = Duration::from_secs(60 * 60);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredImage {
    pub relative_path: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum ImageError {
    #[error("image URL not found")]
    NotFound,
    #[error("image server is unreachable")]
    Offline,
    #[error("unexpected image HTTP status {0}")]
    HttpStatus(u16),
    #[error("image exceeds the 20 MB limit")]
    TooLarge,
    #[error("image exceeds the 100 million pixel limit")]
    TooManyPixels,
    #[error("unsupported image format")]
    UnsupportedFormat,
    #[error("invalid image data")]
    InvalidImage,
    #[error("invalid image path")]
    InvalidPath,
    #[error("invalid image URL")]
    InvalidUrl,
    #[error("image file operation failed: {0}")]
    Io(String),
}

#[derive(Debug, Clone)]
struct FailureEntry {
    until: Instant,
    error: ImageError,
}

/// Content-addressed local image cache rooted at a directory.
pub struct ImageStore {
    root: Arc<PathBuf>,
    http: Client,
    semaphore: Arc<Semaphore>,
    inflight: Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    failures: Mutex<HashMap<String, FailureEntry>>,
}

impl std::fmt::Debug for ImageStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageStore")
            .field("root", &self.root)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageFormat {
    Jpeg,
    Png,
    Webp,
}

impl ImageFormat {
    fn extension(self) -> &'static str {
        match self {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Png => "png",
            ImageFormat::Webp => "webp",
        }
    }
}

impl ImageStore {
    /// Creates a store rooted at `root`. Directories are created on demand.
    pub fn new(root: impl AsRef<Path>) -> Self {
        Self::with_timeouts(root, Duration::from_secs(10), Duration::from_secs(60))
    }

    /// Like [`Self::new`], with limits for connecting and for a whole download.
    pub fn with_timeouts(root: impl AsRef<Path>, connect: Duration, total: Duration) -> Self {
        let root = root.as_ref().to_path_buf();
        let _ = fs::create_dir_all(&root);
        let http = Client::builder()
            .user_agent(format!("Velox/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(connect)
            .timeout(total)
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            root: Arc::new(root),
            http,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            inflight: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Writes already-downloaded bytes, addressing them by content hash.
    pub fn store_bytes(&self, bytes: &[u8]) -> Result<StoredImage, ImageError> {
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err(ImageError::TooLarge);
        }
        let (format, width, height) = inspect_image(bytes)?;
        let hash = hash_hex(bytes);
        self.write_image(&hash, format, width, height, bytes)
    }

    /// Downloads an image URL, deduplicating concurrent requests for the same
    /// URL and caching failures for a while.
    pub async fn store_from_url(&self, url: &str) -> Result<StoredImage, ImageError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| ImageError::InvalidUrl)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ImageError::InvalidUrl);
        }
        if let Some(error) = self.cached_failure(url) {
            return Err(error);
        }
        let cache_key = url.to_string();
        let hash = hash_hex(url.as_bytes());
        if let Some(stored) = self.find_existing_for_hash(&hash)? {
            self.clear_failure(url);
            return Ok(stored);
        }

        let lock = {
            let mut map = self
                .inflight
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match map.get(&cache_key).and_then(Weak::upgrade) {
                Some(existing) => existing,
                None => {
                    let created = Arc::new(tokio::sync::Mutex::new(()));
                    map.insert(cache_key.clone(), Arc::downgrade(&created));
                    created
                }
            }
        };
        let _guard = lock.lock().await;

        if let Some(error) = self.cached_failure(url) {
            return Err(error);
        }
        if let Some(stored) = self.find_existing_for_hash(&hash)? {
            self.clear_failure(url);
            return Ok(stored);
        }

        let result = self.download_and_store(url, &hash).await;
        match &result {
            Ok(_) => self.clear_failure(url),
            Err(error) => self.record_failure(url, error.clone()),
        }
        result
    }

    async fn download_and_store(&self, url: &str, hash: &str) -> Result<StoredImage, ImageError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|_| ImageError::Offline)?;
        let bytes = self.fetch(url).await?;
        let (format, width, height) = inspect_image(&bytes)?;
        self.write_image(hash, format, width, height, &bytes)
    }

    /// Downloads an image without storing it. Dropping the future closes the
    /// connection. Callers limit how many run at once.
    pub async fn fetch(&self, url: &str) -> Result<Vec<u8>, ImageError> {
        let parsed = reqwest::Url::parse(url).map_err(|_| ImageError::InvalidUrl)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ImageError::InvalidUrl);
        }
        let response = self
            .http
            .get(parsed)
            .header("Accept", "image/jpeg,image/png,image/webp,*/*;q=0.1")
            .send()
            .await
            .map_err(|_| ImageError::Offline)?;
        let status = response.status().as_u16();
        if status == 404 || status == 410 {
            return Err(ImageError::NotFound);
        }
        if !(200..=299).contains(&status) {
            return Err(ImageError::HttpStatus(status));
        }
        if let Some(length) = response.content_length() {
            if length > MAX_IMAGE_BYTES {
                return Err(ImageError::TooLarge);
            }
        }
        let mut response = response;
        let mut bytes: Vec<u8> = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ImageError::Offline)? {
            if (bytes.len() as u64).saturating_add(chunk.len() as u64) > MAX_IMAGE_BYTES {
                return Err(ImageError::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// Stores bytes fetched from `url` where [`Self::stored_for_url`] finds
    /// them. Blocking.
    pub fn store_downloaded(&self, url: &str, bytes: &[u8]) -> Result<StoredImage, ImageError> {
        let (format, width, height) = inspect_image(bytes)?;
        self.write_image(&hash_hex(url.as_bytes()), format, width, height, bytes)
    }

    /// The intact file already stored for `url`, if any. Blocking.
    pub fn stored_for_url(&self, url: &str) -> Result<Option<StoredImage>, ImageError> {
        self.find_existing_for_hash(&hash_hex(url.as_bytes()))
    }

    /// The directory the store writes into.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Bytes used by the files the store wrote, except the listed ones.
    /// Blocking.
    pub fn disk_usage(&self, except: &HashSet<String>) -> u64 {
        let mut total = 0;
        let Ok(dirs) = fs::read_dir(self.root.as_path()) else {
            return 0;
        };
        for dir in dirs.flatten() {
            let name = dir.file_name();
            let name = name.to_string_lossy();
            if !is_lower_hex(&name, 2) {
                continue;
            }
            let Ok(files) = fs::read_dir(dir.path()) else {
                continue;
            };
            for file in files.flatten() {
                let relative = format!("{name}/{}", file.file_name().to_string_lossy());
                if (is_own_stored_path(&relative) || is_own_temp_path(&relative))
                    && !except.contains(&relative)
                {
                    total += file.metadata().map(|m| m.len()).unwrap_or(0);
                }
            }
        }
        total
    }

    fn write_image(
        &self,
        hash: &str,
        format: ImageFormat,
        width: u32,
        height: u32,
        bytes: &[u8],
    ) -> Result<StoredImage, ImageError> {
        let subdir = &hash[..2.min(hash.len())];
        let relative = format!("{subdir}/{hash}.{}", format.extension());
        let absolute = self
            .root
            .join(subdir)
            .join(format!("{hash}.{}", format.extension()));
        if let Some(parent) = absolute.parent() {
            fs::create_dir_all(parent).map_err(|error| ImageError::Io(error.to_string()))?;
        }
        if let Ok(metadata) = fs::metadata(&absolute) {
            if metadata.is_file() {
                if let Ok((_, width, height)) = inspect_image(&fs::read(&absolute).map_err(io_err)?)
                {
                    return Ok(StoredImage {
                        relative_path: relative,
                        width,
                        height,
                        size_bytes: metadata.len(),
                    });
                }
            }
        }
        let temp_name = format!(
            ".tmp-{}-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
            hash
        );
        let temp_path = self.root.join(subdir).join(temp_name);
        let write_result = (|| -> Result<(), ImageError> {
            let mut file = fs::File::create(&temp_path).map_err(io_err)?;
            file.write_all(bytes).map_err(io_err)?;
            file.flush().map_err(io_err)?;
            drop(file);
            match fs::rename(&temp_path, &absolute) {
                Ok(()) => Ok(()),
                Err(_) if absolute.exists() => {
                    let _ = fs::remove_file(&absolute);
                    fs::rename(&temp_path, &absolute)
                        .map_err(|_| ImageError::Io("failed to move temporary image".into()))
                }
                Err(_) => Err(ImageError::Io("failed to move temporary image".into())),
            }
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&temp_path);
        }
        write_result?;
        Ok(StoredImage {
            relative_path: relative,
            width,
            height,
            size_bytes: bytes.len() as u64,
        })
    }

    fn find_existing_for_hash(&self, hash: &str) -> Result<Option<StoredImage>, ImageError> {
        let subdir = &hash[..2.min(hash.len())];
        let dir = self.root.join(subdir);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_err(error)),
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(extension) = name
                .strip_prefix(hash)
                .and_then(|rest| rest.strip_prefix('.'))
            else {
                continue;
            };
            if !matches!(extension, "jpg" | "png" | "webp") {
                continue;
            }
            let path = entry.path();
            let metadata = match fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => metadata,
                _ => continue,
            };
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            let Ok((format, width, height)) = inspect_image(&bytes) else {
                continue;
            };
            if format.extension() != extension {
                continue;
            }
            return Ok(Some(StoredImage {
                relative_path: format!("{subdir}/{name}"),
                width,
                height,
                size_bytes: metadata.len(),
            }));
        }
        Ok(None)
    }

    /// The failure remembered for `url` (or another key), while it is fresh.
    pub fn cached_failure(&self, url: &str) -> Option<ImageError> {
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = failures.get(url) {
            if Instant::now() < entry.until {
                return Some(entry.error.clone());
            }
            failures.remove(url);
        }
        None
    }

    /// Forgets the failure remembered for `url`.
    pub fn clear_failure(&self, url: &str) {
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        failures.remove(url);
    }

    /// Forgets the failures that may not last, after the network changed: an
    /// unreachable or struggling server.
    pub fn clear_offline_failures(&self) {
        self.failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|_, entry| !is_passing(&entry.error));
    }

    /// Forgets every remembered failure.
    pub fn clear_failures(&self) {
        self.failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Remembers a failure for as long as that kind of error is worth it.
    pub fn record_failure(&self, url: &str, error: ImageError) {
        let Some(ttl) = failure_ttl(&error) else {
            return;
        };
        let now = Instant::now();
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if failures.len() > 2048 {
            failures.retain(|_, entry| entry.until > now);
        }
        failures.insert(
            url.to_string(),
            FailureEntry {
                until: now + ttl,
                error,
            },
        );
    }

    /// Deletes the listed relative files inside the cache root.
    ///
    /// Only paths matching the store's own `<hex2>/<hash>.<ext>` naming are
    /// accepted. Symlinks are never followed or deleted.
    pub fn remove<S: AsRef<str>>(&self, paths: &[S]) -> Result<Vec<String>, ImageError> {
        let mut validated = Vec::new();
        for path in paths {
            let path = path.as_ref();
            validate_relative_image_path(path)?;
            if !is_own_stored_path(path) {
                return Err(ImageError::InvalidPath);
            }
            self.check_no_symlink_components(path)?;
            validated.push(path.to_string());
        }
        let mut removed = Vec::new();
        for path in validated {
            let absolute = self.root.join(&path);
            match fs::symlink_metadata(&absolute) {
                Ok(metadata) if metadata.file_type().is_file() => {
                    fs::remove_file(&absolute).map_err(io_err)?;
                    removed.push(path);
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_err(error)),
            }
        }
        Ok(removed)
    }

    fn check_no_symlink_components(&self, relative: &str) -> Result<(), ImageError> {
        let mut current = self.root.as_ref().clone();
        for component in relative.split('/') {
            current.push(component);
            match fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() {
                        return Err(ImageError::InvalidPath);
                    }
                    if !metadata.is_dir() && current != self.root.join(relative) {
                        return Err(ImageError::InvalidPath);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => return Err(io_err(error)),
            }
        }
        Ok(())
    }

    /// Removes old cache-owned orphan files not present in `known_paths`.
    pub fn clean_orphans<S: AsRef<str>>(
        &self,
        known_paths: &[S],
    ) -> Result<Vec<String>, ImageError> {
        self.clean_orphans_at(known_paths, SystemTime::now())
    }

    /// Same as [`Self::clean_orphans`] with an injectable current time.
    ///
    /// Only files matching the store's own naming format are considered, and
    /// only when their modification time is at least one hour before `now`.
    /// Own temporary files are removed when old even if not in `known_paths`.
    pub fn clean_orphans_at<S: AsRef<str>>(
        &self,
        known_paths: &[S],
        now: SystemTime,
    ) -> Result<Vec<String>, ImageError> {
        let mut known = HashSet::new();
        for path in known_paths {
            let path = path.as_ref();
            validate_relative_image_path(path)?;
            known.insert(path.to_string());
        }
        let mut removed = Vec::new();
        let root = self.root.as_ref().clone();
        if !root.exists() {
            return Ok(removed);
        }
        self.walk_orphans(&root, "", &known, now, &mut removed)?;
        removed.sort();
        Ok(removed)
    }

    fn walk_orphans(
        &self,
        dir: &Path,
        prefix: &str,
        known: &HashSet<String>,
        now: SystemTime,
        removed: &mut Vec<String>,
    ) -> Result<(), ImageError> {
        let entries = fs::read_dir(dir).map_err(io_err)?;
        for entry in entries {
            let entry = entry.map_err(io_err)?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(io_err)?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let relative = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            if metadata.is_dir() {
                if prefix.is_empty() && is_lower_hex(&name, 2) {
                    self.walk_orphans(&path, &relative, known, now, removed)?;
                }
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            let is_temp = is_own_temp_path(&relative);
            let is_stored = is_own_stored_path(&relative);
            if !is_temp && !is_stored {
                continue;
            }
            if !is_old_enough(&metadata, now) {
                continue;
            }
            if is_temp || !known.contains(&relative) {
                fs::remove_file(&path).map_err(io_err)?;
                removed.push(relative);
            }
        }
        Ok(())
    }
}

fn failure_ttl(error: &ImageError) -> Option<Duration> {
    match error {
        ImageError::Io(_) => None,
        ImageError::NotFound => Some(NOT_FOUND_TTL),
        error if is_passing(error) => Some(OFFLINE_TTL),
        _ => Some(OTHER_FAILURE_TTL),
    }
}

/// Whether the same request may well succeed shortly: the server could not be
/// reached, asked to slow down, or failed on its side.
fn is_passing(error: &ImageError) -> bool {
    matches!(
        error,
        ImageError::Offline | ImageError::HttpStatus(429 | 500..=599)
    )
}

fn io_err(error: std::io::Error) -> ImageError {
    ImageError::Io(error.to_string())
}

fn is_old_enough(metadata: &fs::Metadata, now: SystemTime) -> bool {
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    match now.duration_since(modified) {
        Ok(age) => age >= ORPHAN_AGE,
        Err(_) => false,
    }
}

fn validate_relative_image_path(path: &str) -> Result<(), ImageError> {
    if path.is_empty()
        || path.contains('\0')
        || path.contains('\\')
        || path.starts_with('/')
        || path.as_bytes().get(1) == Some(&b':')
    {
        return Err(ImageError::InvalidPath);
    }
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(ImageError::InvalidPath);
        }
    }
    Ok(())
}

fn is_lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn split_stored_path(path: &str) -> Option<(&str, &str, &str)> {
    let (dir, file) = path.split_once('/')?;
    if file.contains('/') || !is_lower_hex(dir, 2) {
        return None;
    }
    let (hash, extension) = file.rsplit_once('.')?;
    if !is_lower_hex(hash, 32) || !matches!(extension, "jpg" | "png" | "webp") {
        return None;
    }
    if &hash[..2] != dir {
        return None;
    }
    Some((dir, hash, extension))
}

fn is_own_stored_path(path: &str) -> bool {
    split_stored_path(path).is_some()
}

fn is_own_temp_path(path: &str) -> bool {
    let Some((dir, file)) = path.split_once('/') else {
        return false;
    };
    if file.contains('/') || !is_lower_hex(dir, 2) {
        return false;
    }
    let Some(rest) = file.strip_prefix(".tmp-") else {
        return false;
    };
    let mut parts = rest.split('-');
    let (Some(pid), Some(counter), Some(hash), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && !counter.is_empty()
        && counter.bytes().all(|byte| byte.is_ascii_digit())
        && is_lower_hex(hash, 32)
        && &hash[..2] == dir
}

fn hash_hex(bytes: &[u8]) -> String {
    let mut first: u64 = 0xcbf29ce484222325;
    let mut second: u64 = 0x84222325cbf29ce4;
    for &byte in bytes {
        first ^= byte as u64;
        first = first.wrapping_mul(0x00000100000001b3);
        second ^= byte as u64;
        second = second.rotate_left(7).wrapping_mul(0x00000100000001b3);
    }
    format!("{first:016x}{second:016x}")
}

fn validate_pixel_count(width: u32, height: u32) -> Result<(), ImageError> {
    if width == 0 || height == 0 {
        return Err(ImageError::InvalidImage);
    }
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_IMAGE_PIXELS {
        return Err(ImageError::TooManyPixels);
    }
    Ok(())
}

fn inspect_image(bytes: &[u8]) -> Result<(ImageFormat, u32, u32), ImageError> {
    if bytes.is_empty() {
        return Err(ImageError::InvalidImage);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        let (width, height) = jpeg_dimensions(bytes)?;
        validate_pixel_count(width, height)?;
        return Ok((ImageFormat::Jpeg, width, height));
    }
    if bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
            return Err(ImageError::InvalidImage);
        }
        let width = u32::from_be_bytes(
            bytes[16..20]
                .try_into()
                .map_err(|_| ImageError::InvalidImage)?,
        );
        let height = u32::from_be_bytes(
            bytes[20..24]
                .try_into()
                .map_err(|_| ImageError::InvalidImage)?,
        );
        validate_pixel_count(width, height)?;
        return Ok((ImageFormat::Png, width, height));
    }
    if bytes.len() >= 16 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let (width, height) = webp_dimensions(bytes)?;
        validate_pixel_count(width, height)?;
        return Ok((ImageFormat::Webp, width, height));
    }
    Err(ImageError::UnsupportedFormat)
}

fn jpeg_dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    let mut index = 2usize;
    while index + 1 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        while index < bytes.len() && bytes[index] == 0xFF {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let marker = bytes[index];
        index += 1;
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if index + 2 > bytes.len() {
            break;
        }
        let segment_len = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
        if segment_len < 2 || index + segment_len > bytes.len() {
            return Err(ImageError::InvalidImage);
        }
        if matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        ) {
            if segment_len < 7 {
                return Err(ImageError::InvalidImage);
            }
            let height = u16::from_be_bytes([bytes[index + 3], bytes[index + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
            if width == 0 || height == 0 {
                return Err(ImageError::InvalidImage);
            }
            return Ok((width, height));
        }
        index += segment_len;
    }
    Err(ImageError::InvalidImage)
}

fn webp_dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    if bytes.len() < 16 {
        return Err(ImageError::InvalidImage);
    }
    let chunk = &bytes[12..16];
    let (width, height) = if chunk == b"VP8X" {
        if bytes.len() < 30 {
            return Err(ImageError::InvalidImage);
        }
        let width =
            (u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16)) + 1;
        let height =
            (u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16)) + 1;
        (width, height)
    } else if chunk == b"VP8 " {
        if bytes.len() < 30 {
            return Err(ImageError::InvalidImage);
        }
        if bytes[23] != 0x9D || bytes[24] != 0x01 || bytes[25] != 0x2A {
            return Err(ImageError::InvalidImage);
        }
        let width = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3FFF);
        let height = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3FFF);
        (width, height)
    } else if chunk == b"VP8L" {
        if bytes.len() < 25 {
            return Err(ImageError::InvalidImage);
        }
        if bytes[20] != 0x2F {
            return Err(ImageError::InvalidImage);
        }
        let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
        let width = (bits & 0x3FFF) + 1;
        let height = ((bits >> 14) & 0x3FFF) + 1;
        (width, height)
    } else {
        return Err(ImageError::InvalidImage);
    };
    if width == 0 || height == 0 {
        return Err(ImageError::InvalidImage);
    }
    Ok((width, height))
}

fn image_stem(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let lower = base.to_ascii_lowercase();
    let (stem, extension) = lower.rsplit_once('.')?;
    if matches!(extension, "jpg" | "jpeg" | "png" | "webp") {
        Some(stem.to_string())
    } else {
        None
    }
}

fn base_name(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

fn video_stem(name: &str) -> String {
    let base = base_name(name).to_ascii_lowercase();
    match base.rsplit_once('.') {
        Some((stem, _)) => stem.to_string(),
        None => base,
    }
}

fn generic_kind(lower_stem: &str) -> Option<ImageKind> {
    match lower_stem {
        "poster" | "folder" | "cover" | "movie" => Some(ImageKind::Poster),
        "fanart" | "backdrop" | "background" => Some(ImageKind::Backdrop),
        "clearlogo" | "logo" => Some(ImageKind::Logo),
        _ => None,
    }
}

fn parse_season_poster_stem(lower_stem: &str) -> Option<u32> {
    if lower_stem == "season-specials-poster" || lower_stem == "season00-poster" {
        return Some(0);
    }
    let rest = lower_stem.strip_prefix("season")?;
    let (number, suffix) = rest.split_once('-')?;
    if suffix != "poster" || number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

fn push_match(
    matches: &mut Vec<(u8, ImageKind, String)>,
    seen: &mut HashSet<(ImageKind, String)>,
    priority: u8,
    kind: ImageKind,
    path: String,
) {
    let key = (kind, path.to_ascii_lowercase());
    if seen.insert(key) {
        matches.push((priority, kind, path));
    }
}

fn finish_matches(mut matches: Vec<(u8, ImageKind, String)>) -> Vec<(ImageKind, String)> {
    matches
        .sort_by_key(|(priority, kind, path)| (*priority, *kind as u8, path.to_ascii_lowercase()));
    matches
        .into_iter()
        .map(|(_, kind, path)| (kind, path))
        .collect()
}

/// Finds artwork for one movie file.
///
/// Generic names are ignored when `shared_folder` is true (multiple movies
/// share the folder). Parent folders are never consulted. `<video>.jpg` is the
/// lowest-priority poster candidate.
pub fn find_movie_images<S: AsRef<str>>(
    video: &str,
    entries: &[S],
    shared_folder: bool,
) -> Vec<(ImageKind, String)> {
    let stem = video_stem(video);
    let mut matches = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        let entry = entry.as_ref();
        let base = base_name(entry);
        let Some(lower_stem) = image_stem(base) else {
            continue;
        };
        if parse_season_poster_stem(&lower_stem).is_some() {
            continue;
        }
        let mapped = if let Some(kind) = generic_kind(&lower_stem) {
            (!shared_folder).then_some((2u8, kind))
        } else if lower_stem == format!("{stem}-poster") {
            Some((0, ImageKind::Poster))
        } else if lower_stem == format!("{stem}-fanart") {
            Some((0, ImageKind::Backdrop))
        } else if lower_stem == format!("{stem}-clearlogo") || lower_stem == format!("{stem}-logo")
        {
            Some((0, ImageKind::Logo))
        } else if lower_stem == stem {
            Some((10, ImageKind::Poster))
        } else {
            None
        };
        if let Some((priority, kind)) = mapped {
            push_match(&mut matches, &mut seen, priority, kind, base.to_string());
        }
    }
    finish_matches(matches)
}

/// Finds show-level artwork in the show folder.
pub fn find_show_images<S: AsRef<str>>(entries: &[S]) -> Vec<(ImageKind, String)> {
    let mut matches = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        let entry = entry.as_ref();
        let base = base_name(entry);
        let Some(lower_stem) = image_stem(base) else {
            continue;
        };
        let Some(kind) = generic_kind(&lower_stem) else {
            continue;
        };
        let priority = match kind {
            ImageKind::Poster => 0,
            ImageKind::Backdrop => 1,
            _ => 2,
        };
        push_match(&mut matches, &mut seen, priority, kind, base.to_string());
    }
    finish_matches(matches)
}

/// Finds artwork for one season.
///
/// Named season posters from the show folder are returned as `../<name>`,
/// while generic `poster`/`folder`/`cover` images from the season folder are
/// returned as plain names, making their folder origin explicit.
pub fn find_season_images<S: AsRef<str>>(
    season: u32,
    show_entries: &[S],
    season_entries: &[S],
) -> Vec<(ImageKind, String)> {
    let mut matches = Vec::new();
    let mut seen = HashSet::new();
    for entry in show_entries {
        let entry = entry.as_ref();
        let base = base_name(entry);
        let Some(lower_stem) = image_stem(base) else {
            continue;
        };
        if parse_season_poster_stem(&lower_stem) == Some(season) {
            push_match(
                &mut matches,
                &mut seen,
                0,
                ImageKind::Poster,
                format!("../{base}"),
            );
        }
    }
    for entry in season_entries {
        let entry = entry.as_ref();
        let base = base_name(entry);
        let Some(lower_stem) = image_stem(base) else {
            continue;
        };
        if matches!(lower_stem.as_str(), "poster" | "folder" | "cover") {
            push_match(
                &mut matches,
                &mut seen,
                1,
                ImageKind::Poster,
                base.to_string(),
            );
        }
    }
    finish_matches(matches)
}

/// Finds episode-specific stills from the episode folder.
pub fn find_episode_images<S: AsRef<str>>(video: &str, entries: &[S]) -> Vec<(ImageKind, String)> {
    let stem = video_stem(video);
    let mut matches = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        let entry = entry.as_ref();
        let base = base_name(entry);
        let Some(lower_stem) = image_stem(base) else {
            continue;
        };
        if parse_season_poster_stem(&lower_stem).is_some() {
            continue;
        }
        if lower_stem == format!("{stem}-thumb") {
            push_match(
                &mut matches,
                &mut seen,
                0,
                ImageKind::Still,
                base.to_string(),
            );
        } else if lower_stem == stem {
            push_match(
                &mut matches,
                &mut seen,
                1,
                ImageKind::Still,
                base.to_string(),
            );
        }
    }
    finish_matches(matches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_ttl_matches_policy() {
        assert_eq!(failure_ttl(&ImageError::NotFound), Some(NOT_FOUND_TTL));
        assert_eq!(failure_ttl(&ImageError::Offline), Some(OFFLINE_TTL));
        assert_eq!(OFFLINE_TTL, Duration::from_secs(20));
        assert_eq!(failure_ttl(&ImageError::Io("disk".into())), None);
        for status in [429, 500, 503, 599] {
            let error = ImageError::HttpStatus(status);
            assert_eq!(failure_ttl(&error), Some(OFFLINE_TTL), "{status}");
        }
        assert_eq!(
            failure_ttl(&ImageError::HttpStatus(403)),
            Some(OTHER_FAILURE_TTL)
        );
        assert_eq!(
            failure_ttl(&ImageError::InvalidImage),
            Some(OTHER_FAILURE_TTL)
        );
    }
}
