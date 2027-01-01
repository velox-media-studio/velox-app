//! User and platform commands.

use super::attempt::{Origin, Phase, StartRule};
use super::player::Sent;
use super::*;
use crate::queue::PlaysOnItsOwn;
use velox_model::tracks::TrackSlot;
use velox_player::{SeekMode, SubtitleRole};

const MAX_AUDIO_DELAY_MS: i64 = 60_000;
const MAX_SUBTITLE_DELAY_MS: i64 = 3_600_000;

const NOT_LOADED: CommandError = CommandError::InvalidState("no media is loaded");

impl<R: Clone> SessionCore<R> {
    /// Whether a command is acceptable right now. Pure validation.
    pub fn check(&self, command: &Command<R>) -> Result<(), CommandError> {
        if self.closing {
            return match command {
                Command::Close => Ok(()),
                _ => Err(CommandError::Closed),
            };
        }
        match command {
            Command::Adjust(command) => self.check_adjust(command),
            Command::Open(spec) => check_target(&spec.target),
            Command::OpenQueue { items, start, .. } => {
                QueueOrder::resolve_start(items, start).map(|_| ())
            }
            Command::ReplaceQueue(items) | Command::ReplaceQueueFor { items, .. } => {
                QueueOrder::validate(items)
            }
            Command::MoveItem { key, .. } | Command::RemoveItem(key) | Command::Jump(key) => {
                match self.order.item(key) {
                    Some(_) => Ok(()),
                    None => Err(CommandError::invalid(
                        "queue key",
                        "key is not in the queue",
                    )),
                }
            }
            Command::SeekTo { .. } | Command::SeekBy { .. } if self.seek_must_wait() => Ok(()),
            Command::SeekTo { .. } | Command::SeekBy { .. } => self.check_seek(),
            Command::SeekToChapter(index) => {
                self.check_seek()?;
                match self.chapter_start(*index) {
                    Some(_) => Ok(()),
                    None => Err(CommandError::invalid("chapter", "unknown chapter")),
                }
            }
            Command::SetSpeed(value) if !value.is_finite() => {
                Err(CommandError::invalid("speed", "must be finite"))
            }
            Command::SetVolume(value) if !value.is_finite() => {
                Err(CommandError::invalid("volume", "must be finite"))
            }
            Command::SelectAudio(_)
            | Command::SelectSubtitle(_)
            | Command::SelectSecondarySubtitle(_) => match &self.attempt {
                Some(a) if a.is_open() || matches!(a.phase, Phase::Loading(_)) => Ok(()),
                _ => Err(NOT_LOADED),
            },
            Command::SetAudioDelay(_)
            | Command::SetSubtitleDelay(_)
            | Command::ForgetTrackChoices
            | Command::AddSubtitle { .. }
            | Command::AddAudio { .. } => match &self.attempt {
                Some(a) if !matches!(a.phase, Phase::OpenFailed(_)) => Ok(()),
                _ => Err(NOT_LOADED),
            },
            Command::DownloadCompanion { path, .. } if !self.can_download_companion(path) => Err(
                CommandError::invalid("subtitle path", "path is not a companion subtitle"),
            ),
            _ => Ok(()),
        }
    }

    fn check_seek(&self) -> Result<(), CommandError> {
        if self.can_seek() || self.can_load_at() {
            return Ok(());
        }
        match &self.attempt {
            Some(attempt) if attempt.is_open() => {
                Err(CommandError::InvalidState("stream is not seekable"))
            }
            _ => Err(NOT_LOADED),
        }
    }

    fn chapter_start(&self, index: u32) -> Option<u64> {
        let chapters = &self.attempt.as_ref()?.mirror.chapters;
        Some(chapters.get(index as usize)?.start_ms)
    }

