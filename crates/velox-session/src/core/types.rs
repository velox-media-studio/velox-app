//! Everything that crosses the boundary of the core: inputs, effects, and the
//! identifiers that link them.

use super::order::Keyed;
use super::props::Prop;
use crate::progress::ProgressSample;
use crate::queue::{PlaysOnItsOwn, QueueStart};
use crate::session::StartAt;
use crate::subtitles::{CompanionEntry, SubtitleTagInfo};
use std::path::PathBuf;
use thiserror::Error;
use velox_model::tracks::{TrackChoice, TrackChoices, TrackSlot};
use velox_player::{
    AfterPlayback, ConnectionLostKind, OpenErrorInfo, PlayerConfig, PlayerEvent, PlayerState,
    QueueMode, SeekMode, SleepTimer,
};
use velox_player::{PictureSettings, SoundSettings, SubtitlePlacement, SubtitleStyle};
use velox_preview::bars::{BarsReport, FoundBars};

macro_rules! ids {
    ($($(#[$meta:meta])* $name:ident),* $(,)?) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub u64);
    )*};
}

ids! {
    /// One try at opening one file. Never reused; a reload is a new attempt.
    AttemptId,
    /// Background work started by the core.
    JobId,
    /// One command queued for the player. Increases in queue order.
    CommandId,
    /// Resolved media kept by the shell.
    MediaId,
    /// A source registered with the local proxy, including its health feed.
    RegistrationId,
    /// A duplicated file descriptor that has not been given to the player.
    DescriptorId,
    /// A prepared subtitle (both files of an index/bitmap pair count as one).
    FileId,
    /// A subtitle location handed in with [`Command::AddSubtitle`].
    SubtitleSourceId,
    /// A caller waiting for [`Effect::Reply`].
    RequestId,
}

/// Why a command was refused. A refused command changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CommandError {
    #[error("invalid argument for {field}: {reason}")]
    InvalidArgument { field: &'static str, reason: String },
    #[error("invalid state: {0}")]
    InvalidState(&'static str),
    #[error("session is closed")]
    Closed,
}

impl CommandError {
    pub(crate) fn invalid(field: &'static str, reason: impl Into<String>) -> Self {
        Self::InvalidArgument {
            field,
            reason: reason.into(),
        }
    }
}

impl From<CommandError> for crate::SessionError {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::InvalidArgument { field, reason } => {
                Self::InvalidArgument { field, reason }
            }
            CommandError::InvalidState(reason) => Self::InvalidState(reason.into()),
            CommandError::Closed => Self::Closed,
        }
    }
}

/// One queue item. `R` is an opaque handle to whatever resolves the media; the
/// core only stores and clones it.
#[derive(Debug, Clone)]
pub struct CoreItem<R> {
    pub key: String,
    pub title: String,
    pub file_id: Option<u64>,
    /// The item before it does not go on to it by itself.
    pub plays_on_its_own: PlaysOnItsOwn,
    pub source: R,
}

impl<R> Keyed for CoreItem<R> {
    fn key(&self) -> &str {
        &self.key
    }

    fn plays_on_its_own(&self) -> PlaysOnItsOwn {
        self.plays_on_its_own
    }
}

/// What an explicit open points at, so the core can validate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenTarget {
    Resolver,
    LocalPath(PathBuf),
    Url(String),
    /// The shell inspects the descriptor and reports what it found.
    Descriptor {
        regular_file: bool,
    },
}

#[derive(Debug, Clone)]
pub struct OpenSpec<R> {
    pub source: R,
    pub target: OpenTarget,
    pub title: Option<String>,
    pub file_id: Option<u64>,
    pub start_at: StartAt,
    pub paused: bool,
}

