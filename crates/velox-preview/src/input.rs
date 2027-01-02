//! The file as the decoder reads it: blocking, in chunks sized for keyframes.
//!
//! This reads the source directly, not through the playback proxy, and takes
//! nothing from the playback buffer.

use crate::grabber::GrabError;
use crate::lock;
use bytes::Bytes;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use velox_protocol::MediaSource;

const MIN_CHUNK: u64 = 64 * 1024;
const MAX_CHUNK: u64 = 2 * 1024 * 1024;
/// Asked for beyond what the decoder expects to read.
const EXPECTED_MARGIN: u64 = 4 * 1024;
/// Recently read chunks that are kept.
const KEPT_BYTES: usize = 8 * 1024 * 1024;
/// Largest single read a decoder gets.
const MAX_READ: u64 = 16 * 1024 * 1024;
/// A source that says nothing for this long cannot be read.
const SILENCE: Duration = Duration::from_secs(10);
/// Smaller reads say more about the round trip than about the line.
const TIMED_BYTES: usize = 32 * 1024;
const TIMED_READS: usize = 16;

/// Random access to the file for a [`crate::FrameGrabber`].
pub struct PreviewInput {
    source: Arc<dyn MediaSource>,
    runtime: Handle,
    cancel: CancellationToken,
    silence: Duration,
    /// Gives up the frame being grabbed, and only that.
    frame: Mutex<FrameCancel>,
    state: Mutex<State>,
}

#[derive(Default)]
struct FrameCancel {
    token: CancellationToken,
    deadline: Option<Instant>,
}

impl FrameCancel {
    fn is_cancelled(&self) -> bool {
        self.token.is_cancelled() || self.deadline.is_some_and(|at| Instant::now() >= at)
    }
}

#[derive(Default)]
struct State {
    /// Offset and data, the most recently used last.
    chunks: VecDeque<(u64, Bytes)>,
    kept: usize,
    /// Where the last fetch ended; a fetch from here is reading on.
    fetched_to: Option<u64>,
    follow: u64,
    /// The range the decoder said it reads next.
    expected: Option<(u64, u64)>,
    /// What the last keyframe took to decode.
    keyframe_bytes: Option<u64>,
    /// Since the frame being grabbed was started.
    served: u64,
    fetched: u64,
    timings: VecDeque<(usize, Duration)>,
}

impl PreviewInput {
    pub fn new(source: Arc<dyn MediaSource>, runtime: Handle, cancel: CancellationToken) -> Self {
        Self::with_silence(source, runtime, cancel, SILENCE)
    }

    /// Like [`PreviewInput::new`], giving up on a silent source sooner or later.
    pub fn with_silence(
        source: Arc<dyn MediaSource>,
        runtime: Handle,
        cancel: CancellationToken,
        silence: Duration,
    ) -> Self {
        Self {
            source,
            runtime,
            cancel,
            silence,
            frame: Mutex::default(),
            state: Mutex::new(State::default()),
        }
    }

    /// Size of the file in bytes.
    pub fn len(&self) -> u64 {
        self.source.content_length()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the pictures, or the frame being grabbed, are no longer wanted;
    /// every read fails while so.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled() || lock(&self.frame).is_cancelled()
    }

    /// The decoder is about to read `length` bytes from `offset`, so a fetch
    /// in there asks for all of it at once.
    pub fn expect(&self, offset: u64, length: u64) {
        lock(&self.state).expected = (length > 0).then(|| (offset, offset.saturating_add(length)));
    }

    /// Up to `len` bytes from `offset`, blocking. Shorter only at the end of
    /// the file, so an empty answer is the end. Must not be called from an
    /// async runtime's thread.
    pub fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, GrabError> {
        if self.is_cancelled() {
            return Err(GrabError::Cancelled);
        }
        let end = offset
            .saturating_add((len as u64).min(MAX_READ))
            .min(self.len());
        let mut out = Vec::with_capacity(end.saturating_sub(offset) as usize);
        while offset + (out.len() as u64) < end {
            let at = offset + out.len() as u64;
            if self.copy_kept(at, end, &mut out) {
                continue;
            }
            match self.fetch(at, end - at) {
                Ok(()) => {}
                // What there is comes first; the next call meets the error.
                Err(GrabError::Read) if !out.is_empty() => break,
                Err(error) => return Err(error),
            }
        }
        lock(&self.state).served += out.len() as u64;
        Ok(out)
    }

