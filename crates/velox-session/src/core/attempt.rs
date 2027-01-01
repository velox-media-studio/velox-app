//! Attempts: opening one file from resolution to the load command, and who
//! owns the resources involved.

use super::audio_files::AddedAudio;
use super::memory::Memory;
use super::player::{EndRecheck, PendingSeek, Sent};
use super::props::Mirror;
use super::refill::{Refill, PLAIN_WAIT_MS};
use super::subtitles::{Subtitles, Wish};
use super::waiting::Waiting;
use super::*;
use crate::session::StartAt;
use velox_model::library::is_in_progress;
use velox_player::{
    ConnectionState, MediaTrack, OpenErrorCategory, PlayerErrorInfo, SubtitleRole, TrackType,
};
use velox_preview::bars::FoundBars;

/// The one rule for carrying on where a file was left: at least a minute in and
/// below 90 percent, by the same function the library database uses. Anything
/// else, finished files included, starts over.
fn resumable(saved: (u64, Option<u64>)) -> bool {
    is_in_progress(saved.0, saved.1.unwrap_or(0))
}

/// Where an attempt should start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartRule {
    Beginning,
    Position(u64),
    /// Saved position of an unfinished file, whatever it is.
    Resume,
    /// Saved position of a file that is in progress by the library's rule.
    Auto,
}

impl From<StartAt> for StartRule {
    fn from(start: StartAt) -> Self {
        match start {
            StartAt::Beginning => Self::Beginning,
            StartAt::Position(ms) => Self::Position(ms),
            StartAt::Resume => Self::Resume,
        }
    }
}

impl StartRule {
    fn needs_saved_position(self) -> bool {
        matches!(self, Self::Resume | Self::Auto)
    }

