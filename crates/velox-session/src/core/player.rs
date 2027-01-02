//! Talking to the player: queued commands, their replies, and signals.
//!
//! Signals carry no attempt. They belong to the playlist entry of the last
//! `StartFile`, and count only when that is the current attempt's entry.

use super::attempt::{Content, Phase, PlayerFile, StartRule};
use super::bridge::{SEEK_EARLY, TRANSPORT_STREAM_SEEK_EARLY};
use super::refill::CacheSample;
use super::subtitles::Wish;
use super::*;
use velox_player::{
    error_from_mpv, EndFileReason, OpenErrorCategory, OpenErrorInfo, PlayerErrorInfo,
    PlayerErrorKind, PlayerEvent, SubtitleRole,
};

/// How far playback has to get beyond a seek target to show that there is
/// something there.
const SEEN_PROGRESS_MS: u64 = 100;

/// How long a seek may stay silent before the player is asked directly.
const SEEK_CHECK_MS: u64 = 1_000;

// The player announces the end of a file only if playback stops there. A file
// that was paused or idle when it got there has to be asked, and the answer to
// the query that settled the seek may be from just before the end was reached.
const END_MARGIN_MS: u64 = 1_000;
const END_RECHECK_MS: u64 = 200;
const END_RECHECKS: u8 = 5;

/// Further queries after a seek settled close to the end.
#[derive(Debug, Clone, Copy)]
pub(super) struct EndRecheck {
    pub at: u64,
    left: u8,
}

/// A setting the user owns: wanted value, last value sent, last confirmed one.
#[derive(Debug)]
pub(super) struct Dial<T> {
    pub want: T,
    pub sent: T,
    confirmed: T,
    command: Option<CommandId>,
}

impl<T: Copy + PartialEq> Dial<T> {
    pub fn new(value: T) -> Self {
        Self {
            want: value,
            sent: value,
            confirmed: value,
            command: None,
        }
    }

    fn differs(&self) -> bool {
        self.want != self.sent
    }

    fn sending(&mut self, value: T, id: CommandId) {
        self.sent = value;
        self.command = Some(id);
    }

    /// A load carries the wanted value itself.
    pub fn replaced(&mut self, id: CommandId) {
        self.sending(self.want, id);
        self.confirmed = self.want;
    }

    /// Returns true when the newest write failed and the wish was rolled back.
    fn answered(&mut self, id: CommandId, value: T, ok: bool) -> bool {
        if ok {
            self.confirmed = value;
        } else if self.command == Some(id) {
            self.want = self.confirmed;
            self.sent = self.confirmed;
            return true;
        }
        false
    }
}

/// What to do when the reply of a queued command arrives.
#[derive(Debug, Clone)]
pub(super) enum Sent {
    Load {
        previous: PlayerFile,
    },
    Stop,
    Paused(bool),
    Speed(f64),
    Muted(bool),
    Video(bool),
    Seek,
    Subtitle(FileId),
    /// An added audio file, and whether it was asked to be selected.
    AudioFile(SubtitleSourceId, bool),
    SoundCommand,
    /// Track choices keep what to go back to when the player refuses.
    Audio(Option<i64>),
    SubtitleTrack(SubtitleRole, Wish),
    Query(AttemptId, QueryKind),
    Option(String),
    Other,
}

/// A seek the player has not finished. The start position is one too.
#[derive(Debug, Clone)]
pub(super) struct PendingSeek {
    pub command: CommandId,
    pub target_ms: u64,
    pub initial: bool,
    /// Since when the player has been working towards it.
    pub since: u64,
    /// The player began working on it, so a finished seek is this one.
    armed: bool,
    /// Seen in the signal stream, so positions from here on belong to it.
    seen: bool,
    pub check_at: Option<u64>,
    /// `finished` and `close_requested` before leaving the end. Cleared once
    /// the player really left it.
    from_end: Option<(bool, bool)>,
    /// Playing again from the start after the end; not a place the user chose.
    pub replay: bool,
}

impl PendingSeek {
    pub fn initial(command: CommandId, target_ms: u64, since: u64) -> Self {
        Self {
            command,
            target_ms,
            since,
            initial: true,
            armed: false,
            seen: false,
            check_at: None,
            from_end: None,
            replay: false,
        }
    }
}