    fn copy_kept(&self, at: u64, end: u64, out: &mut Vec<u8>) -> bool {
        let mut state = lock(&self.state);
        let Some(found) = state
            .chunks
            .iter()
            .position(|(start, data)| *start <= at && at < start + data.len() as u64)
        else {
            return false;
        };
        let Some(chunk) = state.chunks.remove(found) else {
            return false;
        };
        let from = (at - chunk.0) as usize;
        let to = (end - chunk.0).min(chunk.1.len() as u64) as usize;
        out.extend_from_slice(&chunk.1[from..to]);
        state.chunks.push_back(chunk);
        true
    }

    fn fetch(&self, at: u64, wanted: u64) -> Result<(), GrabError> {
        let size = self.chunk_size(at, wanted);
        let started = Instant::now();
        let (frame, deadline) = {
            let frame = lock(&self.frame);
            (frame.token.clone(), frame.deadline)
        };
        let data = self.runtime.block_on(async {
            let late = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => Err(GrabError::Cancelled),
                _ = frame.cancelled() => Err(GrabError::Cancelled),
                _ = late => Err(GrabError::Cancelled),
                read = tokio::time::timeout(self.silence, self.source.read_at(at, size as usize)) => {
                    match read {
                        Ok(Ok(data)) => Ok(data),
                        Ok(Err(_)) | Err(_) => Err(GrabError::Read),
                    }
                }
            }
        })?;
        // Nothing before the reported end: the file got shorter.
        if data.is_empty() {
            return Err(GrabError::Read);
        }
        let data = data.slice(..data.len().min(size as usize));
        let mut state = lock(&self.state);
        state.fetched += data.len() as u64;
        state.fetched_to = Some(at + data.len() as u64);
        if data.len() >= TIMED_BYTES {
            state.timings.push_back((data.len(), started.elapsed()));
            if state.timings.len() > TIMED_READS {
                state.timings.pop_front();
            }
        }
        state.kept += data.len();
        state.chunks.push_back((at, data));
        while state.kept > KEPT_BYTES && state.chunks.len() > 1 {
            if let Some((_, old)) = state.chunks.pop_front() {
                state.kept -= old.len();
            }
        }
        Ok(())
    }

    /// Reading more than needed costs more than asking once more, so a fetch
    /// starts at what the last keyframe took and grows only while reading on.
    fn chunk_size(&self, at: u64, wanted: u64) -> u64 {
        let line_speed = self.line_speed();
        let mut state = lock(&self.state);
        let first = state
            .keyframe_bytes
            .map_or(MIN_CHUNK, |bytes| bytes.saturating_mul(115) / 100)
            .clamp(MIN_CHUNK, MAX_CHUNK);
        let expected = state
            .expected
            .filter(|&(from, to)| from <= at && at < to)
            .map(|(_, to)| {
                let rest = to - at;
                rest.saturating_add(rest / 16 + EXPECTED_MARGIN)
                    .min(MAX_CHUNK)
            });
        let mut size = if let Some(expected) = expected {
            state.follow = MIN_CHUNK;
            expected
        } else if state.fetched_to == Some(at) {
            let size = state.follow.max(MIN_CHUNK);
            state.follow = (size * 2).min(MAX_CHUNK);
            size
        } else {
            state.follow = (first / 4).max(MIN_CHUNK);
            first
        };
        size = size.max(wanted.min(MAX_CHUNK));
        // Never so much that a slow line looks silent.
        if let Some(speed) = line_speed {
            let in_time = speed.saturating_mul(self.silence.as_secs().max(1) / 2);
            size = size.min(in_time.max(MIN_CHUNK));
        }
        // Up to the next chunk that is already here.
        for (start, _) in &state.chunks {
            if *start > at {
                size = size.min(start - at);
            }
        }
        size.min(self.len() - at)
    }

    /// Starts a frame, which is given up once `token` is cancelled or after
    /// `deadline`.
    pub(crate) fn begin_grab(&self, token: CancellationToken, deadline: Option<Instant>) {
        *lock(&self.frame) = FrameCancel { token, deadline };
        let mut state = lock(&self.state);
        state.served = 0;
        state.fetched = 0;
    }

    /// Ends a frame and returns the bytes it had to fetch.
    pub(crate) fn end_grab(&self, keyframe: bool) -> u64 {
        *lock(&self.frame) = FrameCancel::default();
        let mut state = lock(&self.state);
        if keyframe && state.served > 0 {
            state.keyframe_bytes = Some(state.served);
        }
        state.fetched
    }

    /// Bytes per second the recent reads arrived at.
    pub(crate) fn line_speed(&self) -> Option<u64> {
        let state = lock(&self.state);
        let bytes: usize = state.timings.iter().map(|(bytes, _)| bytes).sum();
        let time: Duration = state.timings.iter().map(|(_, time)| *time).sum();
        (bytes > 0).then(|| (bytes as f64 / time.as_secs_f64().max(1e-6)) as u64)
    }
}