    /// Settles the rule once the saved position is known.
    fn settle(self, saved: Option<(u64, Option<u64>)>) -> Self {
        let Some((position, duration)) = saved else {
            return match self {
                Self::Resume | Self::Auto => Self::Beginning,
                fixed => fixed,
            };
        };
        match self {
            Self::Resume => Self::Position(position),
            Self::Auto if resumable((position, duration)) => Self::Position(position),
            Self::Auto => Self::Beginning,
            fixed => fixed,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Phase {
    Resolving(JobId),
    Preparing(JobId),
    /// The load command is queued or the player is opening the file.
    Loading(CommandId),
    Loaded,
    /// The end was confirmed. The player still shows the last frame.
    Ended,
    /// Resolving, preparing, or the load command failed.
    OpenFailed(velox_player::OpenErrorInfo),
    /// The player could not open the file or playback broke off.
    PlayFailed(PlayerErrorInfo),
}

/// Who is being opened.
#[derive(Debug, Clone)]
pub(super) struct Origin<R> {
    /// Queue key. Stays set when the item is removed from the queue.
    pub key: String,
    pub source: R,
    /// Title forced onto the player.
    pub title: Option<String>,
    /// Title shown while opening.
    pub display_title: Option<String>,
    pub file_id: Option<u64>,
}

/// Resolved media with everything chosen for it. A reload moves it to the next
/// attempt; opening something else retires it.
#[derive(Debug, Default)]
pub(super) struct Content {
    pub media: Option<MediaId>,
    pub filename: String,
    pub registration: Option<RegistrationId>,
    /// The player reads a file of this device, so no network can cut it short.
    pub local: bool,
    /// A load command mentioned it, so the player may still be reading it.
    pub in_player: bool,
    pub health: Health,
    pub source_changed: bool,
    pub audio: Option<i64>,
    pub subtitle: Wish,
    pub secondary: Wish,
    pub audio_delay_ms: i64,
    pub subtitle_delay_ms: i64,
    pub video_track: Option<i64>,
    /// Audio files the user added, and the one listened to.
    pub audio_files: Vec<AddedAudio>,
    pub audio_file: Option<SubtitleSourceId>,
    /// Black bars of this media, once known.
    pub bars: Option<FoundBars>,
    /// They are to be kept for the file.
    pub bars_keep: bool,
    pub ab_loop: velox_player::AbLoop,
    /// Position to save once the player has answered, after a jump of its own.
    pub save_jump: bool,
    /// Largest size of the file the player has reported, to notice it shrink.
    pub opened_bytes: Option<u64>,
    /// Its size on disk when the player reported the end.
    pub bytes_now: Option<u64>,
    pub subtitles: Subtitles,
    /// Track choices waiting for the tracks of a media resolved again.
    pub restore: Option<Box<Restore>>,
    pub memory: Memory,
}

/// Track numbers only mean something for the file they came from, so they are
/// matched against the tracks of the new media before they are used.
#[derive(Debug, Default)]
pub(super) struct Restore {
    tracks: Vec<MediaTrack>,
    duration_ms: Option<u64>,
    audio: Option<i64>,
    subtitle: Option<i64>,
    secondary: Option<i64>,
    /// The source reported that the file changed size.
    resized: bool,
}

impl Restore {
    /// Whether these look like the tracks of another file.
    fn differs(&self, tracks: &[MediaTrack], duration_ms: Option<u64>) -> bool {
        fn embedded(tracks: &[MediaTrack]) -> Vec<(i64, Option<&str>, Option<&str>)> {
            let own = tracks.iter().filter(|track| !track.is_external);
            own.map(|t| (t.id, t.lang.as_deref(), t.codec.as_deref()))
                .collect()
        }
        let longer_or_shorter = self
            .duration_ms
            .zip(duration_ms)
            .is_some_and(|(old, new)| old.abs_diff(new) > 1_000);
        self.resized || longer_or_shorter || embedded(&self.tracks) != embedded(tracks)
    }

    /// The new track standing for the old one: the same number if it still is
    /// the same kind of track, else the first of the same language.
    fn find(&self, tracks: &[MediaTrack], kind: TrackType, id: i64) -> Option<i64> {
        let old = self
            .tracks
            .iter()
            .find(|track| track.track_type == kind && track.id == id)?;
        let mut same_kind = tracks
            .iter()
            .filter(|track| track.track_type == kind && !track.is_external);
        let unchanged = same_kind
            .clone()
            .find(|track| track.id == id && track.lang == old.lang && track.codec == old.codec);
        let found = unchanged.or_else(|| {
            old.lang.as_ref()?;
            same_kind.find(|track| track.lang == old.lang)
        });
        found.map(|track| track.id)
    }
}

/// How long after a seek an end may still show that nothing was there.
const SEEN_WAIT_MS: u64 = 500;

/// The target of a seek that may hold nothing: a source that broke looks like
/// an end, which the player can report after it says the seek is done.
#[derive(Debug, Clone, Copy)]
pub(super) struct Unseen {
    /// Where playback really was.
    pub was: u64,
    /// Where the user went, and where the player says it got to.
    pub target: u64,
    pub landed: u64,
    /// When the target counts as seen if no end has shown up.
    pub at: u64,
}

pub(super) struct Attempt<R> {
    pub id: AttemptId,
    pub origin: Origin<R>,
    pub start: StartRule,
    pub reload: bool,
    /// Opened by a retry: the position stays on screen while it connects.
    pub again: bool,
    pub phase: Phase,
    pub content: Content,
    /// The proxy moved after the current URL was made.
    pub stale_url: bool,
    pub url: Option<String>,
    pub entry: Option<i64>,
    /// The player replaced our entry with the entries of a playlist file.
    pub redirected: bool,
    pub loaded_with: Option<Box<LoadParams>>,
    pub mirror: Mirror,
    /// The full query of the loaded file was answered.
    pub ready: bool,
    /// Light rendering has been written for this load.
    pub light: bool,
    pub seek: Option<PendingSeek>,
    /// A seek asked for before we knew whether the file can seek.
    pub held_seek: Option<(SeekTarget, velox_player::SeekMode)>,
    /// File size and byte position reached, read when the player ran out.
    pub end_bytes: Option<(u64, u64)>,
    /// A seek that has not shown anything yet.
    pub unseen: Option<Unseen>,
    /// Where the user went and playback did not get; a retry starts there.
    pub wanted_ms: Option<u64>,
    pub waiting: Waiting,
    pub refill: Refill,
    /// Position notified since the last query was sent; newer than its answer.
    pub heard_position: Option<u64>,
    /// Playback started, so the position is real and may be saved.
    pub position_known: bool,
    /// The player has reported a restart for this load.
    pub restarted: bool,
    pub end_check: Option<JobId>,
    pub end_recheck: Option<EndRecheck>,
    /// The player closed the file; only a load brings it back.
    pub unloaded: bool,
    pub last_save: u64,
    pub completed_saved: bool,
    /// The position saved while paused, until another one is saved.
    pub saved_at_rest: Option<u64>,
    /// The start position is where the user dragged to, so it gets saved.
    pub start_is_seek: bool,
    /// When the end of this file was confirmed.
    pub ended_at: u64,
    /// The file ended and the next automatic start waits until this time.
    pub end_wait: Option<u64>,
    pub secondary_sent: Option<i64>,
    pub connection: ConnectionState,
}

impl<R> Attempt<R> {
    fn new(id: AttemptId, origin: Origin<R>, start: StartRule, phase: Phase) -> Self {
        Self {
            id,
            origin,
            start,
            reload: false,
            again: false,
            phase,
            content: Content::default(),
            stale_url: false,
            url: None,
            entry: None,
            redirected: false,
            loaded_with: None,
            mirror: Mirror::default(),
            ready: false,
            light: false,
            seek: None,
            held_seek: None,
            end_bytes: None,
            unseen: None,
            wanted_ms: None,
            waiting: Waiting::default(),
            refill: Refill::default(),
            heard_position: None,
            position_known: false,
            restarted: false,
            end_check: None,
            end_recheck: None,
            unloaded: false,
            last_save: 0,
            completed_saved: false,
            saved_at_rest: None,
            start_is_seek: false,
            ended_at: 0,
            end_wait: None,
            secondary_sent: None,
            connection: ConnectionState::Ok,
        }
    }

    /// The player has this file open (playing, paused, or at its end).
    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Loaded | Phase::Ended)
    }

    pub fn has_failed(&self) -> bool {
        matches!(self.phase, Phase::OpenFailed(_) | Phase::PlayFailed(_))
    }

    /// Remembers a seek target as not proven yet. A position already waiting
    /// for proof keeps standing for the last one really seen.
    pub fn expect_to_see(&mut self, target: u64, now: u64) {
        let was = self.unseen.map_or(self.mirror.position_ms, |u| u.was);
        self.unseen = Some(Unseen {
            was,
            target,
            landed: target,
            at: now + SEEN_WAIT_MS,
        });
    }

    pub fn postpone_seen(&mut self, now: u64) {
        if let Some(unseen) = self.unseen.as_mut() {
            unseen.at = now + SEEN_WAIT_MS;
        }
    }

    /// When an unproven seek target is next to be accepted. Not while a seek or
    /// the check of an end is still out.
    pub fn seen_deadline(&self) -> Option<u64> {
        let settled = self.phase == Phase::Loaded
            && self.seek.is_none()
            && self.end_check.is_none()
            && !self.unloaded;
        self.unseen.filter(|_| settled).map(|unseen| unseen.at)
    }

    pub fn start_ms(&self) -> u64 {
        match self.start {
            StartRule::Position(ms) => ms,
            _ => 0,
        }
    }

    /// Position shown to the user: a pending seek target, else the real one.
    pub fn position_ms(&self) -> u64 {
        let position = match &self.seek {
            Some(seek) => seek.target_ms,
            None => self.mirror.position_ms,
        };
        match self.mirror.duration_ms {
            Some(duration) => position.min(duration),
            None => position,
        }
    }

    /// Where another attempt at the same file should start.
    pub fn resume_rule(&self) -> StartRule {
        if let Some(ms) = self.wanted_ms {
            StartRule::Position(ms)
        } else if self.position_known {
            StartRule::Position(self.position_ms())
        } else {
            self.start
        }
    }
}

/// Head start for an attempt from the prefetch of the next item.
pub(super) enum HeadStart {
    Job(JobId),
    Media(Resolved),
}

pub(super) struct Prefetch {
    pub key: String,
    pub head: HeadStart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum JobPurpose {
    Attempt(AttemptId),
    Prefetch,
    Probe,
    /// Belongs to the content, so it survives a reload.
    Subtitles,
    /// Nobody waits any more; only its resources matter.
    Abandoned,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct JobRecord {
    pub purpose: JobPurpose,
    /// Registration the job borrows; not released with its result.
    pub borrowed: Option<RegistrationId>,
}

/// What the player holds once all queued commands have run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlayerFile {
    None,
    Loading,
    Loaded,
}

/// Resources of retired content, kept until the player has let go of them.
pub(super) struct Held {
    pub resources: Vec<Resource>,
    /// The load or stop command that makes the player let go.
    pub until: Option<CommandId>,
}

/// A descriptor the player was told to read. It stays ours, and is closed once
/// the player is done with the entry or will never start it.
pub(super) struct Unsettled {
    pub descriptor: DescriptorId,
    pub command: CommandId,
    pub entry: Option<i64>,
    /// The player began the entry, so only its end lets the descriptor go.
    pub started: bool,
    /// Command that superseded the load, and the fence queued right after it.
    pub fence: Option<(CommandId, u64)>,
}

impl<R: Clone> SessionCore<R> {
    pub(super) fn start_job(&mut self, purpose: JobPurpose, work: Work<R>) -> JobId {
        let job = JobId(self.next_id());
        let borrowed = match &work {
            Work::Prepare { registration, .. } => *registration,
            _ => None,
        };
        self.jobs.insert(job, JobRecord { purpose, borrowed });
        self.emit(Effect::Start { job, work });
        job
    }

