//! What the platform implements: decoding one frame of a file.

use crate::input::PreviewInput;
use std::sync::Arc;
use thiserror::Error;

/// How the pictures are wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrabOptions {
    /// Longest side of the picture in pixels.
    pub longest_side: u32,
    /// Use the hardware decoder when there is one.
    pub hardware: bool,
}

impl Default for GrabOptions {
    fn default() -> Self {
        Self {
            longest_side: 640,
            hardware: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrabberInfo {
    pub duration_ms: Option<u64>,
    /// Times of the keyframes. Empty for a file without an index.
    pub keyframes_ms: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrabRequest {
    /// The keyframe at or before `ms`.
    Keyframe { ms: u64 },
    /// The frame at `ms`, decoded from the keyframe before it.
    Exact { ms: u64 },
}

impl GrabRequest {
    pub fn ms(self) -> u64 {
        match self {
            Self::Keyframe { ms } | Self::Exact { ms } => ms,
        }
    }
}

/// One frame, already scaled down, converted to SDR and turned upright.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrabbedFrame {
    pub time_ms: u64,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows without padding.
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GrabError {
    #[error("this file cannot give pictures")]
    Unsupported,
    #[error("the file could not be read")]
    Read,
    #[error("cancelled")]
    Cancelled,
    #[error("no picture: {0}")]
    Failed(String),
}

/// A decoder for the frames of one file.
///
/// All calls come from one thread, never two at a time. `close` is the last
/// call. Reads go through the [`PreviewInput`] handed to `open`; they block,
/// and fail once the pictures are no longer wanted.
pub trait FrameGrabber: Send + Sync {
    fn open(
        &self,
        input: Arc<PreviewInput>,
        options: GrabOptions,
    ) -> Result<GrabberInfo, GrabError>;
    fn grab(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError>;
    fn close(&self);
}

/// Makes a new decoder for each file.
pub trait GrabberFactory: Send + Sync {
    fn create(&self) -> Result<Arc<dyn FrameGrabber>, GrabError>;
}
