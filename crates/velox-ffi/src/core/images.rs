//! Artwork for the app: it asks by image id and gets a file it can open.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_library::{ImageLoadError, ImageLoader, ImageSources, LoadedImage, SourceReadError};
use velox_protocol::source::BoxFuture;
use velox_sources::{SourceError, SourceManager};

use super::FfiCore;

/// Why an image could not be had.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiImageError {
    /// There is no such image.
    #[error("no image")]
    NotAvailable,
    /// The server or source could not be reached; trying later may work.
    #[error("image cannot be reached")]
    Unreachable,
    /// The data is damaged, too large or in an unsupported format.
    #[error("image is broken or too large")]
    Broken,
    /// The request was cancelled, or the cache was cleared under it.
    #[error("cancelled")]
    Cancelled,
    /// The core is closed.
    #[error("closed")]
    Closed,
    /// The cache or the database could not be read or written.
    #[error("image cache storage failed")]
    Storage,
}

impl From<ImageLoadError> for FfiImageError {
    fn from(error: ImageLoadError) -> Self {
        match error {
            ImageLoadError::NotAvailable => Self::NotAvailable,
            ImageLoadError::Unreachable => Self::Unreachable,
            ImageLoadError::Broken => Self::Broken,
            ImageLoadError::Cancelled => Self::Cancelled,
            ImageLoadError::Closed => Self::Closed,
            ImageLoadError::Storage => Self::Storage,
        }
    }
}

/// A file ready to be shown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLoadedImage {
    /// Absolute path inside the cache. Read it straight away: the cache may
    /// drop it later, and asking again brings it back.
    pub path: String,
    pub width: u32,
    pub height: u32,
}

impl From<LoadedImage> for FfiLoadedImage {
    fn from(image: LoadedImage) -> Self {
        Self {
            path: image.path.to_string_lossy().into_owned(),
            width: image.width,
            height: image.height,
        }
    }
}

/// One wish for one image. Releasing it cancels it.
#[derive(uniffi::Object)]
pub struct FfiImageRequest {
    images: ImageLoader,
    image_id: u64,
    min_width_px: u32,
    cancel: CancellationToken,
}

impl Drop for FfiImageRequest {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[uniffi::export]
impl FfiImageRequest {
    /// Returns the image, fetching it first if it is not cached. Call from any
    /// thread.
    pub async fn load(&self) -> Result<FfiLoadedImage, FfiImageError> {
        let image = self
            .images
            .load(self.image_id, self.min_width_px, &self.cancel)
            .await?;
        Ok(image.into())
    }

    /// Makes `load`, running or later, return `Cancelled` at once. The fetch
    /// goes on while another request waits for the same file. Swift does not
    /// pass Task cancellation on to Rust, so the app has to call this.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

#[uniffi::export]
impl FfiCore {
    /// Asks for image `image_id`, as library pages give it, to be shown
    /// `min_width_px` pixels wide. Nothing happens until `load` is called.
    /// Returns at once.
    pub fn image_request(&self, image_id: u64, min_width_px: u32) -> Arc<FfiImageRequest> {
        Arc::new(FfiImageRequest {
            images: self.shared.images.clone(),
            image_id,
            min_width_px,
            cancel: CancellationToken::new(),
        })
    }

    /// Bytes the cached images take on disk.
    pub async fn image_cache_size(&self) -> Result<u64, FfiImageError> {
        if self.shared.is_closed() {
            return Err(FfiImageError::Closed);
        }
        Ok(self.shared.images.cache_size().await?)
    }

    /// Deletes every cached image; they are fetched again when next asked for.
    /// Requests in progress end with `Cancelled`. Pause frames stay.
    pub async fn clear_image_cache(&self) -> Result<(), FfiImageError> {
        Ok(self.shared.images.clear().await?)
    }

    /// Tell the core which source a video is playing from, and `None` when it
    /// stops, so that pictures do not compete with it for bandwidth. Returns
    /// at once.
    pub fn set_playing_source(&self, source_id: Option<u64>) {
        self.shared.images.set_playing_source(source_id);
    }
}

/// Reads image files through the source manager.
pub(super) struct SourceFiles(pub(super) Arc<SourceManager>);

impl ImageSources for SourceFiles {
    fn read<'a>(
        &'a self,
        source_id: u64,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceReadError>> {
        Box::pin(async move {
            match self.0.read_small(source_id, path, max_bytes).await {
                Ok(bytes) => Ok(bytes.into()),
                Err(error) => Err(match error {
                    SourceError::NotFound | SourceError::SourceRemoved => SourceReadError::NotFound,
                    SourceError::Cancelled | SourceError::Storage(_) | SourceError::Other => {
                        SourceReadError::Other
                    }
                    // Anything about reaching or being let into the source.
                    _ => SourceReadError::Offline,
                }),
            }
        })
    }
}