    pub(super) fn abandon_job(&mut self, job: JobId) {
        if let Some(record) = self.jobs.get_mut(&job) {
            record.purpose = JobPurpose::Abandoned;
            self.emit(Effect::Cancel(job));
        }
    }

    /// Opens something new. The previous file is saved, silenced, and retired.
    pub(super) fn begin(&mut self, origin: Origin<R>, start: StartRule, head: Option<HeadStart>) {
        self.begin_attempt(origin, start, head, false);
    }

    fn begin_attempt(
        &mut self,
        origin: Origin<R>,
        start: StartRule,
        head: Option<HeadStart>,
        again: bool,
    ) {
        self.drop_attempt();
        self.leave_end();
        let id = AttemptId(self.next_id());
        let (phase, media) = match head {
            Some(HeadStart::Media(resolved)) => (Phase::Resolving(JobId(0)), Some(resolved)),
            Some(HeadStart::Job(job)) => {
                if let Some(record) = self.jobs.get_mut(&job) {
                    record.purpose = JobPurpose::Attempt(id);
                }
                (Phase::Resolving(job), None)
            }
            None => {
                let source = origin.source.clone();
                let job = self.start_job(JobPurpose::Attempt(id), Work::Resolve { source, again });
                (Phase::Resolving(job), None)
            }
        };
        let mut attempt = Attempt::new(id, origin, start, phase);
        attempt.again = again;
        self.attempt = Some(attempt);
        if let Some(resolved) = media {
            self.on_resolved(resolved);
        }
        self.dirty = true;
        self.force_position = true;
    }

