//! A source with a delay and a decoder that reads from it.

#![allow(dead_code)]

use bytes::Bytes;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use velox_preview::{
    FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame, GrabberFactory, GrabberInfo,
    PreviewEvent, PreviewInput, PreviewListener,
};
use velox_protocol::source::BoxFuture;
use velox_protocol::{MediaSource, ProtocolError};

pub const MB: u64 = 1024 * 1024;

pub struct FakeSource {
    pub length: u64,
    /// The bytes that can really be read; less than `length` once shrunk.
    pub real: AtomicU64,
    pub delay_ms: AtomicU64,
    pub silent: AtomicBool,
    /// Offset and size of every read asked for.
    pub reads: Mutex<Vec<(u64, usize)>>,
}

impl FakeSource {
    pub fn new(length: u64) -> Arc<Self> {
        Arc::new(Self {
            length,
            real: AtomicU64::new(length),
            delay_ms: AtomicU64::new(0),
            silent: AtomicBool::new(false),
            reads: Mutex::new(Vec::new()),
        })
    }

    pub fn sizes(&self) -> Vec<usize> {
        self.reads.lock().unwrap().iter().map(|r| r.1).collect()
    }
}

pub fn byte_at(offset: u64) -> u8 {
    (offset % 251) as u8
}

impl MediaSource for FakeSource {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        None
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.length
    }

    fn content_type(&self) -> &str {
        "video/x-matroska"
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            self.reads.lock().unwrap().push((offset, len));
            if self.silent.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            let delay = self.delay_ms.load(Ordering::SeqCst);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let end = (offset + len as u64).min(self.real.load(Ordering::SeqCst));
            Ok((offset..end.max(offset))
                .map(byte_at)
                .collect::<Vec<_>>()
                .into())
        })
    }
}

/// What the decoders made by one factory did.
#[derive(Default)]
pub struct Log {
    pub created: AtomicUsize,
    pub closed: AtomicUsize,
    pub grabs: Mutex<Vec<GrabRequest>>,
    /// Calls that overlapped another call on the same decoder.
    pub overlapped: AtomicUsize,
}

#[derive(Clone)]
pub struct Plan {
    pub keyframe_every_ms: u64,
    pub duration_ms: u64,
    /// Bytes each frame reads.
    pub frame_bytes: u64,
    pub decode: Duration,
    /// How much longer an exact frame takes; it can be given up meanwhile.
    pub exact_decode: Duration,
    pub open_error: Option<GrabError>,
    pub grab_error: Option<GrabError>,
    pub panics: bool,
    pub size: (u32, u32),
    /// Rows of black above and below the content of each frame.
    pub bar: u32,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            keyframe_every_ms: 10_000,
            duration_ms: 3_600_000,
            frame_bytes: 4_096,
            decode: Duration::ZERO,
            exact_decode: Duration::ZERO,
            open_error: None,
            grab_error: None,
            panics: false,
            size: (64, 36),
            bar: 0,
        }
    }
}

pub struct FakeFactory {
    pub plan: Mutex<Plan>,
    pub log: Arc<Log>,
}

impl FakeFactory {
    pub fn new(plan: Plan) -> Arc<Self> {
        Arc::new(Self {
            plan: Mutex::new(plan),
            log: Arc::default(),
        })
    }
}

impl GrabberFactory for FakeFactory {
    fn create(&self) -> Result<Arc<dyn FrameGrabber>, GrabError> {
        self.log.created.fetch_add(1, Ordering::SeqCst);
        Ok(Arc::new(FakeGrabber {
            plan: self.plan.lock().unwrap().clone(),
            log: Arc::clone(&self.log),
            input: Mutex::new(None),
            inside: AtomicBool::new(false),
        }))
    }
}

struct FakeGrabber {
    plan: Plan,
    log: Arc<Log>,
    input: Mutex<Option<Arc<PreviewInput>>>,
    inside: AtomicBool,
}

impl FakeGrabber {
    fn enter(&self) {
        if self.inside.swap(true, Ordering::SeqCst) {
            self.log.overlapped.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn leave(&self) {
        self.inside.store(false, Ordering::SeqCst);
    }

    fn frame(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError> {
        assert!(!self.plan.panics, "decoder asked to panic");
        if let Some(error) = &self.plan.grab_error {
            return Err(error.clone());
        }
        let time_ms = match request {
            GrabRequest::Exact { ms } => ms,
            GrabRequest::Keyframe { ms } => ms - ms % self.plan.keyframe_every_ms,
        };
        let input = self.input.lock().unwrap().clone().ok_or(GrabError::Read)?;
        let at = time_ms * input.len() / self.plan.duration_ms;
        input.read(at, self.plan.frame_bytes as usize)?;
        std::thread::sleep(self.plan.decode);
        if matches!(request, GrabRequest::Exact { .. }) {
            let started = Instant::now();
            while started.elapsed() < self.plan.exact_decode {
                if input.is_cancelled() {
                    return Err(GrabError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let (width, height) = self.plan.size;
        let mut bgra = vec![(time_ms / 1000) as u8; (width * height * 4) as usize];
        if self.plan.bar > 0 {
            bgra.fill(200);
            let bar = (self.plan.bar * width * 4) as usize;
            let end = bgra.len();
            bgra[..bar].fill(0);
            bgra[end - bar..].fill(0);
        }
        Ok(GrabbedFrame {
            time_ms,
            width,
            height,
            bgra,
        })
    }
}

impl FrameGrabber for FakeGrabber {
    fn open(
        &self,
        input: Arc<PreviewInput>,
        _options: GrabOptions,
    ) -> Result<GrabberInfo, GrabError> {
        self.enter();
        input.read(0, 1024)?;
        *self.input.lock().unwrap() = Some(input);
        self.leave();
        if let Some(error) = &self.plan.open_error {
            return Err(error.clone());
        }
        let every = self.plan.keyframe_every_ms;
        Ok(GrabberInfo {
            duration_ms: Some(self.plan.duration_ms),
            keyframes_ms: (0..self.plan.duration_ms / every)
                .map(|i| i * every)
                .collect(),
        })
    }

    fn grab(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError> {
        self.enter();
        self.log.grabs.lock().unwrap().push(request);
        let frame = self.frame(request);
        self.leave();
        frame
    }

    fn close(&self) {
        self.enter();
        self.log.closed.fetch_add(1, Ordering::SeqCst);
        self.leave();
    }
}

/// Keeps the events and when they arrived.
#[derive(Default)]
pub struct Events {
    pub seen: Mutex<Vec<(Instant, PreviewEvent)>>,
}

impl PreviewListener for Events {
    fn on_preview(&self, event: PreviewEvent) {
        self.seen.lock().unwrap().push((Instant::now(), event));
    }
}

impl Events {
    pub fn pictures(&self) -> Vec<(u64, u64)> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(_, event)| match event {
                PreviewEvent::Picture {
                    for_ms, time_ms, ..
                } => Some((*for_ms, *time_ms)),
                PreviewEvent::Unavailable { .. } => None,
            })
            .collect()
    }

    pub fn all(&self) -> Vec<PreviewEvent> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.1.clone())
            .collect()
    }
}

pub fn wait_until(patience: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + patience;
    while !done() {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}