    pub(super) fn run_command(&mut self, command: Command<R>) {
        match command {
            Command::Open(spec) => {
                self.open_id += 1;
                self.dirty = true;
                self.open(spec);
            }
            Command::OpenQueue {
                items,
                start,
                start_at,
                paused,
            } => {
                self.open_id += 1;
                self.dirty = true;
                self.open_queue(items, &start, start_at.into(), paused);
            }
            Command::ReplaceQueue(items) => self.replace_queue(items),
            Command::ReplaceQueueFor { open_id, items } => {
                // Something else opened, or playback stopped, since it was made.
                if open_id == self.open_id && !self.order.items.is_empty() {
                    self.replace_queue(items);
                } else {
                    self.discard(items);
                }
            }
            Command::RemoveItem(key) => {
                let rest = self.order.items.iter().filter(|item| item.key != key);
                let rest = rest.cloned().collect();
                self.replace_queue(rest);
            }
            Command::MoveItem { key, to } => {
                let _ = self.order.move_item(&key, to);
                self.on_queue_edited();
            }
            Command::SetQueueMode(mode) => {
                self.order.set_mode(mode);
                self.on_queue_edited();
            }
            Command::SetAfterPlayback(after) => {
                self.after = after;
                self.on_queue_edited();
            }
            Command::SetShuffleSeed(seed) => {
                self.order.set_seed(seed);
                self.on_queue_edited();
            }
            Command::Next => {
                if self.order.has_next() {
                    self.paused.want = false;
                    self.advance();
                }
            }
            Command::Previous => {
                if let Some(key) = self.order.previous_key() {
                    self.paused.want = false;
                    self.open_key(key);
                }
            }
            Command::Jump(key) => {
                if self.order.current.as_ref() != Some(&key) {
                    self.order.remember_current_for_history();
                }
                self.paused.want = false;
                self.open_key(key);
            }
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::TogglePlayPause => {
                let playing = self.attempt.as_ref().is_some_and(|attempt| {
                    let ended = attempt.phase == Phase::Ended && attempt.end_wait.is_none();
                    !attempt.has_failed() && !ended && !self.paused.want
                });
                if playing {
                    self.pause();
                } else {
                    self.play();
                }
            }
            Command::Stop => {
                self.clear_session();
                self.stop_player();
            }
            Command::Retry => self.retry(),
            Command::SetSubtitlesHidden(hidden) => {
                if !hidden {
                    self.show_subtitles();
                } else if !self.subtitles_hidden && self.player_file != PlayerFile::None {
                    self.subtitles_hidden = true;
                    self.send(PlayerCommand::SetSubtitlesHidden(true), Sent::Other);
                }
            }
            Command::SeekTo { position_ms, mode } => {
                self.seek(SeekTarget::Absolute(position_ms), mode);
            }
            Command::SeekBy { delta_ms, mode } => {
                self.seek(SeekTarget::Relative(delta_ms), mode);
            }
            Command::SeekToChapter(index) => {
                if let Some(start) = self.chapter_start(index) {
                    self.seek(SeekTarget::Absolute(start), SeekMode::Exact);
                }
            }
            Command::SetSpeed(speed) => {
                self.speed.want = speed.clamp(0.25, 4.0);
                self.dirty = true;
            }
            Command::SetVolume(volume) => {
                self.volume = volume.clamp(0.0, 130.0);
                self.dirty = true;
            }
            Command::SetMuted(muted) => {
                self.muted.want = muted;
                self.dirty = true;
            }
            Command::SetVideoEnabled(enabled) => {
                self.video.want = enabled;
                self.dirty = true;
            }
            Command::SetAudioDelay(delay) => {
                if let Some(attempt) = self.attempt.as_mut() {
                    let delay = delay.clamp(-MAX_AUDIO_DELAY_MS, MAX_AUDIO_DELAY_MS);
                    attempt.content.audio_delay_ms = delay;
                    self.dirty = true;
                    self.send_if_open(PlayerCommand::SetAudioDelay(delay));
                    self.remember_audio_delay();
                }
            }
            Command::SetSubtitleDelay(delay) => {
                if let Some(attempt) = self.attempt.as_mut() {
                    let delay = delay.clamp(-MAX_SUBTITLE_DELAY_MS, MAX_SUBTITLE_DELAY_MS);
                    attempt.content.subtitle_delay_ms = delay;
                    self.dirty = true;
                    self.send_if_open(PlayerCommand::SetSubtitleDelay(delay));
                    self.remember_subtitle_delay();
                }
            }
            Command::SelectAudio(id) => {
                self.bake_sound();
                if let Some(attempt) = self.attempt.as_mut() {
                    let previous = attempt.content.audio.replace(id);
                    attempt.mirror.select_audio(id);
                    self.dirty = true;
                    if attempt.is_open() {
                        self.send(PlayerCommand::SetAudio(id), Sent::Audio(previous));
                    }
                    self.remember_choice(TrackSlot::Audio, Some(id));
                    // An added file is added again, so its number is not kept.
                    if self.choose_audio_file(id) {
                        if let Some(attempt) = self.attempt.as_mut() {
                            attempt.content.audio = None;
                        }
                    }
                }
            }
            Command::SelectSubtitle(id) => {
                self.select_subtitle(id, SubtitleRole::Primary);
                self.remember_choice(TrackSlot::Subtitle, id);
            }
            Command::SelectSecondarySubtitle(id) => {
                self.select_subtitle(id, SubtitleRole::Secondary);
                self.remember_choice(TrackSlot::SecondarySubtitle, id);
            }
            Command::ForgetTrackChoices => self.forget_choices(),
            Command::AddSubtitle {
                request,
                source,
                name,
                title,
                lang,
                select,
            } => self.add_user_subtitle(request, source, name, title, lang, select),
            Command::AddAudio {
                request,
                source,
                url,
                title,
                lang,
            } => self.add_audio(request, source, url, title, lang),
            Command::DownloadCompanion { request, path } => {
                self.download_companion(request, &path);
            }
            Command::CancelCompanionDownload { path } => self.cancel_companion_download(&path),
            Command::SetSleepTimer(timer) => self.set_sleep(timer),
            Command::ReloadAudioOutput => {
                if self
                    .attempt
                    .as_ref()
                    .is_some_and(|a| a.phase == Phase::Loaded)
                {
                    self.bake_sound();
                    self.send(PlayerCommand::ReloadAudio, Sent::Other);
                }
            }
            Command::UpdateConfig(config) => self.update_config(*config),
            Command::Foreground => self.on_foreground(),
            Command::Background => {
                self.retry_failed_saves();
                self.save_progress(true);
            }
            Command::NetworkChanged => self.retry_source(),
            Command::Flush(request) => self.flush(request),
            Command::Close => self.close(),
            Command::Adjust(command) => self.run_adjust(command),
        }
    }

