//! How player events, properties, and controls turn into state. Each test
//! drives the core by hand so it can choose the exact order of replies and
//! events.

use super::super::props::Prop;
use super::super::*;
use super::world::item;
use crate::session::StartAt;
use std::collections::VecDeque;
use velox_player::{
    EndFileReason, PlaybackStatus, PlayerConfig, PlayerErrorKind, PlayerEvent, PlayerPlatform,
    SeekMode,
};

struct Rig {
    core: SessionCore<u32>,
    url: &'static str,
    now: u64,
    /// Player commands not answered yet.
    pending: VecDeque<(CommandId, PlayerCommand)>,
    jobs: VecDeque<(JobId, Work<u32>)>,
    /// Every player command so far.
    sent: Vec<PlayerCommand>,
    entry: i64,
    published: usize,
    positions: Vec<u64>,
    /// What the player answers to a query.
    position: u64,
    duration: Option<u64>,
    eof: bool,
    seekable: bool,
    /// Size of the file and the byte position reached.
    bytes: Option<(u64, u64)>,
    /// Its length on disk when it is measured at the end.
    bytes_now: Option<u64>,
    /// Positions handed to the store, with whether they count as watched.
    saved: Vec<(u64, bool)>,
}

impl Rig {
    fn new() -> Self {
        Self::on(PlayerPlatform::Linux)
    }

    fn on(platform: PlayerPlatform) -> Self {
        let config = PlayerConfig::for_platform(platform);
        Self {
            core: SessionCore::new(config, CoreOptions::default()),
            url: "file:///a.mp4",
            now: 1,
            pending: VecDeque::new(),
            jobs: VecDeque::new(),
            sent: Vec::new(),
            entry: 0,
            published: 0,
            positions: Vec::new(),
            position: 0,
            duration: Some(100_000),
            eof: false,
            bytes_now: None,
            seekable: true,
            bytes: None,
            saved: Vec::new(),
        }
    }

    fn carry_out(&mut self, effects: Vec<Effect<u32>>) {
        for effect in effects {
            match effect {
                Effect::Player { id, command } => {
                    self.sent.push(command.clone());
                    self.pending.push_back((id, command));
                }
                Effect::Start { job, work } => self.jobs.push_back((job, work)),
                Effect::Publish(_) => self.published += 1,
                Effect::PublishPosition { position_ms, .. } => self.positions.push(position_ms),
                Effect::Save { sample, .. } => {
                    self.saved.push((sample.position_ms, sample.completed));
                }
                _ => {}
            }
        }
    }

    fn feed(&mut self, input: Input<u32>) {
        let effects = self.core.handle(self.now, input);
        self.carry_out(effects);
    }

    fn must(&mut self, command: Command<u32>) {
        let effects = self.core.command(self.now, command).expect("accepted");
        self.carry_out(effects);
    }

    fn event(&mut self, event: PlayerEvent) {
        self.feed(Input::Player(PlayerSignal::Event(event)));
    }

    fn prop(&mut self, prop: Prop) {
        self.feed(Input::Player(PlayerSignal::Prop(prop)));
    }

    fn end_file(&mut self, entry: i64, reason: EndFileReason, error_code: i64) {
        self.event(PlayerEvent::EndFile {
            entry_id: entry,
            reason,
            error_code,
        });
    }

    fn query_reply(&self) -> Vec<Prop> {
        vec![
            Prop::FileSize(self.bytes.map(|(size, _)| size)),
            Prop::StreamPos(self.bytes.map(|(_, reached)| reached)),
            Prop::Duration(self.duration),
            Prop::Position(Some(self.position)),
            Prop::EofReached(self.eof),
            Prop::Seeking(false),
            Prop::Seekable(self.seekable),
        ]
    }

    fn finish_job(&mut self) {
        let (job, work) = self.jobs.pop_front().expect("a job");
        let result = match work {
            Work::Resolve { .. } => JobResult::Resolved(Resolved {
                file_id: None,
                media: MediaId(job.0),
                filename: "a.mp4".into(),
                companions: CompanionKind::None,
            }),
            Work::Prepare { .. } => JobResult::Prepared(Prepared {
                url: self.url.into(),
                route: Route::Direct,
                resume: None,
                bars: None,
                recalled: None,
            }),
            Work::MeasureFile { .. } => JobResult::Measured(self.bytes_now),
            _ => JobResult::Cancelled,
        };
        self.feed(Input::JobDone { job, result });
    }

    fn answer(&mut self) {
        let (id, command) = self.pending.pop_front().expect("a command");
        let fence = match command {
            PlayerCommand::Fence(value) => Some(value),
            _ => None,
        };
        let result = Ok(match command {
            PlayerCommand::Load(_) => {
                self.entry += 1;
                PlayerReply::Entry(self.entry)
            }
            PlayerCommand::Query(_) => PlayerReply::Props(self.query_reply()),
            _ => PlayerReply::Done,
        });
        self.feed(Input::PlayerReply { id, result });
        if let Some(value) = fence {
            self.feed(Input::Player(PlayerSignal::Fence(value)));
        }
    }

    fn refuse(&mut self) {
        let (id, _) = self.pending.pop_front().expect("a command");
        self.feed(Input::PlayerReply {
            id,
            result: Err("refused".into()),
        });
    }

    fn settle(&mut self) {
        loop {
            if !self.pending.is_empty() {
                self.answer();
            } else if !self.jobs.is_empty() {
                self.finish_job();
            } else {
                return;
            }
        }
    }

