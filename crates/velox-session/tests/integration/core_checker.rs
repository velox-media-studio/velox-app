//! The public pure core against a minimal fake world and its own small checker,
//! separate from the model tests in `src/core/tests/`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use velox_player::{
    AfterPlayback, EndFileReason, MediaTrack, OpenErrorCategory, OpenErrorInfo, PlaybackStatus,
    PlayerConfig, PlayerEvent, QueueMode, SeekMode, SleepTimer, TrackType,
};
use velox_session::core::*;
use velox_session::{CompanionEntry, StartAt};

#[derive(Default)]
struct World {
    core: Option<SessionCore<u64>>,
    now: u64,
    commands: VecDeque<(CommandId, PlayerCommand)>,
    signals: VecDeque<PlayerSignal>,
    jobs: VecDeque<(JobId, Work<u64>)>,
    held: Vec<(JobId, Work<u64>)>,
    hold_subtitle_jobs: bool,
    fail_seeks: bool,
    proxied: bool,
    companions: Option<CompanionKind>,
    next_id: u64,
    entry: i64,
    /// media -> file
    media: BTreeMap<u64, u64>,
    /// What the player plays.
    file: Option<u64>,
    position: u64,
    duration: u64,
    eof: bool,
    saves: Vec<velox_session::progress::ProgressSample>,
    sent: Vec<PlayerCommand>,
    volume: f64,
    released: BTreeSet<Resource>,
    double_release: Vec<Resource>,
    /// Saves wait for `answer_save`.
    hold_saves: bool,
    held_saves: Vec<(u64, u64)>,
    refuse_saves: bool,
    replies: Vec<RequestId>,
    tracks: Vec<MediaTrack>,
    fail_prepare: bool,
    fail_downloads: bool,
}

impl World {
    fn new() -> Self {
        Self::with_companions(0)
    }

    fn with_companions(companion_limit: usize) -> Self {
        let options = CoreOptions {
            companion_limit,
            ..CoreOptions::default()
        };
        World {
            core: Some(SessionCore::new(PlayerConfig::default(), options)),
            duration: 600_000,
            volume: 100.0,
            ..World::default()
        }
    }

    fn core(&mut self) -> &mut SessionCore<u64> {
        self.core.as_mut().unwrap()
    }

    fn state(&self) -> velox_player::PlayerState {
        self.core.as_ref().unwrap().state()
    }

    fn take(&mut self, effects: Vec<Effect<u64>>) {
        for effect in effects {
            match effect {
                Effect::Player { id, command } => self.commands.push_back((id, command)),
                Effect::Start { job, work } => self.jobs.push_back((job, work)),
                Effect::Save { seq, sample } => {
                    self.saves.push(sample.clone());
                    if self.hold_saves {
                        self.held_saves.push((sample.file_id, seq));
                    } else {
                        self.answer_save(sample.file_id, seq, !self.refuse_saves);
                    }
                }
                Effect::Reply { request, .. } => self.replies.push(request),
                Effect::Release(resource) if !self.released.insert(resource) => {
                    self.double_release.push(resource);
                }
                _ => {}
            }
        }
    }

    fn answer_save(&mut self, file_id: u64, seq: u64, ok: bool) {
        self.input(Input::ProgressSaved { file_id, seq, ok });
    }

    fn input(&mut self, input: Input<u64>) {
        let now = self.now;
        let effects = self.core().handle(now, input);
        self.take(effects);
    }

    fn cmd(&mut self, command: Command<u64>) -> Result<(), CommandError> {
        let now = self.now;
        let effects = self.core().command(now, command)?;
        self.take(effects);
        Ok(())
    }

    /// One thing the outside world does. Returns false when nothing is left.
    fn step(&mut self, pick: u64) -> bool {
        let mut kinds = Vec::new();
        if !self.commands.is_empty() {
            kinds.push(0);
        }
        if !self.signals.is_empty() {
            kinds.push(1);
        }
        if !self.jobs.is_empty() {
            kinds.push(2);
        }
        if kinds.is_empty() {
            return false;
        }
        match kinds[(pick % kinds.len() as u64) as usize] {
            0 => self.run_player_command(),
            1 => {
                let signal = self.signals.pop_front().unwrap();
                self.input(Input::Player(signal));
            }
            _ => self.run_job(),
        }
        true
    }

    fn pump(&mut self) {
        for _ in 0..10_000 {
            if !self.step(0) {
                return;
            }
        }
        panic!("world never went quiet");
    }

    fn event(&mut self, event: PlayerEvent) {
        self.signals.push_back(PlayerSignal::Event(event));
    }