    fn send_if_open(&mut self, command: PlayerCommand) {
        if self.attempt.as_ref().is_some_and(|a| a.is_open()) {
            self.send(command, Sent::Other);
        }
    }

    fn replace_queue(&mut self, items: Vec<CoreItem<R>>) {
        if let Ok(old) = self.order.replace(items) {
            self.discard(old);
            self.on_queue_edited();
        }
    }

    fn discard(&mut self, items: Vec<CoreItem<R>>) {
        self.discarded
            .extend(items.into_iter().map(|item| item.source));
    }

    fn open(&mut self, spec: OpenSpec<R>) {
        let name = match &spec.target {
            OpenTarget::LocalPath(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            OpenTarget::Url(url) => crate::core::commands::url_filename(url),
            OpenTarget::Resolver | OpenTarget::Descriptor { .. } => None,
        };
        let key = format!("single-{}", self.next_id());
        let display_title = spec.title.clone().or(name);
        let item = CoreItem {
            key: key.clone(),
            title: display_title.clone().unwrap_or_default(),
            file_id: spec.file_id,
            plays_on_its_own: PlaysOnItsOwn::Always,
            source: spec.source.clone(),
        };
        self.start_queue(vec![item], 0, spec.paused);
        let origin = Origin {
            key,
            source: spec.source,
            title: spec.title,
            display_title,
            file_id: spec.file_id,
        };
        self.begin(origin, spec.start_at.into(), None);
    }

    fn open_queue(
        &mut self,
        items: Vec<CoreItem<R>>,
        start: &crate::queue::QueueStart,
        rule: StartRule,
        paused: bool,
    ) {
        let Ok(index) = QueueOrder::resolve_start(&items, start) else {
            return;
        };
        let item = &items[index];
        let origin = Origin {
            key: item.key.clone(),
            source: item.source.clone(),
            title: Some(item.title.clone()),
            display_title: Some(item.title.clone()),
            file_id: item.file_id,
        };
        self.start_queue(items, index, paused);
        self.begin(origin, rule, None);
    }

    /// Something new was opened explicitly: speed and order start over.
    fn start_queue(&mut self, items: Vec<CoreItem<R>>, index: usize, paused: bool) {
        self.cancel_prefetch();
        let old = self.order.open(items, index);
        self.discard(old);
        // Save and silence the old file before its settings are replaced.
        self.drop_attempt();
        self.paused.want = paused;
        self.speed.want = 1.0;
        self.queue_dirty = true;
    }

    fn play(&mut self) {
        self.dirty = true;
        let Some(attempt) = &self.attempt else {
            return;
        };
        self.paused.want = false;
        if attempt.has_failed() {
            self.retry();
        } else if attempt.phase == Phase::Ended {
            self.replay();
        }
    }

    pub(super) fn pause(&mut self) {
        let Some(attempt) = &self.attempt else {
            return;
        };
        if attempt.has_failed() || self.paused.want {
            return;
        }
        self.paused.want = true;
        self.dirty = true;
        self.force_position = true;
        if attempt.phase == Phase::Loaded {
            self.save_progress(false);
        }
    }

    fn retry(&mut self) {
        let Some(attempt) = &self.attempt else {
            return;
        };
        // A seek still waiting for the file is where the user wants to be.
        let start = match attempt.held_seek {
            Some((SeekTarget::Absolute(ms), _)) => StartRule::Position(ms),
            Some((SeekTarget::Relative(delta), _)) => {
                let from = match attempt.resume_rule() {
                    StartRule::Position(ms) => ms,
                    _ => 0,
                };
                StartRule::Position(from.saturating_add_signed(delta))
            }
            None => attempt.resume_rule(),
        };
        // Only a seek that ran out of data has a last real position to fall back
        // on; one held while the file was still opening has shown nothing yet.
        let chosen = attempt.wanted_ms.is_some();
        self.retry_subtitles();
        let Some(attempt) = &self.attempt else {
            return;
        };
        let loaded = !matches!(attempt.phase, Phase::Resolving(_) | Phase::Preparing(_));
        if loaded && attempt.content.source_changed {
            return self.reconnect(start);
        }
        // A file that comes over the network starts again from the source:
        // the connection or the password it was opened with may be out of date.
        let broken = match attempt.phase {
            Phase::PlayFailed(_) => true,
            Phase::Loading(_) | Phase::Loaded => {
                matches!(attempt.content.health, Health::Failed { .. })
            }
            _ => false,
        };
        match attempt.phase {
            Phase::OpenFailed(_) => self.reconnect(start),
            _ if broken && !attempt.content.local => self.reconnect(start),
            Phase::PlayFailed(_) => {
                self.retry_source();
                self.reload(start);
            }
            Phase::Ended => self.replay(),
            _ => self.retry_source(),
        }
        if let Some(attempt) = self.attempt.as_mut().filter(|_| chosen) {
            attempt.start_is_seek = true;
        }
    }

    fn retry_subtitles(&mut self) {
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.content.subtitles.retry_failed();
        }
    }