    /// Loads the same media again, keeping track choices and subtitles.
    pub(super) fn reload(&mut self, start: StartRule) {
        self.save_progress(true);
        let Some(mut old) = self.attempt.take() else {
            return;
        };
        if old.content.media.is_none() {
            self.attempt = Some(old);
            return self.reopen(start);
        }
        self.cancel_attempt_jobs(&old);
        self.silence_player();
        self.leave_end();
        let mut content = std::mem::take(&mut old.content);
        self.requeue_audio(&mut content);
        self.requeue_subtitles(&mut content);
        let mut mirror = std::mem::take(&mut old.mirror);
        mirror.carried_over();
        let id = AttemptId(self.next_id());
        let mut attempt = Attempt::new(id, old.origin, start, Phase::Resolving(JobId(0)));
        attempt.reload = true;
        attempt.held_seek = old.held_seek;
        attempt.url = old.url;
        attempt.content = content;
        attempt.mirror = mirror;
        self.attempt = Some(attempt);
        self.prepare();
        self.dirty = true;
        self.force_position = true;
    }

    /// Resolves the current item again and opens the result.
    pub(super) fn reopen(&mut self, start: StartRule) {
        self.resolve_afresh(start, false);
    }

    /// Like `reopen`, on a connection made again.
    pub(super) fn reconnect(&mut self, start: StartRule) {
        self.resolve_afresh(start, true);
    }

    fn resolve_afresh(&mut self, start: StartRule, again: bool) {
        let Some(mut attempt) = self.attempt.take() else {
            return;
        };
        let origin = attempt.origin.clone();
        let kept = self.keep_choices(&mut attempt);
        self.attempt = Some(attempt);
        self.begin_attempt(origin, start, None, again);
        if let Some(next) = self.attempt.as_mut() {
            next.content = kept;
        }
    }