    fn run_player_command(&mut self) {
        let (id, command) = self.commands.pop_front().unwrap();
        self.sent.push(command.clone());
        let mut result = Ok(PlayerReply::Done);
        match command {
            PlayerCommand::Load(params) => {
                if let Some(old) = self.file.take() {
                    let _ = old;
                    let entry_id = self.entry;
                    self.event(PlayerEvent::EndFile {
                        entry_id,
                        reason: EndFileReason::Stop,
                        error_code: 0,
                    });
                }
                self.entry += 1;
                self.file = params.url.rsplit('/').next().unwrap().parse().ok();
                // Every file has its own length, so a mixed-up sample shows.
                self.duration = 600_000 + self.file.unwrap_or(0);
                self.position = params.start_ms.unwrap_or(0).min(self.duration);
                self.eof = false;
                self.volume = params.volume;
                let entry_id = self.entry;
                self.event(PlayerEvent::StartFile { entry_id });
                self.event(PlayerEvent::FileLoaded);
                self.event(PlayerEvent::PlaybackRestart);
                result = Ok(PlayerReply::Entry(entry_id));
            }
            PlayerCommand::Stop => {
                if self.file.take().is_some() {
                    let entry_id = self.entry;
                    self.event(PlayerEvent::EndFile {
                        entry_id,
                        reason: EndFileReason::Stop,
                        error_code: 0,
                    });
                }
            }
            PlayerCommand::SetVolume(volume) => self.volume = volume,
            PlayerCommand::Seek { target, .. } => {
                if self.fail_seeks || self.file.is_none() {
                    result = Err("seek refused".into());
                } else {
                    let to = match target {
                        SeekTarget::Absolute(ms) => ms,
                        SeekTarget::Relative(delta) => self.position.saturating_add_signed(delta),
                    };
                    self.position = to.min(self.duration);
                    self.eof = self.position >= self.duration;
                    self.event(PlayerEvent::Seek);
                    self.event(PlayerEvent::PlaybackRestart);
                }
            }
            PlayerCommand::Query(kind) => {
                let mut props = Vec::new();
                if self.file.is_some() {
                    props.push(Prop::EofReached(self.eof));
                    props.push(Prop::Seeking(false));
                    props.push(Prop::Position(Some(self.position)));
                    props.push(Prop::Duration(Some(self.duration)));
                    if kind == QueryKind::Full {
                        props.push(Prop::Seekable(true));
                        props.push(Prop::CacheEnd(Some(self.duration)));
                        if !self.tracks.is_empty() {
                            props.push(Prop::Tracks(self.tracks.clone()));
                        }
                    }
                }
                result = Ok(PlayerReply::Props(props));
            }
            PlayerCommand::Fence(number) => {
                self.signals.push_back(PlayerSignal::Fence(number));
            }
            _ => {}
        }
        self.input(Input::PlayerReply { id, result });
    }