    /// Runs an open up to the point where the load has not been answered.
    fn open_until_load(&mut self, start_at: StartAt, paused: bool) {
        let item = item("a", 1);
        self.must(Command::Open(OpenSpec {
            source: item.source,
            target: OpenTarget::LocalPath("/tmp/a.mp4".into()),
            title: None,
            file_id: None,
            start_at,
            paused,
        }));
        loop {
            match self.pending.front() {
                Some((_, PlayerCommand::Load(_))) => return,
                Some(_) => self.answer(),
                None => self.finish_job(),
            }
        }
    }

    fn start_file(&mut self) {
        self.settle();
        let entry = self.entry;
        self.event(PlayerEvent::StartFile { entry_id: entry });
        self.event(PlayerEvent::FileLoaded);
        self.event(PlayerEvent::PlaybackRestart);
        self.settle();
    }

    fn open(&mut self) {
        self.open_until_load(StartAt::Beginning, false);
        self.start_file();
    }

    fn status(&self) -> PlaybackStatus {
        self.core.state().status
    }

    fn at(&self) -> u64 {
        self.core.state().position_ms
    }

    fn play_to(&mut self, position: u64) {
        self.now += 1_000;
        self.position = position;
        self.prop(Prop::Position(Some(position)));
        self.settle();
    }

    fn reach_eof(&mut self, position: u64) {
        self.position = position;
        self.eof = true;
        self.prop(Prop::EofReached(true));
        self.settle();
    }

    /// The bridge calls of every command sent since `from`.
    fn calls_since(&self, from: usize) -> Vec<bridge::BridgeCall> {
        self.sent[from..]
            .iter()
            .flat_map(PlayerCommand::bridge_calls)
            .collect()
    }
}

#[test]
fn events_of_a_replaced_entry_are_ignored() {
    let mut rig = Rig::new();
    rig.open();
    rig.open_until_load(StartAt::Beginning, false);
    rig.settle();
    // Unnumbered events before the new entry starts belong to the old one.
    rig.event(PlayerEvent::FileLoaded);
    rig.event(PlayerEvent::Seek);
    rig.end_file(1, EndFileReason::Error, -13);
    assert_eq!(rig.status(), PlaybackStatus::Loading);
    assert!(rig.core.state().error.is_none());
    rig.start_file();
    rig.end_file(1, EndFileReason::Eof, 0);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
}

#[test]
fn a_file_may_start_before_the_load_is_answered() {
    let mut rig = Rig::new();
    rig.open_until_load(StartAt::Beginning, false);
    rig.event(PlayerEvent::StartFile { entry_id: 1 });
    rig.answer();
    rig.event(PlayerEvent::FileLoaded);
    rig.settle();
    assert_eq!(rig.status(), PlaybackStatus::Playing);
}

#[test]
fn a_file_the_player_closes_by_itself_is_an_error() {
    for reason in [
        EndFileReason::Stop,
        EndFileReason::Quit,
        EndFileReason::Unknown,
    ] {
        let mut rig = Rig::new();
        rig.open();
        rig.end_file(1, reason, 0);
        assert_eq!(rig.status(), PlaybackStatus::Error, "{reason:?}");
        assert_eq!(
            rig.core.state().error.expect("an error").kind,
            PlayerErrorKind::Other
        );
    }
    let mut rig = Rig::new();
    rig.open();
    rig.end_file(1, EndFileReason::Redirect, 0);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
    assert!(rig.core.state().error.is_none());
}

#[test]
fn a_file_loaded_after_stop_is_ignored() {
    let mut rig = Rig::new();
    rig.open_until_load(StartAt::Beginning, false);
    rig.settle();
    rig.event(PlayerEvent::StartFile { entry_id: 1 });
    rig.must(Command::Stop);
    rig.event(PlayerEvent::FileLoaded);
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
    assert_eq!(rig.status(), PlaybackStatus::Idle);
}

#[test]
fn pause_belongs_to_the_user_and_does_not_carry_to_the_next_open() {
    let mut rig = Rig::new();
    rig.open();
    rig.must(Command::Pause);
    assert_eq!(rig.status(), PlaybackStatus::Paused);
    rig.settle();
    rig.must(Command::TogglePlayPause);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
    assert_eq!(
        rig.pending.back().unwrap().1,
        PlayerCommand::SetPaused(false)
    );
    rig.must(Command::Pause);
    rig.settle();
    rig.open();
    assert_eq!(rig.status(), PlaybackStatus::Playing);
}

#[test]
fn playing_at_the_end_starts_from_the_beginning() {
    let mut rig = Rig::new();
    rig.open();
    rig.reach_eof(100_000);
    assert_eq!(rig.status(), PlaybackStatus::Ended);
    rig.must(Command::Play);
    assert!(
        rig.sent.contains(&PlayerCommand::Seek {
            target: SeekTarget::Absolute(0),
            mode: SeekMode::Fast,
        }) || rig.sent.contains(&PlayerCommand::Seek {
            target: SeekTarget::Absolute(0),
            mode: SeekMode::Exact,
        })
    );
    assert_eq!((rig.status(), rig.at()), (PlaybackStatus::Playing, 0));
}

fn seek_to(position_ms: u64) -> Command<u32> {
    Command::SeekTo {
        position_ms,
        mode: SeekMode::Exact,
    }
}

#[test]
fn a_seek_shows_its_target_until_playback_restarts() {
    let mut rig = Rig::new();
    rig.open();
    rig.must(seek_to(40_000));
    rig.settle();
    rig.prop(Prop::Position(Some(2_000)));
    assert_eq!(rig.at(), 40_000);
    rig.event(PlayerEvent::Seek);
    assert!(rig.core.state().seeking);
    // A second seek; the restart of the first must not end it.
    rig.must(seek_to(70_000));
    rig.settle();
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
    assert_eq!(rig.at(), 70_000);
    rig.event(PlayerEvent::Seek);
    rig.position = 70_100;
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
    assert_eq!(rig.at(), 70_100);
}

