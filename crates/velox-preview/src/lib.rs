//! The small pictures shown above the finger while the seek bar is dragged.
//!
//! - [`Planner`] decides which frame to fetch next and which one to show.
//! - [`PreviewInput`] reads the file for the platform's frame decoder.
//! - [`PreviewCache`] keeps the pictures of a file in memory and on disk.
//! - [`PreviewEngine`] runs the three on a thread of its own.
//!
//! Decoding one frame is behind [`FrameGrabber`]; `CFrameGrabber` asks the
//! playback library for it.

pub mod bars;
mod cache;
#[cfg(unix)]
mod cframes;
mod encode;
mod engine;
mod grabber;
mod input;
mod outbox;
mod planner;

pub use cache::{Film, PreviewCache, PreviewIdentity, StoredPicture, DISK_LIMIT};
#[cfg(unix)]
pub use cframes::{CFrameGrabber, CFrameGrabberFactory};
pub use engine::{BarsJob, EngineConfig, Opened, Opener, PreviewEngine};
pub use grabber::{
    FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame, GrabberFactory, GrabberInfo,
};
pub use input::PreviewInput;
pub use outbox::{Outbox, PreviewEvent, PreviewListener, Quiet, Sender, UnavailableReason};
pub use planner::{Job, JobKind, Outcome, Planner, PlannerConfig, Playback, Show};

use std::sync::{Mutex, MutexGuard};

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