    /// Lets go of the media and returns what the user chose for it, so that
    /// another resolution of the same item gets it back.
    fn keep_choices(&mut self, attempt: &mut Attempt<R>) -> Content {
        let mut content = std::mem::take(&mut attempt.content);
        self.requeue_audio(&mut content);
        self.suspend_subtitles(&mut content);
        self.retire(Content {
            media: content.media.take(),
            registration: content.registration.take(),
            in_player: content.in_player,
            ..Content::default()
        });
        content.health = Health::default();
        content.opened_bytes = None;
        content.bytes_now = None;
        let resized = std::mem::take(&mut content.source_changed);
        if resized {
            content.bars = None;
        }
        let mirror = &attempt.mirror;
        match &mut content.restore {
            Some(restore) => restore.resized |= resized,
            None if !mirror.tracks.is_empty() => {
                let track = |wish: &mut Wish| match *wish {
                    Wish::Track(id) => {
                        *wish = Wish::Auto;
                        Some(id)
                    }
                    _ => None,
                };
                // What plays now is what stays.
                content
                    .memory
                    .settle_playing(content.audio, &content.subtitle, &content.secondary);
                content.restore = Some(Box::new(Restore {
                    subtitle: track(&mut content.subtitle),
                    secondary: track(&mut content.secondary),
                    audio: content.audio.take(),
                    tracks: mirror.tracks.clone(),
                    duration_ms: mirror.duration_ms,
                    resized,
                }));
            }
            None => {}
        }
        content
    }

    /// The tracks of a media resolved again are known: applies the choices that
    /// still make sense. Anything chosen meanwhile stands.
    pub(super) fn restore_choices(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.mirror.tracks.is_empty() {
            return;
        }
        let Some(restore) = attempt.content.restore.take() else {
            return;
        };
        let tracks = attempt.mirror.tracks.clone();
        let changed = restore.differs(&tracks, attempt.mirror.duration_ms);
        let content = &mut attempt.content;
        let mut commands = Vec::new();
        let audio = restore
            .audio
            .and_then(|id| restore.find(&tracks, TrackType::Audio, id));
        if let (None, Some(id)) = (content.audio, audio) {
            content.audio = Some(id);
            attempt.mirror.select_audio(id);
            commands.push((PlayerCommand::SetAudio(id), Sent::Audio(None)));
        }
        for (old, role) in [
            (restore.subtitle, SubtitleRole::Primary),
            (restore.secondary, SubtitleRole::Secondary),
        ] {
            let wish = match role {
                SubtitleRole::Primary => &mut content.subtitle,
                SubtitleRole::Secondary => &mut content.secondary,
            };
            let Some(old) = old.filter(|_| *wish == Wish::Auto) else {
                continue;
            };
            let Some(id) = restore.find(&tracks, TrackType::Subtitle, old) else {
                content.subtitles.allow_automatic();
                continue;
            };
            *wish = Wish::Track(id);
            attempt.mirror.select_subtitle(Some(id), role);
            let command = match role {
                SubtitleRole::Primary => PlayerCommand::SetSubtitle(Some(id)),
                SubtitleRole::Secondary => {
                    attempt.secondary_sent = Some(id);
                    PlayerCommand::SetSecondarySubtitle(Some(id))
                }
            };
            commands.push((command, Sent::SubtitleTrack(role, Wish::Auto)));
        }
        for (command, sent) in commands {
            self.send(command, sent);
        }
        if changed {
            self.drop_found_subtitles();
        }
    }

    /// Saves, silences, and retires the current attempt.
    pub(super) fn drop_attempt(&mut self) {
        self.save_progress(true);
        let Some(attempt) = self.attempt.take() else {
            return;
        };
        self.cancel_attempt_jobs(&attempt);
        self.silence_player();
        self.retire(attempt.content);
        self.discarded.push(attempt.origin.source);
        self.dirty = true;
        self.force_position = true;
    }

    fn cancel_attempt_jobs(&mut self, attempt: &Attempt<R>) {
        if let Phase::Resolving(job) | Phase::Preparing(job) = attempt.phase {
            self.abandon_job(job);
        }
        if let Some(job) = attempt.end_check {
            self.abandon_job(job);
        }
    }