#[test]
fn a_seek_the_player_never_mentions_is_checked_and_dropped() {
    let mut rig = Rig::new();
    rig.open();
    rig.must(seek_to(40_000));
    rig.settle();
    rig.position = 3_000;
    rig.now += 1_000;
    rig.feed(Input::Timer);
    rig.settle();
    assert_eq!(rig.at(), 3_000);
}

#[test]
fn the_requested_title_stays_until_the_player_answers() {
    let mut rig = Rig::new();
    let item = item("a", 1);
    rig.must(Command::Open(OpenSpec {
        source: item.source,
        target: OpenTarget::LocalPath("/tmp/a.mp4".into()),
        title: Some("Requested".into()),
        file_id: None,
        start_at: StartAt::Beginning,
        paused: false,
    }));
    while !matches!(rig.pending.front(), Some((_, PlayerCommand::Load(_)))) {
        match rig.pending.is_empty() {
            true => rig.finish_job(),
            false => rig.answer(),
        }
    }
    rig.settle();
    let entry = rig.entry;
    rig.event(PlayerEvent::StartFile { entry_id: entry });
    rig.event(PlayerEvent::FileLoaded);
    assert_eq!(rig.status(), PlaybackStatus::Playing);
    assert_eq!(rig.core.state().title.as_deref(), Some("Requested"));
}

/// A file that is paused when it reaches its end gets no notification.
#[test]
fn an_end_the_player_never_announces_is_asked_for() {
    let mut rig = Rig::new();
    rig.position = 100_000;
    rig.open_until_load(StartAt::Position(100_000), true);
    rig.start_file();
    assert_eq!(rig.status(), PlaybackStatus::Paused);
    rig.eof = true;
    rig.now += 200;
    rig.feed(Input::Timer);
    rig.settle();
    assert_eq!(rig.status(), PlaybackStatus::Ended);
}

#[test]
fn the_end_is_asked_for_only_a_few_times() {
    let mut rig = Rig::new();
    rig.open();
    rig.must(Command::Pause);
    rig.must(seek_to(99_500));
    rig.settle();
    rig.position = 99_500;
    rig.event(PlayerEvent::Seek);
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
    let sent = rig.sent.len();
    for _ in 0..20 {
        rig.now += 200;
        rig.feed(Input::Timer);
        rig.settle();
    }
    assert_eq!(rig.sent.len() - sent, 5);
    assert_eq!(rig.status(), PlaybackStatus::Paused);
}

#[test]
fn a_refused_seek_at_the_end_keeps_the_end() {
    let mut rig = Rig::new();
    rig.open();
    rig.reach_eof(100_000);
    rig.must(seek_to(10_000));
    rig.refuse();
    rig.settle();
    assert_eq!(rig.status(), PlaybackStatus::Ended);
}

#[test]
fn a_stream_that_cannot_seek_rejects_seeking() {
    let mut rig = Rig::new();
    rig.seekable = false;
    rig.open();
    assert!(matches!(
        rig.core.command(rig.now, seek_to(10_000)),
        Err(CommandError::InvalidState(_))
    ));
}

fn seeks_sent(rig: &Rig) -> Vec<SeekTarget> {
    rig.sent
        .iter()
        .filter_map(|command| match command {
            PlayerCommand::Seek { target, .. } => Some(*target),
            _ => None,
        })
        .collect()
}

fn seek_by(delta_ms: i64) -> Command<u32> {
    Command::SeekBy {
        delta_ms,
        mode: SeekMode::Exact,
    }
}

/// Loads the file up to the point where the player has not yet said whether it
/// can seek.
fn open_until_properties(rig: &mut Rig) {
    rig.open_until_load(StartAt::Beginning, false);
    rig.answer();
    let entry = rig.entry;
    rig.event(PlayerEvent::StartFile { entry_id: entry });
    rig.event(PlayerEvent::FileLoaded);
}

fn restart(rig: &mut Rig) {
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
}

#[test]
fn a_seek_while_loading_waits_for_the_file() {
    let mut rig = Rig::new();
    rig.open_until_load(StartAt::Beginning, false);
    rig.must(seek_to(10_000));
    assert_eq!(seeks_sent(&rig), []);
    rig.position = 10_000;
    rig.start_file();
    assert_eq!(seeks_sent(&rig), [SeekTarget::Absolute(10_000)]);
}

#[test]
fn seeks_before_the_properties_are_read_add_up() {
    let mut rig = Rig::new();
    open_until_properties(&mut rig);
    rig.must(seek_to(10_000));
    rig.must(seek_by(5_000));
    assert_eq!(seeks_sent(&rig), []);
    restart(&mut rig);
    assert_eq!(seeks_sent(&rig), [SeekTarget::Absolute(15_000)]);
}

#[test]
fn a_held_seek_is_dropped_when_the_file_cannot_seek() {
    let mut rig = Rig::new();
    rig.seekable = false;
    open_until_properties(&mut rig);
    rig.must(seek_to(10_000));
    restart(&mut rig);
    assert_eq!(seeks_sent(&rig), []);
    assert!(matches!(
        rig.core.command(rig.now, seek_to(10_000)),
        Err(CommandError::InvalidState(_))
    ));
}

#[test]
fn a_later_seek_takes_over_from_the_held_one() {
    let mut rig = Rig::new();
    open_until_properties(&mut rig);
    rig.must(seek_to(10_000));
    rig.prop(Prop::Seekable(true));
    rig.must(seek_to(20_000));
    restart(&mut rig);
    assert_eq!(seeks_sent(&rig), [SeekTarget::Absolute(20_000)]);
}