impl<R: Clone> SessionCore<R> {
    pub(super) fn send(&mut self, command: PlayerCommand, sent: Sent) -> CommandId {
        let id = CommandId(self.next_id());
        self.sent.insert(id, sent);
        self.emit(Effect::Player { id, command });
        id
    }

    pub(super) fn pause_player(&mut self) {
        if !self.paused.sent {
            let id = self.send(PlayerCommand::SetPaused(true), Sent::Paused(true));
            self.paused.sending(true, id);
        }
    }

    /// Sends every setting whose wanted value the player does not have yet.
    pub(super) fn sync_player(&mut self) {
        let (opening, open) = match &self.attempt {
            Some(attempt) => (
                matches!(attempt.phase, Phase::Loading(_)),
                attempt.is_open(),
            ),
            None => (false, false),
        };
        // Silence first, and restore the volume before sound comes back. While
        // opening, playing on has to wait: if the load fails, the previous file
        // would be heard again.
        if (opening || open) && self.paused.want {
            self.pause_player();
        }
        let volume = self.effective_volume();
        let change = (volume - self.volume_sent).abs();
        if change >= 0.01 || (change > 0.0 && volume == self.volume) {
            self.volume_sent = volume;
            self.send(PlayerCommand::SetVolume(volume), Sent::Other);
        }
        if self.speed.differs() {
            let speed = self.speed.want;
            let id = self.send(PlayerCommand::SetSpeed(speed), Sent::Speed(speed));
            self.speed.sending(speed, id);
        }
        if self.muted.differs() {
            let muted = self.muted.want;
            let id = self.send(PlayerCommand::SetMuted(muted), Sent::Muted(muted));
            self.muted.sending(muted, id);
        }
        if open && self.video.differs() {
            self.send_video();
        }
        if open && self.paused.differs() {
            let id = self.send(PlayerCommand::SetPaused(false), Sent::Paused(false));
            self.paused.sending(false, id);
        }
    }

    fn send_video(&mut self) {
        let enabled = self.video.want;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let track = if enabled {
            match attempt.content.video_track {
                Some(id) => VideoTrack::Id(id),
                None => VideoTrack::Auto,
            }
        } else {
            let videos = || {
                let tracks = attempt.mirror.tracks.iter();
                tracks.filter(|track| track.track_type == velox_player::TrackType::Video)
            };
            let selected = videos().find(|track| track.is_selected);
            attempt.content.video_track = selected.or_else(|| videos().next()).map(|t| t.id);
            VideoTrack::Off
        };
        let id = self.send(PlayerCommand::SetVideo(track), Sent::Video(enabled));
        self.video.sending(enabled, id);
    }

    pub(super) fn on_player_reply(&mut self, id: CommandId, result: Result<PlayerReply, String>) {
        let Some(sent) = self.sent.remove(&id) else {
            return;
        };
        let ok = result.is_ok();
        match sent {
            Sent::Load { previous } => self.on_load_reply(id, previous, result),
            Sent::Stop => self.settle_held(id, ok),
            Sent::Paused(paused) => {
                let open = self.attempt.as_ref().is_some_and(|a| a.is_open());
                let wanted = self.paused.want;
                if self.paused.answered(id, paused, ok) {
                    if !open {
                        self.paused.want = wanted;
                        if paused && self.player_file == PlayerFile::Loaded {
                            // The previous file refuses to be quiet.
                            self.stop_player();
                        }
                    }
                    self.dirty = true;
                }
            }
            Sent::Speed(speed) => self.dirty |= self.speed.answered(id, speed, ok),
            Sent::Muted(muted) => self.dirty |= self.muted.answered(id, muted, ok),
            Sent::Video(video) => self.dirty |= self.video.answered(id, video, ok),
            Sent::Seek if !ok => self.on_seek_failed(id),
            Sent::Seek => {
                let attempt = self.attempt.as_mut();
                if let Some(attempt) = attempt {
                    attempt.start_is_seek |= !attempt.position_known;
                    if let Some(seek) = attempt.seek.as_mut().filter(|seek| seek.command >= id) {
                        seek.from_end = None;
                    }
                }
            }
            Sent::Subtitle(file) => self.on_subtitle_added(id, file, result.err()),
            Sent::AudioFile(file, selected) => {
                self.on_audio_added(id, file, selected, result.err())
            }
            Sent::SoundCommand if !ok => self.on_sound_command_failed(),
            Sent::Query(attempt, kind) => match result {
                Ok(PlayerReply::Props(props)) => self.on_query(id, attempt, kind, props),
                // Subtitles wait for this answer, whatever it is.
                _ if kind == QueryKind::Full => self.on_query(id, attempt, kind, Vec::new()),
                _ => {}
            },
            Sent::Audio(previous) if !ok => self.on_track_refused(None, |content| {
                content.audio = previous;
            }),
            Sent::SubtitleTrack(role, previous) if !ok => {
                self.on_track_refused(Some(role), |content| match role {
                    SubtitleRole::Primary => content.subtitle = previous,
                    SubtitleRole::Secondary => content.secondary = previous,
                });
            }
            Sent::Option(name) if !ok => {
                tracing::warn!(option = %name, "the player refused an option");
                self.refused_options.insert(name);
            }
            _ => {}
        }
    }