    /// Makes sure whatever the player holds cannot be heard.
    pub(super) fn silence_player(&mut self) {
        match self.player_file {
            PlayerFile::None => {}
            // Pausing would be undone by the per-file options of the load.
            PlayerFile::Loading => self.stop_player(),
            PlayerFile::Loaded => self.pause_player(),
        }
    }

    pub(super) fn show_subtitles(&mut self) {
        if std::mem::take(&mut self.subtitles_hidden) {
            self.send(PlayerCommand::SetSubtitlesHidden(false), Sent::Other);
        }
    }

    pub(super) fn stop_player(&mut self) {
        self.show_subtitles();
        let id = self.send(PlayerCommand::Stop, Sent::Stop);
        self.player_file = PlayerFile::None;
        self.supersede(id);
    }

    /// Everything the player used before `command` is on its way out.
    fn supersede(&mut self, command: CommandId) {
        self.last_file_command = Some(command);
        for held in &mut self.held {
            held.until.get_or_insert(command);
        }
        self.fence_unsettled(command);
    }

    /// Finds out whether loads before `command` ever opened their descriptor.
    fn fence_unsettled(&mut self, command: CommandId) {
        let fence = self.last_fence + 1;
        for entry in &mut self.unsettled {
            if entry.fence.is_none() && entry.command < command {
                entry.fence = Some((command, fence));
                self.last_fence = fence;
            }
        }
        if self.last_fence == fence {
            self.send(PlayerCommand::Fence(fence), Sent::Other);
        }
    }

    /// Releases content now, or once the player has moved on from it.
    fn retire(&mut self, mut content: Content) {
        self.cancel_audio(&mut content);
        self.cancel_subtitles(&mut content);
        let files = content.subtitles.files.iter().map(|added| added.file.file);
        let resources: Vec<Resource> = files
            .map(Resource::Subtitle)
            .chain(content.registration.map(Resource::Registration))
            .chain(content.media.map(Resource::Media))
            .collect();
        if content.in_player && !resources.is_empty() {
            self.held.push(Held {
                resources,
                until: None,
            });
        } else {
            resources
                .into_iter()
                .for_each(|resource| self.release(resource));
        }
    }

    /// The player finished a load or stop command.
    pub(super) fn settle_held(&mut self, command: CommandId, done: bool) {
        if !done {
            // It did not take effect; a later load or stop has to do it.
            let later = self.last_file_command.filter(|last| *last > command);
            for held in &mut self.held {
                if held.until == Some(command) {
                    held.until = later;
                }
            }
            for entry in &mut self.unsettled {
                entry.fence.take_if(|(by, _)| *by == command);
            }
            if let Some(later) = later {
                return self.fence_unsettled(later);
            }
            if !self.closing {
                return;
            }
        }
        let let_go =
            |held: &mut Held| held.until == Some(command) || (!done && held.until.is_none());
        for held in self.held.extract_if(.., let_go).collect::<Vec<_>>() {
            for resource in held.resources {
                self.release(resource);
            }
        }
        if !done {
            self.release_unsettled(|_| true);
        }
    }

    /// Releases descriptors the player will never open.
    pub(super) fn release_unsettled(&mut self, never_opened: impl Fn(&Unsettled) -> bool) {
        let gone = self.unsettled.extract_if(.., |entry| never_opened(entry));
        for entry in gone.collect::<Vec<_>>() {
            self.release(Resource::Descriptor(entry.descriptor));
        }
    }

    pub(super) fn on_job_done(&mut self, job: JobId, result: JobResult) {
        let record = self.jobs.remove(&job).unwrap_or(JobRecord {
            purpose: JobPurpose::Abandoned,
            borrowed: None,
        });
        let current = self.attempt.as_ref().map(|attempt| attempt.id);
        match record.purpose {
            JobPurpose::Attempt(id) if current == Some(id) => {
                self.on_attempt_job(job, record, result)
            }
            JobPurpose::Prefetch => self.on_prefetched(job, result),
            JobPurpose::Probe => {
                self.probe = None;
                if result == (JobResult::Probed { rebound: true }) {
                    self.on_proxy_rebound();
                }
            }
            JobPurpose::Subtitles => self.on_subtitle_job(job, record, result),
            _ => self.release_result(record, result),
        }
    }