#[test]
fn a_refused_held_seek_leaves_the_real_position() {
    let mut rig = Rig::new();
    open_until_properties(&mut rig);
    rig.must(seek_to(10_000));
    rig.position = 100;
    // The restart comes before the properties have been read.
    rig.event(PlayerEvent::PlaybackRestart);
    while !matches!(rig.pending.front(), Some((_, PlayerCommand::Seek { .. }))) {
        rig.answer();
    }
    rig.refuse();
    rig.settle();
    assert_eq!(rig.at(), 100);
}

#[test]
fn a_seek_refused_after_the_restart_shows_where_the_player_is() {
    let mut rig = Rig::new();
    open_until_properties(&mut rig);
    rig.prop(Prop::Seekable(true));
    rig.must(seek_to(10_000));
    rig.position = 100;
    rig.event(PlayerEvent::PlaybackRestart);
    while !matches!(rig.pending.front(), Some((_, PlayerCommand::Seek { .. }))) {
        rig.answer();
    }
    rig.refuse();
    // No time passes: the restart has been seen, so there is nothing to wait for.
    rig.settle();
    assert_eq!(rig.at(), 100);
}

#[test]
fn tracks_still_update_after_the_proxy_moves_at_the_end() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(20_000);
    rig.reach_eof(100_000);
    assert_eq!(rig.status(), PlaybackStatus::Ended);
    // Served through the local proxy, which now has another address.
    if let Some(attempt) = rig.core.attempt.as_mut() {
        attempt.content.registration = Some(crate::core::types::RegistrationId(1));
    }
    rig.feed(Input::ProxyRebound);
    let mut track = super::player::track(7, velox_player::TrackType::Subtitle, "und");
    track.is_selected = true;
    // The file is still in the player, so its tracks are still its tracks.
    rig.prop(Prop::Tracks(vec![track]));
    assert_eq!(rig.core.state().active_subtitle_track_id, Some(7));
}

const MIB: u64 = 1 << 20;

/// Plays a local file whose end comes with the player `reached` bytes into it.
fn status_at_end(position: u64, size: u64, reached: u64) -> PlaybackStatus {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(20_000);
    rig.bytes = Some((size, reached));
    rig.reach_eof(position);
    rig.status()
}

/// The player keeps reporting the length the file had when it was opened.
#[test]
fn a_local_file_whose_length_changed_is_compared_with_the_longer_one() {
    for (now, expected) in [
        (10 * MIB, PlaybackStatus::Ended),
        (2 * MIB, PlaybackStatus::Error),
        (40 * MIB, PlaybackStatus::Error),
    ] {
        let mut rig = Rig::new();
        rig.open();
        rig.play_to(20_000);
        rig.bytes = Some((10 * MIB, 10 * MIB));
        rig.bytes_now = Some(now);
        rig.reach_eof(100_000);
        assert_eq!(rig.status(), expected, "{now} bytes now");
    }
}

#[test]
fn a_local_file_that_stops_before_its_last_bytes_was_cut_short() {
    assert_eq!(
        status_at_end(40_000, 1_000 * MIB, 400 * MIB),
        PlaybackStatus::Error
    );
    // Even when the time looks finished.
    assert_eq!(
        status_at_end(100_000, 1_000 * MIB, 949 * MIB),
        PlaybackStatus::Error
    );
}

#[test]
fn a_local_file_read_to_its_end_has_ended_whatever_its_header_claims() {
    assert_eq!(
        status_at_end(40_000, 1_000 * MIB, 950 * MIB),
        PlaybackStatus::Ended
    );
    // Small files may stop a whole mebibyte early.
    assert_eq!(
        status_at_end(40_000, 4 * MIB, 3 * MIB),
        PlaybackStatus::Ended
    );
}

#[test]
fn a_local_file_of_unknown_size_is_judged_by_its_duration() {
    let mut rig = Rig::new();
    rig.open();
    rig.reach_eof(40_000);
    assert_eq!(rig.status(), PlaybackStatus::Error);
    assert_eq!(rig.at(), 40_000);
}

#[test]
fn a_late_report_from_before_a_seek_does_not_undo_it() {
    let mut rig = Rig::new();
    rig.open();
    rig.must(seek_to(30_000));
    rig.answer();
    rig.event(PlayerEvent::Seek);
    // Asks the player where it is; the answer has not arrived yet.
    rig.event(PlayerEvent::PlaybackRestart);
    rig.prop(Prop::Position(Some(10_000)));
    rig.position = 30_000;
    rig.settle();
    assert_eq!(rig.at(), 30_000);
}

#[test]
fn invalid_values_are_rejected_and_change_nothing() {
    let mut rig = Rig::new();
    rig.open();
    let before = (rig.core.state(), rig.sent.len());
    for command in [
        Command::SetSpeed(f64::NAN),
        Command::SetVolume(f64::INFINITY),
        Command::SeekToChapter(9),
    ] {
        let result = rig.core.command(rig.now, command.clone());
        assert!(result.is_err(), "{command:?}");
    }
    assert_eq!((rig.core.state(), rig.sent.len()), before);
}

#[test]
fn a_local_file_that_ends_far_from_its_duration_has_ended() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(10_000);
    rig.bytes = Some((1_000 * MIB, 1_000 * MIB));
    rig.reach_eof(10_000);
    assert_eq!(rig.core.state().status, PlaybackStatus::Ended);
}

#[test]
fn an_end_far_from_the_duration_is_an_interruption() {
    let mut rig = Rig::new();
    rig.url = "http://host/a.mp4";
    rig.open();
    rig.play_to(10_000);
    rig.reach_eof(10_000);
    let state = rig.core.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(
        state.error.expect("an error").kind,
        PlayerErrorKind::Interrupted
    );
    assert_eq!(
        (state.position_ms, state.duration_ms),
        (10_000, Some(100_000))
    );
    // The player clears its values when it closes the file.
    rig.end_file(1, EndFileReason::Stop, 0);
    rig.prop(Prop::Position(None));
    rig.prop(Prop::Duration(None));
    let state = rig.core.state();
    assert_eq!(
        (state.position_ms, state.duration_ms),
        (10_000, Some(100_000))
    );
}

