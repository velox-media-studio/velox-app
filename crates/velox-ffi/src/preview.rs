//! Seek bar pictures for the apps. The frames are decoded by the playback
//! library itself, so the platform brings only the listener.

#[cfg(unix)]
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
#[cfg(unix)]
use std::sync::Arc;

#[cfg(unix)]
use velox_session::{
    CFrameGrabberFactory, FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame,
    GrabberFactory, GrabberInfo, PreviewEvent, PreviewInput, PreviewListener, PreviewSetup,
};
use velox_session::{PreviewCache, PreviewPolicy, UnavailableReason};

#[cfg(unix)]
use crate::panic_message;
use crate::{session_error, FfiPlayerSession, VeloxFfiError};

/// A picture for the seek bar.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiPreviewPicture {
    /// The open it belongs to, as in the player state.
    pub open_id: u64,
    /// The position that was asked for.
    pub for_ms: u64,
    /// The position of the picture itself.
    pub time_ms: u64,
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Why there is no picture to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPreviewUnavailable {
    AudioOnly,
    NotSeekable,
    UnknownDuration,
    Transcoding,
    Disabled,
    Unsupported,
    ReadFailed,
}

impl From<UnavailableReason> for FfiPreviewUnavailable {
    fn from(reason: UnavailableReason) -> Self {
        match reason {
            UnavailableReason::AudioOnly => Self::AudioOnly,
            UnavailableReason::NotSeekable => Self::NotSeekable,
            UnavailableReason::UnknownDuration => Self::UnknownDuration,
            UnavailableReason::Transcoding => Self::Transcoding,
            UnavailableReason::Disabled => Self::Disabled,
            UnavailableReason::Unsupported => Self::Unsupported,
            UnavailableReason::ReadFailed => Self::ReadFailed,
        }
    }
}

/// Called on a thread of its own, one call at a time.
#[uniffi::export(callback_interface)]
pub trait FfiPreviewListener: Send + Sync {
    fn on_picture(&self, picture: FfiPreviewPicture);
    fn on_unavailable(&self, open_id: u64, reason: FfiPreviewUnavailable);
}

#[cfg(unix)]
struct Adapter(Box<dyn FfiPreviewListener>);

#[cfg(unix)]
impl PreviewListener for Adapter {
    fn on_preview(&self, event: PreviewEvent) {
        let delivered = catch_unwind(AssertUnwindSafe(|| match event {
            PreviewEvent::Picture {
                open_id,
                for_ms,
                time_ms,
                jpeg,
                width,
                height,
            } => self.0.on_picture(FfiPreviewPicture {
                open_id,
                for_ms,
                time_ms,
                jpeg: Arc::unwrap_or_clone(jpeg),
                width,
                height,
            }),
            PreviewEvent::Unavailable { open_id, reason } => {
                self.0.on_unavailable(open_id, reason.into())
            }
        }));
        if let Err(payload) = delivered {
            let message = panic_message(payload);
            tracing::error!(%message, "native preview listener panicked");
        }
    }
}

/// What the user and the device allow.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct FfiPreviewPolicy {
    #[uniffi(default = true)]
    pub enabled: bool,
    /// Turn off on a mobile network, on low power or when the device is hot.
    /// The picture under the finger is fetched all the same.
    #[uniffi(default = true)]
    pub fetch_ahead: bool,
}

/// The decoders for seek bar pictures and the black bar search, with a line in
/// the device log when one opens or closes.
#[cfg(unix)]
pub(crate) fn grabber_factory() -> Arc<dyn GrabberFactory> {
    Arc::new(LoggedFactory(CFrameGrabberFactory::new()))
}

#[cfg(unix)]
struct LoggedFactory(CFrameGrabberFactory);

#[cfg(unix)]
impl GrabberFactory for LoggedFactory {
    fn create(&self) -> Result<Arc<dyn FrameGrabber>, GrabError> {
        Ok(Arc::new(LoggedGrabber(self.0.create()?)))
    }
}

#[cfg(unix)]
struct LoggedGrabber(Arc<dyn FrameGrabber>);

#[cfg(unix)]
impl FrameGrabber for LoggedGrabber {
    fn open(
        &self,
        input: Arc<PreviewInput>,
        options: GrabOptions,
    ) -> Result<GrabberInfo, GrabError> {
        let (hardware, side) = (options.hardware, options.longest_side);
        let opened = self.0.open(input, options);
        velox_player::mpv_log::info(|| {
            format!(
                "preview decoder open hardware={hardware} side={side} ok={}",
                opened.is_ok()
            )
        });
        opened
    }

    fn grab(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError> {
        self.0.grab(request)
    }

    fn close(&self) {
        self.0.close();
        velox_player::mpv_log::info(|| "preview decoder closed".to_owned());
    }
}

#[uniffi::export]
impl FfiPlayerSession {
    /// Turns seek bar pictures on, or off with `None`. A playback library
    /// without the frame functions answers `Unsupported`.
    pub fn set_preview_listener(
        &self,
        listener: Option<Box<dyn FfiPreviewListener>>,
    ) -> Result<(), VeloxFfiError> {
        #[cfg(unix)]
        let setup = listener.map(|listener| PreviewSetup {
            factory: grabber_factory(),
            listener: Arc::new(Adapter(listener)),
            options: GrabOptions::default(),
        });
        #[cfg(not(unix))]
        let setup = {
            let _ = listener;
            None
        };
        self.inner.set_preview(setup).map_err(session_error)
    }

    /// The finger is at `position_ms` on the seek bar. Does not block.
    pub fn preview_at(&self, position_ms: u64) {
        self.inner.preview_at(position_ms);
    }

    /// The finger was lifted.
    pub fn preview_end(&self) {
        self.inner.preview_end();
    }

    pub fn set_preview_policy(&self, policy: FfiPreviewPolicy) {
        self.inner.set_preview_policy(PreviewPolicy {
            enabled: policy.enabled,
            fetch_ahead: policy.fetch_ahead,
        });
    }
}

/// Bytes the kept seek bar pictures take on disk. Needs no player.
#[uniffi::export]
pub fn preview_cache_size(cache_dir: String) -> u64 {
    PreviewCache::new(Path::new(&cache_dir)).size()
}

/// Removes the compiled shaders kept for the next launch.
#[uniffi::export]
pub fn clear_shader_cache(cache_dir: String) {
    velox_session::shader_cache::clear(Path::new(&cache_dir));
}

/// Removes the kept pictures. Safe while a player is writing them.
#[uniffi::export]
pub fn clear_preview_cache(cache_dir: String) {
    PreviewCache::new(Path::new(&cache_dir)).clear();
}