    /// Lets go of whatever an unwanted result brought along.
    pub(super) fn release_result(&mut self, record: JobRecord, result: JobResult) {
        match result {
            JobResult::Resolved(resolved) => self.release(Resource::Media(resolved.media)),
            JobResult::Prepared(prepared) => self.release_route(prepared.route, record.borrowed),
            JobResult::Scanned(found) => found
                .iter()
                .for_each(|found| self.release(Resource::Subtitle(found.file.file))),
            JobResult::Subtitle(file) => self.release(Resource::Subtitle(file.file)),
            _ => {}
        }
    }

    fn release_route(&mut self, route: Route, borrowed: Option<RegistrationId>) {
        match route {
            Route::Descriptor(descriptor) => self.release(Resource::Descriptor(descriptor)),
            Route::Proxy(registration) if Some(registration) != borrowed => {
                self.release(Resource::Registration(registration));
            }
            _ => {}
        }
    }

    fn on_attempt_job(&mut self, job: JobId, record: JobRecord, result: JobResult) {
        let Some(attempt) = self.attempt.as_mut() else {
            return self.release_result(record, result);
        };
        if attempt.end_check == Some(job) {
            attempt.end_check = None;
            if result == (JobResult::Probed { rebound: true }) {
                return self.on_proxy_rebound();
            }
            let ended = match result {
                JobResult::End(evidence) => evidence.healthy && evidence.delivered_to_end,
                JobResult::Measured(bytes) => {
                    attempt.content.bytes_now = bytes;
                    true
                }
                _ => false,
            };
            return self.conclude_end(ended);
        }
        match (attempt.phase.clone(), result) {
            (Phase::Resolving(waiting), JobResult::Resolved(resolved)) if waiting == job => {
                self.on_resolved(resolved);
            }
            (Phase::Preparing(waiting), JobResult::Prepared(prepared)) if waiting == job => {
                self.on_prepared(prepared);
            }
            (Phase::Resolving(waiting) | Phase::Preparing(waiting), JobResult::Failed(error))
                if waiting == job =>
            {
                self.fail_open(error);
            }
            (Phase::Resolving(waiting) | Phase::Preparing(waiting), unexpected)
                if waiting == job =>
            {
                self.release_result(record, unexpected);
                self.fail_open(velox_player::OpenErrorInfo {
                    category: OpenErrorCategory::Interrupted,
                    message: "opening was interrupted".into(),
                });
            }
            (_, result) => self.release_result(record, result),
        }
    }

    fn on_resolved(&mut self, resolved: Resolved) {
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.content.media = Some(resolved.media);
            attempt.content.filename = resolved.filename;
            // Progress and the saved position belong to the file really played.
            attempt.origin.file_id = resolved.file_id.or(attempt.origin.file_id);
            attempt.content.subtitles.set_kind(resolved.companions);
            self.prepare();
        }
    }

    /// Asks for a playable address, and the saved position when it matters.
    fn prepare(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let Some(media) = attempt.content.media else {
            return;
        };
        attempt.stale_url = false;
        let mut resume = None;
        if attempt.start.needs_saved_position() {
            // A sample still on its way to the store is newer than the store.
            match attempt.origin.file_id {
                Some(file_id) => match self.saves.unsaved(file_id) {
                    // It answers as the store will once it is written: too
                    // early or nearly over starts from the beginning.
                    Some(saved) => {
                        let saved = saved.filter(|&saved| resumable(saved));
                        attempt.start = attempt.start.settle(saved);
                    }
                    None => resume = Some(file_id),
                },
                None => attempt.start = StartRule::Beginning,
            }
        }
        let id = attempt.id;
        let registration = attempt.content.registration;
        let job = self.start_job(
            JobPurpose::Attempt(id),
            Work::Prepare {
                media,
                registration,
                resume,
            },
        );
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.phase = Phase::Preparing(job);
        }
    }