    fn fresh(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn run_job(&mut self) {
        let (job, work) = self.jobs.pop_front().unwrap();
        let held = matches!(
            work,
            Work::PrepareSubtitle { .. } | Work::DownloadCompanion { .. }
        );
        if held && self.hold_subtitle_jobs {
            self.held.push((job, work));
            return;
        }
        self.finish_job(job, work);
    }

    fn finish_job(&mut self, job: JobId, work: Work<u64>) {
        let result = match work {
            Work::MeasureFile { .. } => JobResult::Measured(None),
            Work::Resolve { source, .. } => {
                let media = self.fresh();
                self.media.insert(media, source);
                JobResult::Resolved(Resolved {
                    file_id: None,
                    media: MediaId(media),
                    filename: "movie.mkv".into(),
                    companions: self.companions.unwrap_or(CompanionKind::None),
                })
            }
            Work::Prepare {
                media,
                registration,
                ..
            } if !self.fail_prepare => {
                let file = self.media[&media.0];
                let route = if self.proxied {
                    Route::Proxy(registration.unwrap_or_else(|| RegistrationId(self.fresh())))
                } else {
                    Route::Direct
                };
                JobResult::Prepared(Prepared {
                    url: format!("fake://x/{file}"),
                    route,
                    resume: None,
                    bars: None,
                    recalled: None,
                })
            }
            Work::CheckEnd { .. } => JobResult::End(EndEvidence {
                healthy: true,
                delivered_to_end: true,
            }),
            Work::ProbeProxy { .. } => JobResult::Probed { rebound: false },
            Work::ListCompanions { .. } => JobResult::Listed(vec![CompanionEntry {
                path: "movie.en.srt".into(),
                size: Some(10),
                is_dir: false,
            }]),
            Work::ScanLocalSubtitles { .. } => JobResult::Scanned(Vec::new()),
            Work::Prepare { .. } => JobResult::Failed(offline()),
            Work::DownloadCompanion { .. } if self.fail_downloads => JobResult::Failed(offline()),
            Work::DownloadCompanion { .. } | Work::PrepareSubtitle { .. } => {
                let file = self.fresh();
                JobResult::Subtitle(SubtitleFile {
                    file: FileId(file),
                    path: format!("/sub/{file}.srt"),
                    bytes: 10,
                })
            }
        };
        self.input(Input::JobDone { job, result });
    }

    /// Finishes one held subtitle job.
    fn release_one(&mut self, index: usize) {
        let (job, work) = self.held.remove(index);
        self.finish_job(job, work);
        self.pump();
    }

    fn release_held(&mut self) {
        self.hold_subtitle_jobs = false;
        for (job, work) in std::mem::take(&mut self.held) {
            self.finish_job(job, work);
        }
        self.pump();
    }

    fn open(&mut self, file: u64, paused: bool) {
        self.cmd(Command::Open(OpenSpec {
            source: file,
            target: OpenTarget::Resolver,
            title: None,
            file_id: Some(file),
            start_at: StartAt::Beginning,
            paused,
        }))
        .unwrap();
        self.pump();
    }

    fn reach_end(&mut self) {
        self.position = self.duration;
        self.eof = true;
        self.signals
            .push_back(PlayerSignal::Prop(Prop::EofReached(true)));
        self.pump();
    }

    fn advance(&mut self, ms: u64) {
        self.now += ms;
        self.input(Input::Timer);
        self.pump();
    }
}

/// Contract section 5: "Saving. Every 10 seconds while playing, on pause, after
/// a seek, ...". A seek made while paused is never saved.
#[test]
fn seek_while_paused_is_saved() {
    let mut w = World::new();
    w.open(1, true);
    w.cmd(Command::SeekTo {
        position_ms: 300_000,
        mode: SeekMode::Exact,
    })
    .unwrap();
    w.pump();
    w.advance(60_000);
    let positions: Vec<u64> = w.saves.iter().map(|s| s.position_ms).collect();
    assert!(
        positions.contains(&300_000),
        "seek to 300000 while paused was never saved; saves: {positions:?}"
    );
}

/// Drag, then press pause before the player finished the seek.
#[test]
fn pause_right_after_seek_still_saves_the_new_position() {
    let mut w = World::new();
    w.open(1, false);
    w.cmd(Command::SeekTo {
        position_ms: 300_000,
        mode: SeekMode::Exact,
    })
    .unwrap();
    w.cmd(Command::Pause).unwrap();
    w.pump();
    w.advance(60_000);
    let positions: Vec<u64> = w.saves.iter().map(|s| s.position_ms).collect();
    assert!(
        positions.contains(&300_000),
        "seek then pause lost the new position; saves: {positions:?}"
    );
}

/// The user turns subtitles off after asking for one; the late result must not
/// turn them on again.
fn subtitles_off_while(command: Command<u64>, companions: Option<CompanionKind>) {
    let mut w = World::new();
    w.companions = companions;
    w.open(1, false);
    w.hold_subtitle_jobs = true;
    w.cmd(command).unwrap();
    w.pump();
    assert_eq!(w.held.len(), 1, "the job is running");
    w.cmd(Command::SelectSubtitle(None)).unwrap();
    w.pump();
    w.sent.clear();
    w.release_held();
    let selected: Vec<_> = w
        .sent
        .iter()
        .filter(|c| matches!(c, PlayerCommand::AddSubtitle { select: true, .. }))
        .collect();
    assert!(
        selected.is_empty(),
        "subtitles were switched on again after the user turned them off: {selected:?}"
    );
}

#[test]
fn subtitles_stay_off_when_a_pending_add_finishes() {
    subtitles_off_while(
        Command::AddSubtitle {
            request: RequestId(1),
            source: SubtitleSourceId(1),
            name: Some("a.srt".into()),
            title: None,
            lang: None,
            select: true,
        },
        None,
    );
}

#[test]
fn subtitles_stay_off_when_a_pending_download_finishes() {
    subtitles_off_while(
        Command::DownloadCompanion {
            request: RequestId(1),
            path: "movie.en.srt".into(),
        },
        Some(CompanionKind::Remote),
    );
}

/// Ended and paused on the last frame, the app comes back and the proxy has a
/// new port: dragging the bar back must still work.
#[test]
fn seek_back_from_the_end_after_the_proxy_moved() {
    let mut w = World::new();
    w.proxied = true;
    w.cmd(Command::SetAfterPlayback(AfterPlayback::Pause))
        .unwrap();
    w.open(1, false);
    w.reach_end();
    assert_eq!(w.state().status, PlaybackStatus::Ended);
    w.input(Input::ProxyRebound);
    w.pump();
    let state = w.state();
    assert!(state.seekable, "the state says the file is seekable");
    let result = w.cmd(Command::SeekTo {
        position_ms: 100_000,
        mode: SeekMode::Exact,
    });
    assert_eq!(
        result,
        Ok(()),
        "seek refused although state.seekable is true"
    );
}

/// A seek the player refuses while the start seek is still pending must not
/// switch progress saving off for the rest of the file.
#[test]
fn refused_seek_during_start_does_not_disable_saving() {
    let mut w = World::new();
    w.cmd(Command::Open(OpenSpec {
        source: 1,
        target: OpenTarget::Resolver,
        title: None,
        file_id: Some(1),
        start_at: StartAt::Beginning,
        paused: false,
    }))
    .unwrap();
    // Run until FileLoaded was delivered, but not PlaybackRestart.
    loop {
        let restart_next = matches!(
            w.signals.front(),
            Some(PlayerSignal::Event(PlayerEvent::PlaybackRestart))
        );
        if restart_next && w.state().seekable {
            break;
        }
        if !w.commands.is_empty() {
            w.run_player_command();
        } else if !w.jobs.is_empty() {
            w.run_job();
        } else {
            assert!(w.step(0), "never loaded");
        }
    }
    w.fail_seeks = true;
    w.cmd(Command::SeekTo {
        position_ms: 100_000,
        mode: SeekMode::Exact,
    })
    .unwrap();
    w.pump();
    w.fail_seeks = false;
    // The file now plays for a while.
    for second in 1..=30 {
        w.position = second * 1_000;
        w.signals
            .push_back(PlayerSignal::Prop(Prop::Position(Some(w.position))));
        w.advance(1_000);
    }
    w.cmd(Command::Pause).unwrap();
    w.pump();
    assert!(
        !w.saves.is_empty(),
        "30 s of playback and a pause saved nothing"
    );
    w.reach_end();
    assert_eq!(
        w.state().status,
        PlaybackStatus::Ended,
        "error: {:?}",
        w.state().error
    );
}

fn offline() -> OpenErrorInfo {
    OpenErrorInfo {
        category: OpenErrorCategory::Interrupted,
        message: "offline".into(),
    }
}

fn seek_to(w: &mut World, position_ms: u64) -> Result<(), CommandError> {
    w.cmd(Command::SeekTo {
        position_ms,
        mode: SeekMode::Exact,
    })
}

fn seeks(w: &World) -> usize {
    let seek = |c: &&PlayerCommand| matches!(c, PlayerCommand::Seek { .. });
    w.sent.iter().filter(seek).count()
}

fn track(id: i64, track_type: TrackType, lang: &str) -> MediaTrack {
    MediaTrack {
        id,
        track_type,
        title: None,
        lang: Some(lang.into()),
        codec: Some("x".into()),
        codec_profile: None,
        is_default: false,
        is_forced: false,
        is_selected: false,
        is_external: false,
        external_filename: None,
        channels: None,
        channel_layout: None,
        is_album_art: false,
        hearing_impaired: false,
        dolby_vision_profile: None,
        width: None,
        height: None,
        fps: None,
        subtitle_role: None,
    }
}

fn add_subtitle(w: &mut World, request: u64, name: &str) {
    w.cmd(Command::AddSubtitle {
        request: RequestId(request),
        source: SubtitleSourceId(request),
        name: Some(name.into()),
        title: None,
        lang: None,
        select: true,
    })
    .unwrap();
    w.pump();
}

fn added(w: &World) -> Vec<(String, bool)> {
    w.sent
        .iter()
        .filter_map(|command| match command {
            PlayerCommand::AddSubtitle { title, select, .. } => Some((title.clone(), *select)),
            _ => None,
        })
        .collect()
}

#[test]
fn the_last_subtitle_asked_for_wins_whatever_finishes_first() {
    for order in [[0, 0], [1, 0]] {
        let mut w = World::new();
        w.open(1, false);
        w.hold_subtitle_jobs = true;
        add_subtitle(&mut w, 1, "first.srt");
        add_subtitle(&mut w, 2, "second.srt");
        w.sent.clear();
        for index in order {
            w.release_one(index);
        }
        let selected: Vec<_> = added(&w).into_iter().filter(|(_, s)| *s).collect();
        assert_eq!(selected.len(), 1, "{order:?}: {:?}", added(&w));
        assert_eq!(selected[0].0, "second", "{order:?}");
    }
}

#[test]
fn a_completed_record_survives_a_replay_while_the_store_refuses() {
    for first_refused_only in [false, true] {
        let mut w = World::new();
        w.cmd(Command::SetAfterPlayback(AfterPlayback::Pause))
            .unwrap();
        w.open(1, false);
        w.refuse_saves = true;
        w.reach_end();
        w.refuse_saves = !first_refused_only;
        seek_to(&mut w, 100_000).unwrap();
        w.pump();
        w.refuse_saves = false;
        w.saves.clear();
        w.cmd(Command::Flush(RequestId(9))).unwrap();
        w.pump();
        let written: Vec<_> = w
            .saves
            .iter()
            .map(|s| (s.completed, s.position_ms))
            .collect();
        assert_eq!(written.first(), Some(&(true, 600_001)), "{written:?}");
        assert_eq!(written.last(), Some(&(false, 100_000)), "{written:?}");
        assert_eq!(w.replies, [RequestId(9)]);
    }
}

#[test]
fn flush_waits_for_a_write_when_a_newer_sample_arrives() {
    let mut w = World::new();
    w.open(1, false);
    w.hold_saves = true;
    w.cmd(Command::Flush(RequestId(9))).unwrap();
    w.pump();
    let flushed = *w.held_saves.last().expect("a sample was saved");
    seek_to(&mut w, 100_000).unwrap();
    w.pump();
    w.advance(500);
    assert_eq!(w.held_saves.len(), 2, "a newer sample is on its way");
    assert!(w.replies.is_empty(), "nothing is written yet");
    w.answer_save(flushed.0, flushed.1, true);
    assert_eq!(w.replies, [RequestId(9)]);
}

#[test]
fn absurd_delays_are_clamped_and_non_finite_values_refused() {
    let mut w = World::new();
    w.open(1, false);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(w.cmd(Command::SetSpeed(bad)).is_err(), "speed {bad}");
        assert!(w.cmd(Command::SetVolume(bad)).is_err(), "volume {bad}");
    }
    w.cmd(Command::SetSpeed(1e308)).unwrap();
    w.cmd(Command::SetVolume(-1e308)).unwrap();
    assert_eq!((w.state().speed, w.state().volume), (4.0, 0.0));
    for (given, audio, subtitle) in [
        (i64::MAX, 60_000, 3_600_000),
        (i64::MIN, -60_000, -3_600_000),
    ] {
        w.cmd(Command::SetAudioDelay(given)).unwrap();
        w.cmd(Command::SetSubtitleDelay(given)).unwrap();
        assert_eq!(w.state().audio_delay_ms, audio);
        assert_eq!(w.state().subtitle_delay_ms, subtitle);
    }
}