#[test]
fn a_player_error_keeps_the_position_and_the_code() {
    for (code, kind) in [
        (-13, PlayerErrorKind::SourceUnavailable),
        (-17, PlayerErrorKind::UnsupportedFormat),
        (-14, PlayerErrorKind::AudioOutput),
        (-15, PlayerErrorKind::VideoOutput),
        (-2, PlayerErrorKind::Other),
    ] {
        let mut rig = Rig::new();
        rig.open();
        rig.play_to(20_000);
        rig.end_file(1, EndFileReason::Error, code);
        let state = rig.core.state();
        assert_eq!(state.status, PlaybackStatus::Error);
        assert_eq!(state.position_ms, 20_000);
        let error = state.error.expect("an error");
        assert_eq!((error.kind, error.code), (kind, code));
        assert!(!error.message.is_empty());
    }
}

#[test]
fn a_load_carries_the_requested_start_and_pause() {
    let mut rig = Rig::new();
    rig.open();
    rig.prop(Prop::CacheEnd(Some(30_000)));
    let tracks = velox_player::parse_track_list(r#"[{"id":1,"type":"audio"}]"#).expect("tracks");
    rig.prop(Prop::Tracks(tracks));
    rig.open_until_load(StartAt::Position(5_000), true);
    let state = rig.core.state();
    assert_eq!((state.position_ms, state.buffered_ms), (5_000, None));
    // Nothing reported about the previous file shows for this one.
    assert_eq!(state.duration_ms, None);
    assert!(state.tracks.is_empty());
    let Some((_, PlayerCommand::Load(params))) = rig.pending.front() else {
        panic!("a load");
    };
    assert_eq!((params.start_ms, params.paused), (Some(5_000), true));
    let from = rig.sent.len() - 1;
    let loaded = rig
        .calls_since(from)
        .into_iter()
        .find_map(|call| match call {
            bridge::BridgeCall::Load(args) => Some(args.join(" ")),
            _ => None,
        });
    let args = loaded.expect("a load call");
    assert!(args.contains("start=5.000"), "{args}");
    assert!(args.contains("pause=yes"), "{args}");
}

#[test]
fn controls_become_the_expected_player_calls() {
    use bridge::BridgeCall::{Command as Run, SetBool, SetDouble, SetString};
    let run = |args: &[&str]| Run(args.iter().map(ToString::to_string).collect());
    let set = |name: &str, value: &str| SetString(name.into(), value.into());
    let mut rig = Rig::new();
    rig.open();
    let tracks = velox_player::parse_track_list(
        r#"[{"id":2,"type":"audio"},{"id":3,"type":"sub"},{"id":4,"type":"sub"}]"#,
    )
    .expect("tracks");
    rig.prop(Prop::Tracks(tracks));
    rig.settle();
    let cases = [
        (Command::SetSpeed(1.5), SetDouble("speed", 1.5)),
        (Command::SetVolume(40.0), SetDouble("volume", 40.0)),
        (Command::SetMuted(true), SetBool("mute", true)),
        (Command::SelectAudio(2), set("aid", "2")),
        (Command::SelectSubtitle(Some(3)), set("sid", "3")),
        (Command::SelectSubtitle(None), set("sid", "no")),
        (
            Command::SelectSecondarySubtitle(Some(4)),
            set("secondary-sid", "4"),
        ),
        (Command::SetAudioDelay(250), SetDouble("audio-delay", 0.25)),
        (
            Command::SetSubtitleDelay(-500),
            SetDouble("sub-delay", -0.5),
        ),
        (Command::SetVideoEnabled(false), set("vid", "no")),
        (seek_to(12_500), run(&["seek", "12.500", "absolute+exact"])),
        (
            Command::SeekBy {
                delta_ms: -5_000,
                mode: SeekMode::Fast,
            },
            run(&["seek", "-5.000", "relative+keyframes"]),
        ),
    ];
    for (command, expected) in cases {
        let from = rig.sent.len();
        rig.must(command.clone());
        rig.settle();
        assert!(
            rig.calls_since(from).contains(&expected),
            "{command:?}: {:?}",
            rig.calls_since(from)
        );
    }
}

#[test]
fn a_config_update_sends_only_what_changed() {
    let mut rig = Rig::new();
    let mut config = PlayerConfig::for_platform(PlayerPlatform::Linux);
    let from = rig.sent.len();
    rig.must(Command::UpdateConfig(Box::new(config.clone())));
    rig.settle();
    assert_eq!(rig.sent.len(), from);
    config.subtitle.font_family = "Custom Font".into();
    rig.must(Command::UpdateConfig(Box::new(config)));
    assert_eq!(
        rig.sent[from..],
        [PlayerCommand::SetOption {
            name: "sub-font".into(),
            value: "Custom Font".into(),
        }]
    );
}

#[test]
fn position_reports_are_throttled_and_do_not_republish_the_state() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(1_000);
    let published = rig.published;
    rig.positions.clear();
    for step in 1..=10 {
        rig.now += 100;
        rig.prop(Prop::Position(Some(1_000 + step * 100)));
    }
    assert_eq!(rig.published, published);
    assert_eq!(rig.positions, [1_300, 1_600, 1_900]);
    // Pausing reports where playback stopped without waiting for the throttle.
    rig.positions.clear();
    rig.must(Command::Pause);
    assert_eq!(rig.positions, [2_000]);
}