    fn on_prepared(&mut self, mut prepared: Prepared) {
        let recalled = prepared.recalled.take();
        let remember = self.config.remember_tracks;
        let bars = prepared.bars.as_deref().copied();
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.content.bars.is_none() {
            attempt.content.bars = bars;
            attempt.content.bars_keep = bars.is_some();
        }
        attempt.start = attempt.start.settle(prepared.resume);
        if let Route::Proxy(registration) = prepared.route {
            let old = attempt.content.registration.replace(registration);
            let stale = attempt.stale_url;
            if let Some(old) = old.filter(|old| *old != registration) {
                self.release(Resource::Registration(old));
            }
            if stale {
                return self.prepare();
            }
        }
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.content.take_recalled(recalled.filter(|_| remember));
        }
        self.flush_memory();
        self.load(prepared);
    }

    fn load(&mut self, prepared: Prepared) {
        let volume = self.effective_volume();
        let (paused, speed, muted, video) = (
            self.paused.want,
            self.speed.want,
            self.muted.want,
            self.video.want,
        );
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let hints = attempt
            .content
            .load_hints(attempt.origin.file_id, &self.config);
        let content = &mut attempt.content;
        let crop = content
            .bars
            .filter(|_| self.adjust.picture.crop_bars)
            .and_then(|found| found.rect);
        let video_crop = crop.map(|rect| rect.to_string()).unwrap_or_default();
        self.adjust.sent.insert("video-crop", video_crop.clone());
        // A file of this device starts at once; one from a network gathers
        // some data first.
        let local = match prepared.route {
            Route::Descriptor(_) => true,
            Route::Proxy(_) => false,
            Route::Direct => prepared.url.starts_with("file:") || !prepared.url.contains("://"),
        };
        let params = Box::new(LoadParams {
            attempt: attempt.id,
            url: prepared.url.clone(),
            title: attempt.origin.title.clone().unwrap_or_default(),
            start_ms: match attempt.start {
                StartRule::Position(ms) => Some(ms),
                _ => None,
            },
            paused,
            speed,
            volume,
            muted,
            video,
            audio: content.audio.map_or(hints.audio, LoadTrack::Id),
            subtitle: match content.subtitle {
                Wish::Auto => hints.subtitle,
                _ => content.subtitle.for_load(),
            },
            secondary_subtitle: match content.secondary {
                Wish::Auto => hints.secondary,
                _ => content.secondary.for_load(),
            },
            audio_languages: hints.audio_languages,
            subtitle_languages: hints.subtitle_languages,
            audio_delay_ms: content.audio_delay_ms,
            subtitle_delay_ms: content.subtitle_delay_ms,
            video_crop,
            gather_first: !local,
        });
        content.in_player = true;
        content.local = local;
        attempt.url = Some(prepared.url);
        attempt.loaded_with = Some(params.clone());
        self.show_subtitles();
        // The wait of the last file says nothing about this one.
        if self.wait_sent != PLAIN_WAIT_MS {
            self.set_wait(PLAIN_WAIT_MS);
        }
        let id = self.send(
            PlayerCommand::Load(params),
            Sent::Load {
                previous: self.player_file,
            },
        );
        self.loads_unanswered += 1;
        self.player_file = PlayerFile::Loading;
        self.paused.replaced(id);
        self.speed.replaced(id);
        self.muted.replaced(id);
        self.video.replaced(id);
        self.volume_sent = volume;
        self.supersede(id);
        if let Route::Descriptor(descriptor) = prepared.route {
            self.unsettled.push(Unsettled {
                descriptor,
                command: id,
                entry: None,
                started: false,
                fence: None,
            });
        }
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.phase = Phase::Loading(id);
            attempt.seek = Some(PendingSeek::initial(id, attempt.start_ms(), self.now));
        }
        self.start_local_scan();
        self.dirty = true;
    }

    /// Opening failed. The media is let go, so a retry resolves it again; the
    /// choices made for it stay.
    pub(super) fn fail_open(&mut self, error: velox_player::OpenErrorInfo) {
        if let Some(mut attempt) = self.attempt.take() {
            attempt.phase = Phase::OpenFailed(error);
            attempt.seek = None;
            attempt.content = self.keep_choices(&mut attempt);
            // Nothing will take them; whoever added them is waiting.
            self.cancel_audio(&mut attempt.content);
            self.attempt = Some(attempt);
            self.dirty = true;
            self.force_position = true;
        }
    }

    pub(super) fn on_proxy_rebound(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        match attempt.phase {
            Phase::Preparing(_) => attempt.stale_url = true,
            Phase::Loading(_) | Phase::Loaded if attempt.content.registration.is_some() => {
                let start = attempt.resume_rule();
                self.reload(start);
            }
            // Replaying has to load the file from the new address.
            Phase::Ended if attempt.content.registration.is_some() => attempt.unloaded = true,
            _ => {}
        }
    }
}