/// User and platform commands.
#[derive(Debug, Clone)]
pub enum Command<R> {
    Open(OpenSpec<R>),
    OpenQueue {
        items: Vec<CoreItem<R>>,
        start: QueueStart,
        start_at: StartAt,
        paused: bool,
    },
    /// Drops one item. Removing the current one leaves it playing.
    RemoveItem(String),
    /// Like `ReplaceQueue`, for the list opened as `open_id` only.
    ReplaceQueueFor {
        open_id: u64,
        items: Vec<CoreItem<R>>,
    },
    ReplaceQueue(Vec<CoreItem<R>>),
    MoveItem {
        key: String,
        to: usize,
    },
    SetQueueMode(QueueMode),
    SetAfterPlayback(AfterPlayback),
    SetShuffleSeed(u64),
    Next,
    Previous,
    Jump(String),
    Play,
    Pause,
    TogglePlayPause,
    Stop,
    Retry,
    /// Hides both subtitle lines without changing what is selected. Undone by
    /// the next load or stop.
    SetSubtitlesHidden(bool),
    SeekTo {
        position_ms: u64,
        mode: SeekMode,
    },
    SeekBy {
        delta_ms: i64,
        mode: SeekMode,
    },
    SeekToChapter(u32),
    SetSpeed(f64),
    SetVolume(f64),
    SetMuted(bool),
    SetVideoEnabled(bool),
    SetAudioDelay(i64),
    SetSubtitleDelay(i64),
    SelectAudio(i64),
    SelectSubtitle(Option<i64>),
    SelectSecondarySubtitle(Option<i64>),
    /// Forgets the track choices kept for what is playing.
    ForgetTrackChoices,
    AddSubtitle {
        request: RequestId,
        source: SubtitleSourceId,
        /// Original file name; supplies a missing title or language.
        name: Option<String>,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    },
    /// Adds an audio file beside the video and switches to it.
    AddAudio {
        request: RequestId,
        source: SubtitleSourceId,
        url: String,
        title: Option<String>,
        lang: Option<String>,
    },
    /// Downloads a companion subtitle that the automatic limits skipped.
    CancelCompanionDownload {
        path: String,
    },
    DownloadCompanion {
        request: RequestId,
        path: String,
    },
    SetSleepTimer(SleepTimer),
    ReloadAudioOutput,
    UpdateConfig(Box<PlayerConfig>),
    Foreground,
    Background,
    NetworkChanged,
    Flush(RequestId),
    Close,
    /// Picture, sound, subtitle style, frame and line steps, and the A-B loop.
    Adjust(AdjustCommand),
}

#[derive(Debug, Clone, PartialEq)]
pub enum AdjustCommand {
    Picture(PictureSettings),
    Sound(SoundSettings),
    SubtitleStyle(SubtitleStyle),
    SubtitlePlacement(SubtitlePlacement),
    StepFrame {
        backward: bool,
    },
    /// Jumps to the next or previous subtitle line.
    StepSubtitle {
        backward: bool,
    },
    /// Milliseconds.
    SetLoopStart(u64),
    SetLoopEnd(u64),
    ClearLoop,
}

/// Health of a registered source.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Health {
    #[default]
    Healthy,
    Reconnecting {
        attempts: u32,
    },
    Failed {
        category: ConnectionLostKind,
        message: String,
    },
}

/// Something the player reported on its event thread, in delivery order.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerSignal {
    Event(PlayerEvent),
    Prop(Prop),
    /// Answers [`PlayerCommand::Fence`] for deciding whether a replaced entry
    /// started. `StartFile` precedes the fence; `EndFile` may follow it.
    Fence(u64),
}

/// Successful outcome of a player command.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerReply {
    Done,
    /// Playlist entry created by [`PlayerCommand::Load`].
    Entry(i64),
    /// Values read by [`PlayerCommand::Query`].
    Props(Vec<Prop>),
}

/// Everything that can happen to the session.
#[derive(Debug, Clone)]
pub enum Input<R> {
    Command(Command<R>),
    /// Result of one [`Effect::Player`]. Exactly one per command, in order.
    PlayerReply {
        id: CommandId,
        result: Result<PlayerReply, String>,
    },
    Player(PlayerSignal),
    /// Result of one [`Effect::Start`]. Exactly one per job, even if cancelled.
    JobDone {
        job: JobId,
        result: JobResult,
    },
    /// The newest sample for a file reached the store (or failed to).
    ProgressSaved {
        file_id: u64,
        seq: u64,
        ok: bool,
    },
    SourceHealth {
        registration: RegistrationId,
        health: Health,
    },
    /// The proxy listens on a new address; URLs made earlier are dead.
    ProxyRebound,
    /// The search for black bars has something to say about a media.
    Bars {
        media: MediaId,
        report: BarsReport,
    },
    Timer,
}