/// Seeks, with the player answering the restart before it has noticed whether
/// there is anything to read at the target.
fn seek_and_restart(rig: &mut Rig, target: u64) {
    rig.must(seek_to(target));
    rig.settle();
    rig.event(PlayerEvent::Seek);
    rig.position = target;
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
}

/// A source served over the network, playing at ten seconds.
fn streaming_at_ten_seconds() -> Rig {
    let mut rig = Rig::new();
    rig.url = "http://host/a.mp4";
    rig.open();
    if let Some(attempt) = rig.core.attempt.as_mut() {
        attempt.origin.file_id = Some(7);
    }
    rig.play_to(10_000);
    rig.saved.clear();
    rig
}

#[test]
fn a_seek_into_a_broken_source_is_not_taken_before_the_end_is_known() {
    for paused in [false, true] {
        let mut rig = streaming_at_ten_seconds();
        if paused {
            rig.must(Command::Pause);
            rig.settle();
            rig.saved.clear();
        }
        seek_and_restart(&mut rig, 40_000);
        assert_eq!(rig.saved, [], "paused: {paused}");
        rig.now += 100;
        rig.reach_eof(40_000);
        assert_eq!(rig.status(), PlaybackStatus::Error);
        assert_eq!(rig.at(), 10_000, "paused: {paused}");
        assert_eq!(rig.saved, [(10_000, false)], "paused: {paused}");
    }
}

#[test]
fn a_second_seek_before_the_first_is_confirmed_keeps_the_last_seen_position() {
    let mut rig = streaming_at_ten_seconds();
    seek_and_restart(&mut rig, 40_000);
    seek_and_restart(&mut rig, 60_000);
    rig.reach_eof(60_000);
    assert_eq!(rig.status(), PlaybackStatus::Error);
    assert_eq!(rig.at(), 10_000);
}

#[test]
fn a_seek_is_saved_once_playback_moves_on_from_it() {
    let mut rig = streaming_at_ten_seconds();
    seek_and_restart(&mut rig, 40_000);
    rig.position = 40_099;
    rig.prop(Prop::Position(Some(40_099)));
    assert_eq!(rig.saved, []);
    rig.prop(Prop::Position(Some(40_100)));
    assert_eq!(rig.saved, [(40_100, false)]);
}

#[test]
fn a_seek_while_paused_is_saved_when_no_end_shows_up() {
    let mut rig = streaming_at_ten_seconds();
    rig.must(Command::Pause);
    rig.settle();
    rig.saved.clear();
    seek_and_restart(&mut rig, 40_000);
    rig.now += 499;
    rig.feed(Input::Timer);
    assert_eq!(rig.saved, []);
    rig.now += 1;
    rig.feed(Input::Timer);
    assert_eq!(rig.saved, [(40_000, false)]);
    // Confirmed: an end this far from the position is now a new interruption.
    rig.reach_eof(40_000);
    assert_eq!(rig.at(), 40_000);
}

fn queue_item(key: &str, file_id: u64, manual: bool) -> CoreItem<u32> {
    let plays_on_its_own = match manual {
        true => crate::PlaysOnItsOwn::Never,
        false => crate::PlaysOnItsOwn::Always,
    };
    CoreItem {
        key: key.into(),
        title: key.into(),
        file_id: Some(file_id),
        plays_on_its_own,
        source: 0,
    }
}

/// Two parts of one film, then a video that goes with it.
fn parts_and_an_extra() -> Vec<CoreItem<u32>> {
    vec![
        queue_item("part1", 1, false),
        queue_item("part2", 2, false),
        queue_item("extra", 3, true),
    ]
}

fn open_list(rig: &mut Rig, items: Vec<CoreItem<u32>>, start: usize) {
    rig.must(Command::OpenQueue {
        items,
        start: start.into(),
        start_at: StartAt::Beginning,
        paused: false,
    });
    load_current(rig);
}

/// Answers the load that is under way and reports the file as playing.
fn load_current(rig: &mut Rig) {
    rig.start_file();
    rig.settle();
}

/// Plays the current file to its end and lets whatever follows open.
fn finish(rig: &mut Rig) {
    rig.play_to(99_000);
    rig.now += 2_000;
    let before = rig.sent.len();
    rig.reach_eof(100_000);
    rig.eof = false;
    let loaded = rig.sent[before..]
        .iter()
        .any(|command| matches!(command, PlayerCommand::Load(_)));
    if loaded {
        load_current(rig);
    }
}

fn queue(rig: &Rig) -> velox_player::QueueState {
    rig.core.state().queue.expect("a queue")
}

#[test]
fn an_item_listed_as_manual_is_never_started_by_itself() {
    let mut rig = Rig::new();
    open_list(&mut rig, parts_and_an_extra(), 0);
    finish(&mut rig);
    assert_eq!(queue(&rig).current_key.as_deref(), Some("part2"));
    assert_eq!(queue(&rig).next_key.as_deref(), Some("extra"));
    finish(&mut rig);
    let state = queue(&rig);
    assert_eq!(state.current_key.as_deref(), Some("part2"));
    assert!(state.finished && state.has_next);
    assert_eq!(rig.status(), PlaybackStatus::Ended);
    // Changing a setting does not undo that the list is over.
    rig.must(Command::SetAfterPlayback(velox_player::AfterPlayback::Next));
    assert!(queue(&rig).finished);
    // The user can still start it.
    rig.must(Command::Next);
    assert_eq!(queue(&rig).current_key.as_deref(), Some("extra"));
}

const STEP_BACK: Command<u32> = Command::Adjust(AdjustCommand::StepFrame { backward: true });

/// The player is at the end and says so.
fn at_the_end(rig: &mut Rig) {
    rig.position = 100_000;
    rig.eof = true;
    rig.prop(Prop::EofReached(true));
}