    /// Takes a refused track choice back and reads what is really selected.
    fn on_track_refused(&mut self, kind: Option<SubtitleRole>, undo: impl FnOnce(&mut Content)) {
        let newer = self.sent.values().any(|sent| match sent {
            Sent::Audio(_) => kind.is_none(),
            Sent::SubtitleTrack(role, _) => kind == Some(*role),
            _ => false,
        });
        let Some(attempt) = self.attempt.as_mut().filter(|a| a.is_open()) else {
            return;
        };
        if !newer {
            undo(&mut attempt.content);
        }
        attempt.mirror.distrust_tracks();
        self.query(QueryKind::Full);
    }

    fn on_load_reply(
        &mut self,
        id: CommandId,
        previous: PlayerFile,
        result: Result<PlayerReply, String>,
    ) {
        self.loads_unanswered -= 1;
        let entry = match &result {
            Ok(PlayerReply::Entry(entry)) => Some(*entry),
            _ => None,
        };
        let latest = self.last_file_command == Some(id);
        let mut abandoned = false;
        match entry {
            Some(entry) => {
                for unsettled in &mut self.unsettled {
                    if unsettled.command == id {
                        unsettled.entry = Some(entry);
                    }
                }
                if latest {
                    self.player_entry = Some(entry);
                }
            }
            None => {
                self.release_unsettled(|unsettled| unsettled.command == id);
                if latest {
                    // The previous file stays open; nobody wants it any more.
                    self.player_file = previous;
                    abandoned = previous != PlayerFile::None;
                }
            }
        }
        self.settle_held(id, entry.is_some());
        if abandoned {
            self.stop_player();
        }
        if let Some(attempt) = self.attempt.as_mut() {
            if attempt.phase == Phase::Loading(id) {
                attempt.entry = entry;
                if entry.is_none() {
                    self.fail_open(OpenErrorInfo {
                        category: OpenErrorCategory::Other,
                        message: result
                            .err()
                            .unwrap_or_else(|| "the player refused the file".into()),
                    });
                }
            }
        }
        self.drain_signals();
    }

    /// Keeps the buffer small while a load is unanswered: only the newest value
    /// of a property since the last event matters.
    pub(super) fn compact_early(&mut self) {
        let Some(PlayerSignal::Prop(newest)) = self.early.back() else {
            return;
        };
        let last = self.early.len() - 1;
        let repeated = self
            .early
            .iter()
            .enumerate()
            .take(last)
            .rev()
            .take_while(|(_, signal)| matches!(signal, PlayerSignal::Prop(_)))
            .find(|(_, signal)| matches!(signal, PlayerSignal::Prop(old) if old.same_kind(newest)))
            .map(|(index, _)| index);
        if let Some(index) = repeated {
            self.early.remove(index);
        }
    }

    pub(super) fn drain_signals(&mut self) {
        while self.loads_unanswered == 0 {
            let Some(signal) = self.early.pop_front() else {
                return;
            };
            match signal {
                PlayerSignal::Event(event) => self.on_player_event(event),
                PlayerSignal::Prop(prop) => self.on_property(prop),
                PlayerSignal::Fence(fence) => self.release_unsettled(|unsettled| {
                    !unsettled.started && unsettled.fence.is_some_and(|(_, number)| number <= fence)
                }),
            }
        }
    }