/// Opens a proxied file, makes choices, and lets the reload after a port
/// change fail. `after` is the file as it is when the user retries.
fn choices_after_a_failed_reload(after: Vec<MediaTrack>) -> World {
    use TrackType::{Audio, Subtitle};
    let mut w = World::new();
    w.proxied = true;
    w.tracks = vec![
        track(1, Audio, "en"),
        track(2, Audio, "ja"),
        track(1, Subtitle, "en"),
        track(2, Subtitle, "fr"),
    ];
    w.open(1, false);
    add_subtitle(&mut w, 1, "mine.srt");
    w.cmd(Command::SelectAudio(2)).unwrap();
    w.cmd(Command::SelectSubtitle(Some(2))).unwrap();
    w.cmd(Command::SelectSecondarySubtitle(Some(1))).unwrap();
    w.cmd(Command::SetAudioDelay(250)).unwrap();
    w.cmd(Command::SetSubtitleDelay(-500)).unwrap();
    w.pump();
    w.fail_prepare = true;
    w.input(Input::ProxyRebound);
    w.pump();
    assert_eq!(w.state().status, PlaybackStatus::Error);
    // Still offline once.
    w.cmd(Command::Retry).unwrap();
    w.pump();
    w.fail_prepare = false;
    w.tracks = after;
    w.sent.clear();
    w.cmd(Command::Retry).unwrap();
    w.pump();
    assert_eq!(w.state().status, PlaybackStatus::Playing);
    assert_eq!(w.state().audio_delay_ms, 250);
    assert_eq!(w.state().subtitle_delay_ms, -500);
    let mine = added(&w).iter().filter(|(t, _)| t == "mine").count();
    assert_eq!(mine, 1, "the added subtitle is back: {:?}", w.sent);
    w
}

