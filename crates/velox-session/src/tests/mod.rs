use super::*;
use crate::progress::{InMemoryProgressStore, ProgressSample, ProgressStore};
use crate::subtitles::{
    classify_subtitle_suffix, prepare_local_subtitle, prepare_subtitle_bytes,
    scan_companion_subtitles,
};
use crate::{ManualClock, OpenRequest, SessionOptions, StartAt, SubtitleLocation};
use bytes::Bytes;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_player::{
    ConnectionLostKind, ConnectionState, EndFileReason, MpvBridge, PlaybackStatus, PlayerConfig,
    PlayerEvent, PlayerListener, PlayerState, PropertyFormat, PropertyValue, SeekMode,
};
use velox_protocol::source::BoxFuture;
use velox_protocol::{ErrorCategory, MediaSource, ProtocolError};

pub(crate) mod async_open_tests;
mod audio_file_tests;
mod bars_tests;
pub(crate) mod concurrency_tests;
mod end_of_item_tests;
pub(crate) mod fakes;
mod hooks;
mod network_tests;
mod open_failure_tests;
mod pending_tests;
mod preview_tests;
pub(crate) mod progress_tests;
pub(crate) mod queue_tests;
mod real_reconnect;
pub(crate) mod remote_subtitle_tests;
mod resource_tests;
pub(crate) mod session_tests;
pub(crate) mod shell_tests;
pub(crate) mod sleep_tests;
pub(crate) mod subtitle_tests;
pub(crate) mod support;
mod watch_tests;