    /// The current attempt, if the signal stream is about its entry.
    fn streaming(&self) -> bool {
        self.stream_entry.is_some()
            && self
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.entry == self.stream_entry)
    }

    fn on_player_event(&mut self, event: PlayerEvent) {
        match event {
            PlayerEvent::StartFile { entry_id } => self.on_start_file(entry_id),
            PlayerEvent::FileLoaded if self.streaming() => self.on_file_loaded(),
            PlayerEvent::Seek if self.streaming() => {
                // A seek rebuilds the filters from their written values.
                self.bake_sound();
                if let Some(attempt) = self.attempt.as_mut().filter(|a| a.is_open()) {
                    attempt.mirror.seeking = true;
                    attempt.refill.jumped();
                    if let Some(seek) = attempt.seek.as_mut() {
                        seek.seen |= !seek.initial;
                        seek.armed |= seek.seen;
                    }
                    self.dirty = true;
                }
            }
            PlayerEvent::PlaybackRestart if self.streaming() => {
                if let Some(attempt) = self.attempt.as_mut().filter(|a| a.is_open()) {
                    attempt.mirror.seeking = false;
                    attempt.restarted = true;
                    self.dirty = true;
                    if let Some(seek) = attempt.seek.as_mut() {
                        seek.seen |= seek.initial;
                        seek.armed |= seek.seen;
                        if seek.armed {
                            self.query(QueryKind::Position);
                        }
                    } else {
                        self.on_player_jump();
                    }
                }
            }
            PlayerEvent::EndFile {
                entry_id,
                reason,
                error_code,
            } => self.on_end_file(entry_id, reason, error_code),
            PlayerEvent::Shutdown => self.on_player_shutdown(),
            _ => {}
        }
    }

    fn on_start_file(&mut self, entry: i64) {
        self.stream_entry = Some(entry);
        // Older entries are over by now, or will never start.
        for item in &mut self.unsettled {
            item.started |= item.entry == Some(entry);
        }
        self.release_unsettled(|item| item.entry.is_some_and(|older| older < entry));
        if let Some(attempt) = self.attempt.as_mut() {
            if attempt.redirected && attempt.entry.is_some_and(|old| old < entry) {
                attempt.redirected = false;
                attempt.entry = Some(entry);
                self.player_entry = Some(entry);
            }
        }
    }

    fn on_file_loaded(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let Phase::Loading(load) = attempt.phase else {
            return;
        };
        attempt.phase = Phase::Loaded;
        attempt.last_save = self.now;
        if let Some(seek) = attempt.seek.as_mut() {
            seek.since = self.now;
            seek.check_at = Some(self.now + SEEK_CHECK_MS);
        }
        self.player_file = PlayerFile::Loaded;
        let params = attempt.loaded_with.take();
        self.release_light_rendering();
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let Some(params) = params else {
            return;
        };
        // Per-file load options replaced what was written while loading. A
        // pause may have come before or after them, so it is written again.
        self.paused.sent = match self.paused.command == Some(load) {
            true => params.paused,
            false => !self.paused.want,
        };
        self.video.sent = params.video;
        self.adjust
            .sent
            .insert("video-crop", params.video_crop.clone());
        let content = &attempt.content;
        let (audio, subtitle) = (content.audio, content.subtitle.clone());
        let secondary = content.secondary.clone();
        let (audio_delay, subtitle_delay) = (content.audio_delay_ms, content.subtitle_delay_ms);
        if audio.map_or(LoadTrack::Auto, LoadTrack::Id) != params.audio {
            if let Some(id) = audio {
                self.send(PlayerCommand::SetAudio(id), Sent::Audio(None));
            }
        }
        if subtitle.for_load() != params.subtitle {
            if let Some(id) = subtitle.track() {
                let sent = Sent::SubtitleTrack(SubtitleRole::Primary, Wish::Auto);
                self.send(PlayerCommand::SetSubtitle(id), sent);
            }
        }
        if secondary.for_load() != params.secondary_subtitle {
            if let Some(id) = secondary.track() {
                let sent = Sent::SubtitleTrack(SubtitleRole::Secondary, Wish::Auto);
                self.send(PlayerCommand::SetSecondarySubtitle(id), sent);
            }
        }
        if audio_delay != params.audio_delay_ms {
            self.send(PlayerCommand::SetAudioDelay(audio_delay), Sent::Other);
        }
        if subtitle_delay != params.subtitle_delay_ms {
            self.send(PlayerCommand::SetSubtitleDelay(subtitle_delay), Sent::Other);
        }
        self.query(QueryKind::Full);
        self.dirty = true;
        self.force_position = true;
    }

    fn on_end_file(&mut self, entry: i64, reason: EndFileReason, code: i64) {
        self.release_unsettled(|item| item.entry == Some(entry));
        if self.player_entry == Some(entry) && reason != EndFileReason::Redirect {
            self.player_file = PlayerFile::None;
        }
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.entry != Some(entry) {
            return;
        }
        if reason == EndFileReason::Redirect {
            attempt.redirected = true;
            return;
        }
        attempt.unloaded = true;
        attempt.mirror.seeking = false;
        attempt.mirror.buffering = false;
        self.dirty = true;
        self.force_position = true;
        let loaded = attempt.phase == Phase::Loaded;
        if !loaded && !matches!(attempt.phase, Phase::Loading(_)) {
            return;
        }
        match reason {
            EndFileReason::Eof if loaded => {
                // Nothing was shown at the target of a seek cut off here.
                if let Some(seek) = attempt.seek.take() {
                    if !seek.initial && !seek.replay {
                        attempt.expect_to_see(seek.target_ms, self.now);
                    }
                }
                self.check_end();
            }
            EndFileReason::Eof => self.fail_playback(self.cut_short()),
            EndFileReason::Error => self.fail_playback(error_from_mpv(code)),
            _ => {
                let mut error = error_from_mpv(code);
                error.kind = PlayerErrorKind::Other;
                if code == 0 {
                    error.message = "the player closed the file".into();
                }
                self.fail_playback(error);
            }
        }
    }

    /// The player is gone: nothing it held will be used again.
    fn on_player_shutdown(&mut self) {
        self.player_file = PlayerFile::None;
        self.player_entry = None;
        self.stream_entry = None;
        self.drop_attempt();
        self.release_unsettled(|_| true);
        for held in std::mem::take(&mut self.held) {
            for resource in held.resources {
                self.release(resource);
            }
        }
    }

    fn on_property(&mut self, prop: Prop) {
        if !self.streaming() {
            return;
        }
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        // Until the file is loaded these may still describe the previous one;
        // the full query after loading replaces whatever is dropped here. When
        // the player closes the file it clears them, which means nothing.
        // A file only marked for another load is still there, and a list of
        // its tracks still counts.
        let listed = matches!(&prop, Prop::Tracks(tracks) if !tracks.is_empty());
        // The first wait can begin before the file counts as loaded.
        if let Prop::Cache(sample) = prop {
            let loading = matches!(attempt.phase, Phase::Loading(_));
            if (loading || attempt.is_open()) && !attempt.unloaded {
                self.on_cache(sample);
            }
            return;
        }
        if !attempt.is_open() || (attempt.unloaded && !listed) {
            return;
        }
        if let Prop::Buffering(waiting) = prop {
            attempt.refill.waiting(waiting, self.now);
        }
        match prop {
            Prop::EofReached(true) => {
                // The answer is what tells whether the target was reached.
                attempt.postpone_seen(self.now);
                if attempt.phase == Phase::Loaded && attempt.end_check.is_none() {
                    self.query(QueryKind::Position);
                }
            }
            Prop::EofReached(false) | Prop::Seeking(_) => {}
            Prop::Position(Some(position)) => self.on_position(position),
            Prop::Position(None) => {}
            Prop::CacheEnd(buffered) => {
                if buffered != attempt.mirror.buffered_ms {
                    attempt.waiting.moved();
                }
                attempt.mirror.notify(Prop::CacheEnd(buffered));
                self.position_moved = true;
            }
            other => {
                let tracks = matches!(other, Prop::Tracks(_));
                attempt.mirror.notify(other);
                if tracks {
                    self.sync_secondary_subtitle();
                }
                self.dirty = true;
            }
        }
    }

    fn on_cache(&mut self, sample: CacheSample) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let before = attempt.refill.missing();
        let wait = attempt.refill.sample(
            sample,
            attempt.mirror.position_ms,
            attempt.mirror.duration_ms,
            attempt.restarted,
            self.wait_sent,
            self.now,
        );
        self.dirty |= before != attempt.refill.missing();
        if let Some(wait) = wait {
            self.set_wait(wait);
        }
    }

    pub(super) fn set_wait(&mut self, ms: u64) {
        self.wait_sent = ms;
        self.send(PlayerCommand::SetCacheWait(ms), Sent::Other);
    }

    fn on_position(&mut self, position: u64) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        // While the end is being checked, a late position is from before it.
        if attempt.phase != Phase::Loaded || attempt.end_check.is_some() {
            return;
        }
        if attempt.seek.as_ref().is_none_or(|seek| seek.seen) {
            attempt.heard_position = Some(position);
        }
        if attempt.seek.is_some() {
            return;
        }
        if position != attempt.mirror.position_ms {
            attempt.waiting.moved();
        }
        attempt.mirror.position_ms = position;
        self.position_moved = true;
        let moved_on = attempt
            .unseen
            .is_some_and(|unseen| position >= unseen.landed.saturating_add(SEEN_PROGRESS_MS));
        if moved_on && !attempt.mirror.seeking {
            return self.confirm_seen();
        }
        self.save_periodically();
    }

    /// The target of the last seek turned out to have something in it.
    fn confirm_seen(&mut self) {
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.unseen = None;
        }
        self.save_progress(false);
    }

    /// A paused player, or one that only reports rarely, does not move on by
    /// itself: without an end showing up for a while the target counts as seen.
    pub(super) fn check_unseen(&mut self) {
        let now = self.now;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.seen_deadline().is_none_or(|at| at > now) {
            return;
        }
        if attempt.mirror.buffering {
            attempt.postpone_seen(now);
            return;
        }
        self.confirm_seen();
    }

    pub(super) fn query(&mut self, kind: QueryKind) {
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.heard_position = None;
            let sent = Sent::Query(attempt.id, kind);
            self.send(PlayerCommand::Query(kind), sent);
        }
    }

    /// Values read directly from the player. Unlike notifications they are
    /// ordered with our commands, so they settle seeks and the end of file.
    fn on_query(&mut self, id: CommandId, asked: AttemptId, kind: QueryKind, props: Vec<Prop>) {
        let now = self.now;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        // A closed file has no values, and the end check still needs the old ones.
        if attempt.id != asked || !attempt.is_open() || attempt.unloaded {
            return;
        }
        let (mut eof, mut seeking, mut position) = (false, false, None);
        let (mut size, mut reached) = (None, None);
        let mut transport_stream = false;
        for prop in props {
            match prop {
                Prop::EofReached(value) => eof = value,
                Prop::Seeking(value) => seeking = value,
                Prop::Position(value) => position = value,
                Prop::FileSize(value) => size = value,
                Prop::StreamPos(value) => reached = value,
                Prop::TransportStream(value) => transport_stream = value,
                other => attempt.mirror.fill(other),
            }
        }
        attempt.content.opened_bytes = attempt.content.opened_bytes.max(size);
        if eof {
            attempt.end_bytes = size.zip(reached);
        }
        self.dirty = true;
        if transport_stream {
            let early = PlayerCommand::SetOption {
                name: SEEK_EARLY.into(),
                value: TRANSPORT_STREAM_SEEK_EARLY.into(),
            };
            self.send(early, Sent::Other);
        }
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if kind == QueryKind::Full {
            attempt.ready = true;
            self.restore_choices();
            self.flush_memory();
            self.apply_memory();
            self.sync_secondary_subtitle();
        }
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.phase != Phase::Loaded {
            return;
        }
        // At the end nothing newer can exist. While a seek is pending, a report
        // may still be from before it, and only the answer is known not to be.
        let position = match eof || attempt.seek.is_some() {
            true => position,
            false => attempt.heard_position.or(position),
        };
        if let Some(seek) = &attempt.seek {
            // Without a position the player is already closing the file.
            let Some(position) = position else {
                return;
            };
            if !seek.armed || seeking || seek.command > id {
                return;
            }
            // A start position the user dragged to counts as their seek.
            let chosen = !seek.initial || attempt.start_is_seek;
            // A seek that runs out of data lands here too, without having
            // shown anything, and the player may not have noticed yet. Until
            // it has played on for a moment the target counts as not seen.
            if chosen && !seek.replay {
                attempt.expect_to_see(seek.target_ms, now);
                if let Some(unseen) = attempt.unseen.as_mut() {
                    unseen.landed = position;
                }
            } else {
                attempt.unseen = None;
            }
            attempt.mirror.position_ms = position;
            attempt.seek = None;
            attempt.position_known = true;
            let near_end = attempt
                .mirror
                .duration_ms
                .is_some_and(|duration| position.saturating_add(END_MARGIN_MS) >= duration);
            attempt.end_recheck = (near_end && !eof).then_some(EndRecheck {
                at: now + END_RECHECK_MS,
                left: END_RECHECKS,
            });
            self.force_position = true;
        } else if let Some(position) = position {
            attempt.mirror.position_ms = position;
            self.position_moved = true;
        }
        self.save_after_jump();
        if eof && !seeking {
            if self.predates_step(id) {
                // It may be from before the step: ask again.
                self.query(QueryKind::Position);
            } else {
                self.check_end();
            }
        }
    }

    /// Whether the open file can seek right now.
    pub(super) fn can_seek(&self) -> bool {
        self.attempt
            .as_ref()
            .is_some_and(|a| a.is_open() && !a.unloaded && a.mirror.seekable)
    }

    /// Seekable, but not through the player right now: it has closed the file,
    /// or a reload is on its way. A seek loads the file again from there.
    pub(super) fn can_load_at(&self) -> bool {
        self.attempt.as_ref().is_some_and(|a| {
            let closed = a.is_open() && a.unloaded;
            let reloading = a.reload
                && matches!(
                    a.phase,
                    Phase::Resolving(_) | Phase::Preparing(_) | Phase::Loading(_)
                );
            (closed || reloading) && a.mirror.seekable
        })
    }

    fn load_at(&mut self, position_ms: u64) {
        let start = StartRule::Position(position_ms);
        match &self.attempt {
            Some(attempt) if attempt.content.source_changed => self.reopen(start),
            _ => self.reload(start),
        }
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.start_is_seek = true;
        }
    }

    /// A seek cannot be sent yet: the file is still on its way and whether it
    /// can seek is not known, or an earlier seek is still waiting.
    pub(super) fn seek_must_wait(&self) -> bool {
        self.attempt.as_ref().is_some_and(|a| {
            let unknown = !a.ready && !a.reload && !self.can_seek();
            (unknown || a.held_seek.is_some())
                && !a.unloaded
                && matches!(
                    a.phase,
                    Phase::Resolving(_) | Phase::Preparing(_) | Phase::Loading(_) | Phase::Loaded
                )
        })
    }

    /// Keeps a seek for later. Later steps build on the earlier target.
    fn hold_seek(&mut self, target: SeekTarget, mode: velox_player::SeekMode) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let target = match (attempt.held_seek, target) {
            (Some((SeekTarget::Absolute(ms), _)), SeekTarget::Relative(delta)) => {
                SeekTarget::Absolute(ms.saturating_add_signed(delta))
            }
            (Some((SeekTarget::Relative(first), _)), SeekTarget::Relative(delta)) => {
                SeekTarget::Relative(first.saturating_add(delta))
            }
            _ => target,
        };
        attempt.held_seek = Some((target, mode));
    }

    /// Sends the held seek once the file is ready and its start position is
    /// confirmed, so that a refused seek has a real position to fall back to.
    /// Drops it when the file turns out not to seek.
    pub(super) fn pump_held_seek(&mut self) {
        let can_seek = self.can_seek();
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if !attempt.ready || !attempt.is_open() || (can_seek && attempt.seek.is_some()) {
            return;
        }
        if let Some((target, mode)) = attempt.held_seek.take() {
            if can_seek {
                self.seek(target, mode);
            }
        }
    }

    pub(super) fn seek(&mut self, target: SeekTarget, mode: velox_player::SeekMode) {
        if self.seek_must_wait() {
            return self.hold_seek(target, mode);
        }
        let load = self.can_load_at();
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let target_ms = match target {
            SeekTarget::Absolute(ms) => ms,
            SeekTarget::Relative(delta) => {
                let from = match attempt.is_open() {
                    true => attempt.position_ms(),
                    false => attempt.start_ms(),
                };
                from.saturating_add_signed(delta)
            }
        };
        let target_ms = match attempt.mirror.duration_ms {
            Some(duration) => target_ms.min(duration),
            None => target_ms,
        };
        if load {
            return self.load_at(target_ms);
        }
        attempt.end_wait = None;
        attempt.held_seek = None;
        attempt.end_bytes = None;
        let since = attempt.waiting.seek_since(self.now);
        // A failed seek goes back to where the first unfinished one began.
        let mut from_end = attempt.seek.as_ref().and_then(|seek| seek.from_end);
        if attempt.phase == Phase::Ended {
            from_end = Some((self.finished, self.close_requested));
            attempt.phase = Phase::Loaded;
            attempt.completed_saved = false;
        }
        let end_check = attempt.end_check.take();
        if let Some(job) = end_check {
            self.abandon_job(job);
        }
        self.leave_end();
        let command = self.send(PlayerCommand::Seek { target, mode }, Sent::Seek);
        if let Some(attempt) = self.attempt.as_mut() {
            // The user moved, so where it ends up is theirs to save.
            attempt.saved_at_rest = None;
            attempt.seek = Some(PendingSeek {
                command,
                target_ms,
                initial: false,
                since,
                armed: false,
                seen: false,
                check_at: Some(self.now + SEEK_CHECK_MS),
                replay: from_end.is_some() && target_ms == 0,
                from_end,
            });
        }
        self.dirty = true;
        self.force_position = true;
    }

    fn on_seek_failed(&mut self, id: CommandId) {
        let check_at = Some(self.now + SEEK_CHECK_MS);
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let Some(seek) = attempt.seek.take_if(|seek| seek.command == id) else {
            return;
        };
        self.dirty = true;
        self.force_position = true;
        if let Some((finished, close_requested)) = seek.from_end {
            attempt.phase = Phase::Ended;
            attempt.completed_saved = true;
            self.finished = finished && self.order.peek_auto_key().is_none();
            self.close_requested = close_requested;
            self.queue_dirty = true;
        } else if !attempt.position_known {
            // The start position is still on its way, so keep waiting for it.
            // With the load's own restart already over, ask now. Otherwise
            // it is still to come.
            let restarted = attempt.restarted;
            attempt.seek = Some(PendingSeek {
                armed: restarted,
                check_at,
                ..PendingSeek::initial(id, attempt.start_ms(), self.now)
            });
            if restarted {
                self.query(QueryKind::Position);
            }
        } else {
            self.query(QueryKind::Position);
        }
    }

    /// Asks again whether a seek that settled close to the end reached it.
    pub(super) fn check_pending_end(&mut self) {
        let now = self.now;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.phase != Phase::Loaded || attempt.seek.is_some() || attempt.unloaded {
            attempt.end_recheck = None;
            return;
        }
        let Some(recheck) = attempt.end_recheck.filter(|recheck| recheck.at <= now) else {
            return;
        };
        attempt.end_recheck = (recheck.left > 1).then_some(EndRecheck {
            at: now + END_RECHECK_MS,
            left: recheck.left - 1,
        });
        self.query(QueryKind::Position);
    }

    /// Asks the player when a seek stays silent for too long.
    pub(super) fn check_pending_seek(&mut self) {
        let now = self.now;
        let due = self.attempt.as_mut().and_then(|attempt| {
            let seek = attempt.seek.as_mut()?;
            seek.check_at.filter(|at| *at <= now)?;
            seek.armed = true;
            seek.check_at = Some(now + SEEK_CHECK_MS);
            Some(())
        });
        if due.is_some() {
            self.query(QueryKind::Position);
        }
    }
}

/// mpv's code for a file that could not be read.
pub(super) const MPV_ERROR_LOADING_FAILED: i64 = -13;

pub(super) fn interrupted() -> PlayerErrorInfo {
    PlayerErrorInfo {
        kind: PlayerErrorKind::Interrupted,
        code: 0,
        message: "playback interrupted before the end of the file".into(),
    }
}