#[test]
fn a_retry_of_the_same_file_restores_every_choice() {
    use TrackType::{Audio, Subtitle};
    let w = choices_after_a_failed_reload(vec![
        track(1, Audio, "en"),
        track(2, Audio, "ja"),
        track(1, Subtitle, "en"),
        track(2, Subtitle, "fr"),
    ]);
    for expected in [
        PlayerCommand::SetAudio(2),
        PlayerCommand::SetSubtitle(Some(2)),
        PlayerCommand::SetSecondarySubtitle(Some(1)),
    ] {
        assert!(
            w.sent.contains(&expected),
            "{expected:?} not in {:?}",
            w.sent
        );
    }
}

#[test]
fn a_retry_of_a_changed_file_finds_tracks_by_language() {
    use TrackType::{Audio, Subtitle};
    let w = choices_after_a_failed_reload(vec![
        track(1, Audio, "ja"),
        track(2, Audio, "de"),
        track(5, Subtitle, "en"),
    ]);
    assert!(w.sent.contains(&PlayerCommand::SetAudio(1)), "{:?}", w.sent);
    assert!(
        w.sent
            .contains(&PlayerCommand::SetSecondarySubtitle(Some(5))),
        "{:?}",
        w.sent
    );
    // French is gone, so the primary subtitle is left to the player.
    let primary = |c: &PlayerCommand| matches!(c, PlayerCommand::SetSubtitle(_));
    assert!(!w.sent.iter().any(primary), "{:?}", w.sent);
}

