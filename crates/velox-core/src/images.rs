//! Artwork loading orchestration and source file reader adapter.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_library::{ImageLoadError, ImageLoader, ImageSources, LoadedImage, SourceReadError};
use velox_protocol::source::BoxFuture;
use velox_sources::{SourceError, SourceManager};

/// One wish for one image. Dropping it cancels the request.
pub struct ImageRequest {
    images: ImageLoader,
    image_id: u64,
    min_width_px: u32,
    cancel: CancellationToken,
}

impl ImageRequest {
    pub(crate) fn new(images: ImageLoader, image_id: u64, min_width_px: u32) -> Self {
        Self {
            images,
            image_id,
            min_width_px,
            cancel: CancellationToken::new(),
        }
    }

    /// Returns the image, fetching it first if it is not cached.
    pub async fn load(&self) -> Result<LoadedImage, ImageLoadError> {
        self.images
            .load(self.image_id, self.min_width_px, &self.cancel)
            .await
    }

    /// Cancels this request immediately.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for ImageRequest {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Reads image files through the source manager.
pub(crate) struct SourceFiles(pub(crate) Arc<SourceManager>);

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