/// Background work. Jobs may run in parallel and in any order.
#[derive(Debug, Clone)]
pub enum Work<R> {
    Resolve {
        source: R,
        /// A retry: connect again instead of using what is there.
        again: bool,
    },
    /// Registers a source or duplicates a descriptor, and reads the saved
    /// position of `resume` when present.
    Prepare {
        media: MediaId,
        registration: Option<RegistrationId>,
        resume: Option<u64>,
    },
    /// Asks the proxy whether the source is healthy *now* and whether the last
    /// byte of the file was handed to the player.
    CheckEnd {
        registration: RegistrationId,
    },
    /// Reads how long a local file is *now*. The player keeps reporting the
    /// length it had when it was opened.
    MeasureFile {
        media: MediaId,
    },
    /// Checks the proxy listener after returning to the foreground, and whether
    /// the player's connection through `registration` went with an old one.
    ProbeProxy {
        registration: Option<RegistrationId>,
    },
    /// Finds and prepares subtitles next to a local file.
    ScanLocalSubtitles {
        media: MediaId,
    },
    ListCompanions {
        media: MediaId,
        dir: String,
    },
    DownloadCompanion {
        media: MediaId,
        path: String,
        /// Bitmap half of an index/bitmap pair.
        pair: Option<String>,
        byte_cap: Option<u64>,
    },
    PrepareSubtitle {
        source: SubtitleSourceId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompanionKind {
    None,
    /// Next to a local video; found by one directory scan.
    Local,
    /// Behind a provider; listed and downloaded step by step.
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub media: MediaId,
    pub filename: String,
    pub companions: CompanionKind,
    /// The library file that was picked, when the resolver chooses one.
    pub file_id: Option<u64>,
}

/// How the player reaches the media. Decides who owns what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Direct,
    Descriptor(DescriptorId),
    Proxy(RegistrationId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub url: String,
    pub route: Route,
    /// Saved position and duration of the requested file, unless completed.
    pub resume: Option<(u64, Option<u64>)>,
    /// What was chosen before for this media, when it keeps track choices.
    pub recalled: Option<Box<Recalled>>,
    /// The black bars found in this file before.
    pub bars: Option<Box<FoundBars>>,
}

/// What was chosen before for a media.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recalled {
    pub choices: TrackChoices,
    /// Delays kept for this very file.
    pub audio_delay_ms: i64,
    pub subtitle_delay_ms: i64,
}

/// A change to what is kept for a media.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackWrite {
    Choice(TrackSlot, TrackChoice),
    /// Zero removes what was kept.
    AudioDelay(i64),
    SubtitleDelay(i64),
    /// Drops the choices; the delays of the file stay.
    Forget,
    /// The black bars of the file.
    Bars(FoundBars),
}

/// What the proxy knows at the moment the player reports the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndEvidence {
    pub healthy: bool,
    pub delivered_to_end: bool,
}