#[test]
fn a_failed_automatic_download_is_tried_again() {
    for (turned_off, by_reload) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut w = World::with_companions(3);
        w.proxied = true;
        w.companions = Some(CompanionKind::Remote);
        w.fail_downloads = true;
        let mut config = PlayerConfig::default();
        config.subtitle.preferred_languages = vec!["en".into()];
        w.cmd(Command::UpdateConfig(Box::new(config))).unwrap();
        w.open(1, false);
        assert!(added(&w).is_empty());
        if turned_off {
            w.cmd(Command::SelectSubtitle(None)).unwrap();
            w.pump();
        }
        w.fail_downloads = false;
        if by_reload {
            w.input(Input::ProxyRebound);
        } else {
            w.cmd(Command::Retry).unwrap();
        }
        w.pump();
        let added = added(&w);
        assert_eq!(added.len(), 1, "turned_off={turned_off}: {added:?}");
        assert_eq!(added[0].1, !turned_off, "turned_off={turned_off}");
    }
}

fn repeating() -> World {
    let mut w = World::new();
    w.cmd(Command::SetQueueMode(QueueMode::RepeatOne)).unwrap();
    w.open(1, false);
    w.sent.clear();
    w
}

#[test]
fn a_replay_lets_the_sound_finish_and_starts_are_a_second_apart() {
    let mut w = repeating();
    w.reach_end();
    assert_eq!(w.state().status, PlaybackStatus::Playing);
    w.advance(299);
    assert_eq!(seeks(&w), 0, "the last sound is still playing");
    w.advance(1);
    assert_eq!(seeks(&w), 1);
    // The next end comes at once.
    w.reach_end();
    w.advance(999);
    assert_eq!(seeks(&w), 1);
    w.advance(1);
    assert_eq!(seeks(&w), 2);
}

#[test]
fn leaving_the_end_calls_the_waiting_replay_off() {
    for command in [
        Command::SeekTo {
            position_ms: 100_000,
            mode: SeekMode::Exact,
        },
        Command::Stop,
        Command::OpenQueue {
            items: vec![item(2)],
            start: velox_session::QueueStart::Index(0),
            start_at: StartAt::Beginning,
            paused: false,
        },
    ] {
        let mut w = repeating();
        w.reach_end();
        w.cmd(command.clone()).unwrap();
        w.pump();
        let before = seeks(&w);
        w.advance(5_000);
        assert_eq!(seeks(&w), before, "{command:?}");
    }
    // Play does not wait.
    let mut w = repeating();
    w.reach_end();
    w.cmd(Command::Play).unwrap();
    w.pump();
    w.advance(5_000);
    assert_eq!(seeks(&w), 1);
}

#[test]
fn what_is_chosen_during_the_wait_counts() {
    let mut w = repeating();
    w.reach_end();
    w.cmd(Command::SetQueueMode(QueueMode::Sequential)).unwrap();
    w.advance(5_000);
    assert_eq!(seeks(&w), 0);
    assert_eq!(w.state().status, PlaybackStatus::Ended);
    assert!(w.state().queue.unwrap().finished);

    let mut w = repeating();
    w.reach_end();
    w.cmd(Command::TogglePlayPause).unwrap();
    assert_eq!(w.state().status, PlaybackStatus::Paused);
    w.advance(5_000);
    assert_eq!(seeks(&w), 1);
    assert_eq!(w.state().status, PlaybackStatus::Paused);
}