    fn retry_source(&mut self) {
        let registration = self
            .attempt
            .as_ref()
            .and_then(|attempt| attempt.content.registration);
        if let Some(registration) = registration {
            self.emit(Effect::RetrySource(registration));
        }
    }

    pub(super) fn on_source_health(&mut self, registration: RegistrationId, health: Health) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let content = &mut attempt.content;
        if content.registration != Some(registration) {
            return;
        }
        // Also announced after a retry, when nothing changed.
        if health == Health::Healthy {
            content.subtitles.retry_failed();
            attempt.waiting.gave_up = None;
        }
        if content.health == health {
            return;
        }
        let failed = matches!(health, Health::Failed { .. });
        content.source_changed |= matches!(
            health,
            Health::Failed {
                category: velox_player::ConnectionLostKind::SourceChanged,
                ..
            }
        );
        if failed {
            attempt.waiting.gave_up = Some(health.clone());
        }
        content.health = health;
        self.dirty = true;
        if failed {
            self.save_progress(false);
        }
    }

    fn on_foreground(&mut self) {
        if let Some(attempt) = &self.attempt {
            let opening = matches!(
                attempt.phase,
                Phase::Resolving(_) | Phase::Preparing(_) | Phase::OpenFailed(_)
            );
            if attempt.content.source_changed && !opening {
                let start = attempt.resume_rule();
                return self.reopen(start);
            }
        }
        // Also with nothing playing: the next item opens through the proxy.
        if self.probe.is_none() {
            let registration = self
                .attempt
                .as_ref()
                .and_then(|attempt| attempt.content.registration);
            let work = Work::ProbeProxy { registration };
            let job = self.start_job(super::attempt::JobPurpose::Probe, work);
            self.probe = Some(job);
        }
    }

    /// Sends what changed, and what the player refused last time.
    pub(super) fn update_config(&mut self, config: PlayerConfig) {
        let previous = self.config.to_mpv_options();
        for (name, value) in config.to_mpv_options() {
            // Belongs to the subtitle style, which may override it.
            if name == "sub-font" {
                continue;
            }
            // The video output is chosen when the player is created; changing
            // it under a running one can leave the picture blank.
            if name == "gpu-api" || name == "gpu-context" {
                continue;
            }
            if self.hold_for_light_rendering(&name) {
                continue;
            }
            let refused = self.refused_options.remove(&name);
            if refused || previous.get(&name) != Some(&value) {
                let sent = Sent::Option(name.clone());
                self.send(PlayerCommand::SetOption { name, value }, sent);
            }
        }
        self.config = config;
    }

    fn clear_session(&mut self) {
        self.cancel_prefetch();
        self.drop_attempt();
        self.leave_end();
        let old = self.order.clear();
        self.discard(old);
        self.set_sleep(velox_player::SleepTimer::Off);
        self.paused.want = false;
        self.queue_dirty = true;
    }

    fn close(&mut self) {
        if self.closing {
            return;
        }
        self.retry_failed_saves();
        self.clear_session();
        if let Some(job) = self.probe.take() {
            self.abandon_job(job);
        }
        self.stop_player();
        self.closing = true;
    }
}

fn check_target(target: &OpenTarget) -> Result<(), CommandError> {
    match target {
        OpenTarget::Resolver => Ok(()),
        OpenTarget::LocalPath(path) if path.is_absolute() => Ok(()),
        OpenTarget::LocalPath(_) => {
            Err(CommandError::invalid("path", "local path must be absolute"))
        }
        OpenTarget::Url(url) => velox_protocol::HttpClient::parse_url(url)
            .map(|_| ())
            .map_err(|error| CommandError::invalid("url", error.to_string())),
        OpenTarget::Descriptor { regular_file: true } => Ok(()),
        OpenTarget::Descriptor { .. } => Err(CommandError::invalid(
            "fd",
            "descriptor is not a regular file",
        )),
    }
}

pub(super) fn url_filename(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let name = parsed.path_segments()?.next_back()?;
    Some(if name.is_empty() { "media" } else { name }.to_string())
}