/// A subtitle file ready for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleFile {
    pub file: FileId,
    pub path: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedSubtitle {
    pub file: SubtitleFile,
    /// File name next to the video.
    pub name: String,
    pub tags: SubtitleTagInfo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobResult {
    Cancelled,
    Failed(OpenErrorInfo),
    Resolved(Resolved),
    Prepared(Prepared),
    End(EndEvidence),
    Measured(Option<u64>),
    Probed { rebound: bool },
    Scanned(Vec<ScannedSubtitle>),
    Listed(Vec<CompanionEntry>),
    Subtitle(SubtitleFile),
}

/// Something the shell owns and must let go of exactly once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Resource {
    Media(MediaId),
    Registration(RegistrationId),
    Descriptor(DescriptorId),
    /// The cache may evict the file(s) from now on.
    Subtitle(FileId),
    /// An added audio file, and the descriptor it may be read from.
    Audio(SubtitleSourceId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoTrack {
    Off,
    Auto,
    Id(i64),
}

/// Track choice written into the load options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoadTrack {
    #[default]
    Auto,
    Off,
    Id(i64),
}

/// Complete parameters of one load, computed from what the user wants. Nothing
/// is inherited from the previous file.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadParams {
    pub attempt: AttemptId,
    pub url: String,
    pub title: String,
    pub start_ms: Option<u64>,
    pub paused: bool,
    pub speed: f64,
    pub volume: f64,
    pub muted: bool,
    pub video: bool,
    pub audio: LoadTrack,
    pub subtitle: LoadTrack,
    pub secondary_subtitle: LoadTrack,
    /// Languages to prefer for this file only, instead of the settings.
    pub audio_languages: Option<String>,
    pub subtitle_languages: Option<String>,
    pub audio_delay_ms: i64,
    pub subtitle_delay_ms: i64,
    /// The `video-crop` to start with; empty cuts nothing.
    pub video_crop: String,
    /// Whether starting and seeking gather data first, as running out does.
    pub gather_first: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekTarget {
    Absolute(u64),
    /// Kept relative so keyframe seeks move in the requested direction.
    Relative(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryKind {
    /// Everything shown to the user; read once per loaded file.
    Full,
    /// Position, duration, end-of-file, and seeking.
    Position,
}

/// Commands executed strictly in order by one player thread.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerCommand {
    Load(Box<LoadParams>),
    Stop,
    SetPaused(bool),
    SetSpeed(f64),
    SetVolume(f64),
    SetMuted(bool),
    /// How much to buffer before playing on after running out, in
    /// milliseconds.
    SetCacheWait(u64),
    SetVideo(VideoTrack),
    SetAudio(i64),
    SetSubtitle(Option<i64>),
    SetSecondarySubtitle(Option<i64>),
    SetAudioDelay(i64),
    SetSubtitleDelay(i64),
    SetSubtitlesHidden(bool),
    Seek {
        target: SeekTarget,
        mode: SeekMode,
    },
    AddSubtitle {
        path: String,
        title: String,
        lang: String,
        select: bool,
    },
    AddAudio {
        url: String,
        title: String,
        lang: String,
        select: bool,
    },
    ReloadAudio,
    SetOption {
        name: String,
        value: String,
    },
    Query(QueryKind),
    Fence(u64),
    /// A player command that needs no special handling.
    Run(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The media the request was for is gone, or the session closed.
    Cancelled,
    Failed(OpenErrorInfo),
    Player(String),
}

/// What the shell must do, in the order given.
#[derive(Debug, Clone)]
pub enum Effect<R> {
    Player {
        id: CommandId,
        command: PlayerCommand,
    },
    Start {
        job: JobId,
        work: Work<R>,
    },
    /// Asks a job to stop early. Its result is still delivered.
    Cancel(JobId),
    Save {
        seq: u64,
        sample: ProgressSample,
    },
    /// Replaces the only timer. `None` clears it.
    SetTimer(Option<u64>),
    /// Something other than the position changed.
    Publish(Box<PlayerState>),
    PublishPosition {
        position_ms: u64,
        buffered_ms: Option<u64>,
        open_id: u64,
    },
    Release(Resource),
    /// Keep a change to the track choices or delays of `media`.
    Remember {
        media: MediaId,
        write: TrackWrite,
    },
    /// Playback needs the connection, or no longer does: subtitle downloads
    /// wait while this is true.
    HoldSubtitles(bool),
    /// Skip the backoff of a registered source and announce its health again.
    RetrySource(RegistrationId),
    /// Drops opaque handles outside the lock.
    Discard(Vec<R>),
    Reply {
        request: RequestId,
        result: Result<(), RequestError>,
    },
    /// Everything is released, saved, and answered. Emitted once.
    Closed,
}