#[test]
fn dragging_from_the_end_after_the_proxy_moved_loads_from_there() {
    let mut w = World::new();
    w.proxied = true;
    w.cmd(Command::SetAfterPlayback(AfterPlayback::Pause))
        .unwrap();
    w.open(1, false);
    w.reach_end();
    w.input(Input::ProxyRebound);
    let open_id = w.core().open_id();
    w.sent.clear();
    seek_to(&mut w, 100_000).unwrap();
    // A second drag while the file is still loading.
    seek_to(&mut w, 200_000).unwrap();
    w.pump();
    let state = w.state();
    assert_eq!(state.open_id, open_id);
    assert_eq!(state.status, PlaybackStatus::Paused);
    assert_eq!(state.position_ms, 200_000);
    // Saved once no end has shown up at the target.
    w.advance(500);
    assert!(w.saves.iter().any(|s| s.position_ms == 200_000));
}

// ---------------------------------------------------------------------------
// Random histories with a small independent checker.

struct Rng(u64);
impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 33) % n
    }
}

fn item(n: u64) -> CoreItem<u64> {
    CoreItem {
        key: format!("k{n}"),
        title: format!("t{n}"),
        file_id: Some(n),
        plays_on_its_own: match n {
            3 => velox_session::PlaysOnItsOwn::WhenRepeatingOrShuffling,
            4 => velox_session::PlaysOnItsOwn::Never,
            _ => velox_session::PlaysOnItsOwn::Always,
        },
        source: n,
    }
}

fn history(seed: u64, log: &mut Vec<String>) -> Result<(), String> {
    let mut rng = Rng(seed.wrapping_mul(7919) + 1);
    let mut w = World::new();
    w.proxied = rng.next(2) == 0;
    let mut user_volume = 100.0;
    for step in 0..150 {
        let choice = rng.next(29);
        let command = match choice {
            0 => Some(Command::OpenQueue {
                items: (1..=1 + rng.next(3)).map(item).collect(),
                start: velox_session::QueueStart::Index(0),
                start_at: StartAt::Beginning,
                paused: rng.next(4) == 0,
            }),
            1 => Some(Command::Next),
            2 => Some(Command::Previous),
            3 => Some(Command::Stop),
            4 => Some(Command::Pause),
            5 => Some(Command::Play),
            6 => Some(Command::SeekTo {
                position_ms: rng.next(7) * 100_000,
                mode: SeekMode::Exact,
            }),
            7 => Some(Command::SetSleepTimer(match rng.next(3) {
                0 => SleepTimer::Off,
                1 => SleepTimer::Minutes(1),
                _ => SleepTimer::EndOfItem,
            })),
            8 => {
                user_volume = (rng.next(10) * 10) as f64;
                Some(Command::SetVolume(user_volume))
            }
            9 => Some(Command::SetQueueMode(match rng.next(4) {
                0 => QueueMode::Sequential,
                1 => QueueMode::RepeatOne,
                2 => QueueMode::RepeatAll,
                _ => QueueMode::Shuffle,
            })),
            10 => Some(Command::SetAfterPlayback(match rng.next(3) {
                0 => AfterPlayback::Next,
                1 => AfterPlayback::Pause,
                _ => AfterPlayback::Close,
            })),
            11 => Some(Command::ReplaceQueue(
                (1..=4).filter(|_| rng.next(2) == 0).map(item).collect(),
            )),
            12 => Some(Command::MoveItem {
                key: format!("k{}", 1 + rng.next(4)),
                to: rng.next(6) as usize,
            }),
            13 => Some(Command::Retry),
            14 => Some(Command::Background),
            19 => Some(Command::DownloadCompanion {
                request: RequestId(1_000 + step),
                path: "movie.en.srt".into(),
            }),
            20 => Some(Command::CancelCompanionDownload {
                path: "movie.en.srt".into(),
            }),
            24 => Some(Command::Adjust(AdjustCommand::Sound(
                velox_player::SoundSettings {
                    boost_percent: 100 + rng.next(3) as u32 * 50,
                    ..Default::default()
                },
            ))),
            25 => Some(Command::Adjust(AdjustCommand::StepFrame {
                backward: rng.next(2) == 0,
            })),
            26 => Some(Command::Adjust(AdjustCommand::StepSubtitle {
                backward: rng.next(2) == 0,
            })),
            27 => Some(Command::Adjust(match rng.next(3) {
                0 => AdjustCommand::SetLoopStart(rng.next(4) * 100_000),
                1 => AdjustCommand::SetLoopEnd(rng.next(7) * 100_000),
                _ => AdjustCommand::ClearLoop,
            })),
            28 => Some(Command::Adjust(AdjustCommand::Picture(
                velox_player::PictureSettings {
                    contrast: rng.next(3) as i32,
                    hardware_decoding: rng.next(2) == 0,
                    ..Default::default()
                },
            ))),
            _ => None,
        };
        if let Some(command) = command {
            log.push(format!("{step} now={} {command:?}", w.now));
            let _ = w.cmd(command);
        } else {
            match choice {
                15 => {
                    let ms = [100, 300, 1_000, 5_000, 30_000, 61_000][rng.next(6) as usize];
                    log.push(format!("{step} advance {ms}"));
                    w.now += ms;
                    w.input(Input::Timer);
                }
                16 if w.file.is_some() => {
                    log.push(format!("{step} eof of {:?}", w.file));
                    w.position = w.duration;
                    w.eof = true;
                    w.signals
                        .push_back(PlayerSignal::Prop(Prop::EofReached(true)));
                }
                17 if w.file.is_some() => {
                    log.push(format!("{step} error of {:?}", w.file));
                    w.file = None;
                    let entry_id = w.entry;
                    w.event(PlayerEvent::EndFile {
                        entry_id,
                        reason: EndFileReason::Error,
                        error_code: -13,
                    });
                }
                18 => {
                    log.push(format!("{step} rebound"));
                    w.input(Input::ProxyRebound);
                }
                _ => {
                    let pick = rng.next(3);
                    log.push(format!("{step} step {pick}"));
                    w.step(pick);
                }
            }
        }
        // Every saved position belongs to a file that exists and is in range.
        if let Some(bad) = w.saves.iter().find(|s| {
            let length = 600_000 + s.file_id;
            s.position_ms > length
                || s.duration_ms.is_some_and(|d| d != length)
                || (s.completed && s.position_ms != length)
        }) {
            return Err(format!("sample does not belong to its file: {bad:?}"));
        }
        if !w.double_release.is_empty() {
            return Err(format!("released twice: {:?}", w.double_release));
        }
    }
    // Let everything finish with the timer off.
    let _ = w.cmd(Command::SetSleepTimer(SleepTimer::Off));
    log.push("-- drain".into());
    w.pump();
    for _ in 0..8 {
        w.advance(1_000);
    }
    let state = w.state();
    if (w.volume - user_volume).abs() > 0.01 {
        return Err(format!(
            "player volume {} but user volume {user_volume}",
            w.volume
        ));
    }
    if matches!(
        state.status,
        PlaybackStatus::Opening | PlaybackStatus::Loading
    ) || state.seeking
    {
        return Err(format!(
            "stuck: {:?} seeking={}",
            state.status, state.seeking
        ));
    }
    // A state that shows a seekable bar must accept a seek.
    if state.seekable && state.status != PlaybackStatus::Error {
        let result = w.cmd(Command::SeekTo {
            position_ms: 1_000,
            mode: SeekMode::Exact,
        });
        if result.is_err() {
            return Err(format!("seekable {:?} but seek: {result:?}", state.status));
        }
        w.pump();
    }
    let _ = w.cmd(Command::Close);
    w.pump();
    for media in w.media.keys() {
        if !w.released.contains(&Resource::Media(MediaId(*media))) {
            return Err(format!("media {media} never released"));
        }
    }
    Ok(())
}