/// The step has been carried out, away from the end.
fn stepped_back(rig: &mut Rig) {
    rig.position = 98_000;
    rig.eof = false;
    rig.event(PlayerEvent::PlaybackRestart);
    rig.settle();
}

#[test]
fn an_end_reported_before_a_step_took_effect_does_not_end_the_file() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(99_000);
    // The player is asked where it is; the step is sent before it answers.
    at_the_end(&mut rig);
    rig.must(STEP_BACK);
    // That answer was made before the step was carried out.
    rig.answer();
    stepped_back(&mut rig);
    assert_eq!(rig.status(), PlaybackStatus::Paused);
}

#[test]
fn a_step_that_does_not_move_still_lets_the_end_be_found() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(99_000);
    at_the_end(&mut rig);
    rig.must(STEP_BACK);
    rig.settle();
    assert_eq!(rig.status(), PlaybackStatus::Ended);
}

#[test]
fn a_step_back_calls_off_an_end_being_confirmed() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(99_000);
    at_the_end(&mut rig);
    rig.answer();
    assert!(!rig.jobs.is_empty(), "the end is being confirmed");
    rig.must(STEP_BACK);
    rig.settle();
    stepped_back(&mut rig);
    assert_eq!(rig.status(), PlaybackStatus::Paused);
}

#[test]
fn a_step_that_stays_at_the_end_still_ends_the_file() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(99_000);
    rig.must(STEP_BACK);
    at_the_end(&mut rig);
    rig.settle();
    assert_eq!(rig.status(), PlaybackStatus::Ended);
}

#[test]
fn another_film_in_the_list_waits_for_repeat_all() {
    let mut films = vec![
        queue_item("film", 1, false),
        queue_item("other", 2, false),
        queue_item("extra", 3, true),
    ];
    films[1].plays_on_its_own = crate::PlaysOnItsOwn::WhenRepeatingOrShuffling;

    let mut rig = Rig::new();
    open_list(&mut rig, films.clone(), 0);
    finish(&mut rig);
    let state = queue(&rig);
    assert_eq!(state.current_key.as_deref(), Some("film"));
    assert!(state.finished && state.has_next);

    let mut rig = Rig::new();
    open_list(&mut rig, films, 0);
    rig.must(Command::SetQueueMode(velox_player::QueueMode::RepeatAll));
    for expected in ["other", "film", "other"] {
        finish(&mut rig);
        assert_eq!(queue(&rig).current_key.as_deref(), Some(expected));
    }
}

#[test]
fn repeating_all_wraps_past_manual_items() {
    let mut rig = Rig::new();
    open_list(&mut rig, parts_and_an_extra(), 0);
    rig.must(Command::SetQueueMode(velox_player::QueueMode::RepeatAll));
    for expected in ["part2", "part1", "part2"] {
        finish(&mut rig);
        assert_eq!(queue(&rig).current_key.as_deref(), Some(expected));
    }
}

#[test]
fn shuffle_never_picks_a_manual_item() {
    for seed in 1..20 {
        let mut rig = Rig::new();
        open_list(&mut rig, parts_and_an_extra(), 0);
        rig.must(Command::SetShuffleSeed(seed));
        rig.must(Command::SetQueueMode(velox_player::QueueMode::Shuffle));
        finish(&mut rig);
        assert_eq!(queue(&rig).current_key.as_deref(), Some("part2"));
    }
}

#[test]
fn a_single_automatic_item_repeats_past_the_manual_ones() {
    let mut rig = Rig::new();
    let items = vec![queue_item("film", 1, false), queue_item("extra", 2, true)];
    open_list(&mut rig, items, 0);
    rig.must(Command::SetQueueMode(velox_player::QueueMode::RepeatAll));
    finish(&mut rig);
    // Playing a file again waits for its last sounds to be out.
    rig.now += 300;
    rig.feed(Input::Timer);
    assert_eq!(queue(&rig).current_key.as_deref(), Some("film"));
    assert!(!queue(&rig).finished);
    assert!(rig
        .sent
        .iter()
        .any(|c| matches!(c, PlayerCommand::Seek { .. })));
}

#[test]
fn the_revision_follows_the_listed_items_only() {
    let mut rig = Rig::new();
    open_list(&mut rig, parts_and_an_extra(), 0);
    let opened = queue(&rig).revision;
    rig.must(Command::SetQueueMode(velox_player::QueueMode::RepeatAll));
    rig.must(Command::Next);
    assert_eq!(queue(&rig).revision, opened);
    rig.must(Command::MoveItem {
        key: "extra".into(),
        to: 0,
    });
    assert_eq!(queue(&rig).revision, opened + 1);
    rig.must(Command::RemoveItem("part1".into()));
    let state = queue(&rig);
    assert_eq!((state.revision, state.total), (opened + 2, 2));
}

#[test]
fn a_list_completed_late_is_dropped_after_another_open_or_a_stop() {
    let mut rig = Rig::new();
    open_list(&mut rig, vec![queue_item("part2", 2, false)], 0);
    let open_id = rig.core.open_id();
    let replace = |open_id| Command::ReplaceQueueFor {
        open_id,
        items: parts_and_an_extra(),
    };
    rig.must(replace(open_id - 1));
    assert_eq!(queue(&rig).total, 1);
    let loads = rig.sent.len();
    rig.must(replace(open_id));
    let state = queue(&rig);
    assert_eq!((state.index, state.total), (Some(1), 3));
    assert!(!rig.sent[loads..]
        .iter()
        .any(|c| matches!(c, PlayerCommand::Load(_) | PlayerCommand::Stop)));
    rig.must(Command::Stop);
    rig.must(replace(open_id));
    assert!(rig.core.state().queue.is_none());
}