#[test]
fn random_histories() {
    let mut failures: BTreeMap<String, (u64, usize, Vec<String>)> = BTreeMap::new();
    let runs: u64 = std::env::var("VELOX_CHECK_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);
    for seed in 0..runs {
        let mut log = Vec::new();
        if let Err(error) = history(seed, &mut log) {
            let kind: String = error.chars().filter(|c| !c.is_ascii_digit()).collect();
            let entry = failures
                .entry(kind)
                .or_insert((seed, log.len(), vec![error.clone()]));
            if log.len() <= entry.1 {
                *entry = (seed, log.len(), {
                    let mut tail = log.clone();
                    tail.push(error);
                    tail
                });
            }
        }
    }
    for (kind, (seed, _, log)) in &failures {
        println!("== {kind} (seed {seed})");
        for line in log {
            println!("   {line}");
        }
    }
    assert!(failures.is_empty(), "{:?}", failures.keys());
}

/// A download that is running when the file reloads is added exactly once;
/// one that finishes after another file was opened is not added at all.
#[test]
fn download_across_reload_and_file_change() {
    for change_file in [false, true] {
        let mut w = World::new();
        w.proxied = true;
        w.companions = Some(CompanionKind::Remote);
        w.open(1, false);
        w.hold_subtitle_jobs = true;
        w.cmd(Command::DownloadCompanion {
            request: RequestId(1),
            path: "movie.en.srt".into(),
        })
        .unwrap();
        w.pump();
        w.sent.clear();
        if change_file {
            w.open(2, false);
        } else {
            w.input(Input::ProxyRebound);
            w.input(Input::ProxyRebound);
            w.pump();
        }
        w.release_held();
        let added = w
            .sent
            .iter()
            .filter(|c| matches!(c, PlayerCommand::AddSubtitle { .. }))
            .count();
        assert_eq!(
            added,
            usize::from(!change_file),
            "change_file={change_file}"
        );
    }
}