#[test]
fn progress_goes_to_the_file_the_resolver_picked() {
    let mut rig = Rig::new();
    rig.must(Command::OpenQueue {
        items: vec![queue_item("a", 1, false)],
        start: 0.into(),
        start_at: StartAt::Beginning,
        paused: false,
    });
    let (job, _) = rig.jobs.pop_front().expect("the resolve job");
    rig.feed(Input::JobDone {
        job,
        result: JobResult::Resolved(Resolved {
            file_id: Some(9),
            media: MediaId(job.0),
            filename: "a.mp4".into(),
            companions: CompanionKind::None,
        }),
    });
    load_current(&mut rig);
    rig.play_to(20_000);
    rig.saved.clear();
    rig.must(Command::Background);
    assert_eq!(
        rig.core.attempt.as_ref().and_then(|a| a.origin.file_id),
        Some(9)
    );
    assert_eq!(rig.saved, [(20_000, false)]);
}

#[test]
fn a_retry_after_a_failed_open_saves_only_positions_the_player_reported() {
    let mut rig = Rig::new();
    rig.must(Command::OpenQueue {
        items: vec![queue_item("a", 1, false)],
        start: 0.into(),
        start_at: StartAt::Beginning,
        paused: false,
    });
    rig.must(Command::SeekTo {
        position_ms: 90_000,
        mode: SeekMode::Exact,
    });
    let (job, _) = rig.jobs.pop_front().expect("the resolve job");
    rig.feed(Input::JobDone {
        job,
        result: JobResult::Failed(crate::OpenErrorInfo {
            category: crate::OpenErrorCategory::Unreachable,
            message: "unreachable".into(),
        }),
    });
    rig.must(Command::Retry);
    // The file cannot seek, so the player ends up elsewhere.
    rig.position = 30_000;
    rig.seekable = false;
    let (job, _) = rig.jobs.pop_front().expect("the second resolve");
    rig.feed(Input::JobDone {
        job,
        result: JobResult::Resolved(Resolved {
            file_id: Some(9),
            media: MediaId(job.0),
            filename: "a.mp4".into(),
            companions: CompanionKind::None,
        }),
    });
    load_current(&mut rig);
    assert!(rig.sent.iter().any(
        |command| matches!(command, PlayerCommand::Load(load) if load.start_ms == Some(90_000))
    ));
    let entry = rig.entry;
    rig.end_file(entry, EndFileReason::Quit, 0);
    assert_eq!(rig.saved, [(30_000, false)]);
}

/// A reconnect loads the file again, which must not keep what a drag hid.
#[test]
fn a_load_after_a_failure_shows_hidden_subtitles_again() {
    let mut rig = Rig::new();
    rig.open();
    rig.play_to(20_000);
    rig.must(Command::SetSubtitlesHidden(true));
    let hidden = PlayerCommand::SetSubtitlesHidden(true);
    assert_eq!(rig.sent.last(), Some(&hidden));
    rig.end_file(1, EndFileReason::Error, -13);

    let from = rig.sent.len();
    rig.must(Command::Retry);
    while !rig.jobs.is_empty() {
        rig.finish_job();
    }
    let sent = &rig.sent[from..];
    let shown = sent
        .iter()
        .position(|c| *c == PlayerCommand::SetSubtitlesHidden(false))
        .expect("shown again");
    let load = sent
        .iter()
        .position(|c| matches!(c, PlayerCommand::Load(_)))
        .expect("loaded again");
    assert!(shown < load);
}

/// The values the player got for `name` since `from`.
fn options_since(rig: &Rig, from: usize, name: &str) -> Vec<String> {
    rig.sent[from..]
        .iter()
        .filter_map(|command| match command {
            PlayerCommand::SetOption { name: sent, value } if sent == name => Some(value.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_subtitle_font_follows_the_shown_track() {
    let mut rig = Rig::on(PlayerPlatform::Macos);
    rig.open();
    let show = |rig: &mut Rig, id, language: &str, codec: &str| {
        let mut track = super::player::track(id, velox_player::TrackType::Subtitle, language);
        track.is_selected = true;
        track.codec = Some(codec.into());
        rig.now += 1_000;
        let from = rig.sent.len();
        rig.prop(Prop::Tracks(vec![track]));
        rig.settle();
        options_since(rig, from, "sub-font")
    };
    assert_eq!(show(&mut rig, 1, "spa", "subrip"), ["Helvetica Neue"]);
    assert_eq!(show(&mut rig, 2, "chi", "subrip"), ["PingFang SC"]);
    assert_eq!(show(&mut rig, 3, "fre", "subrip"), ["Helvetica Neue"]);
    // No language and no preference: as it was before.
    assert_eq!(show(&mut rig, 4, "und", "subrip"), ["PingFang SC"]);

    // The factor is for plain text only: styled subtitles and pictures keep
    // their sizes.
    let mut scale = |id, codec: &str| {
        let from = rig.sent.len();
        show(&mut rig, id, "spa", codec);
        options_since(&rig, from, "sub-scale")
    };
    assert_eq!(scale(7, "subrip"), ["0.83"]);
    assert_eq!(scale(8, "ass"), ["1.00"]);
    assert_eq!(scale(9, "subrip"), ["0.83"]);
    assert_eq!(scale(10, "hdmv_pgs_subtitle"), ["1.00"]);

    // A chosen font stays, whatever the track.
    rig.now += 1_000;
    rig.must(Command::Adjust(AdjustCommand::SubtitleStyle(
        velox_player::SubtitleStyle {
            font: Some("Courier New".into()),
            ..Default::default()
        },
    )));
    rig.settle();
    assert_eq!(show(&mut rig, 5, "es", "subrip"), Vec::<String>::new());
    assert_eq!(show(&mut rig, 6, "ja", "subrip"), Vec::<String>::new());
}
