//! One test per defect of the earlier threaded session, replayed as inputs to
//! the core.

use super::super::*;
use super::world::{failed, item, World};
use crate::queue::QueueStart;
use crate::session::StartAt;
use velox_player::{ConnectionLostKind, PlaybackStatus, QueueMode, SeekMode, SleepTimer};

// Sources of the fake world.
const LOCAL_30S: u32 = 0;
const PROXY_90S: u32 = 1;
const PROXY_NO_DURATION: u32 = 2;
const DESCRIPTOR_45S: u32 = 3;
const UNPLAYABLE: u32 = 6;
const UNREACHABLE: u32 = 7;

pub fn world() -> World {
    let mut world = World::new(1, true);
    world.verbose = true;
    world
}

impl World {
    pub fn must(&mut self, command: Command<u32>) {
        self.command(command)
            .unwrap_or_else(|e| panic!("{e}\n{}", self.log.join("\n")));
    }

    pub fn settle_all(&mut self) {
        self.drain()
            .unwrap_or_else(|e| panic!("{e}\n{}", self.log.join("\n")));
    }

    pub fn open_queue(&mut self, items: &[(&str, u32)], start_at: StartAt) {
        self.must(Command::OpenQueue {
            items: items
                .iter()
                .map(|(key, source)| item(key, *source))
                .collect(),
            start: QueueStart::Index(0),
            start_at,
            paused: false,
        });
    }

    /// Lets the player play for a while, then everything else settle.
    pub fn play(&mut self, ms: u64) {
        self.now += ms;
        self.player.turn(ms, &self.sources);
        self.settle_all();
    }

    pub fn status(&self) -> PlaybackStatus {
        self.core.state().status
    }

    fn current(&self) -> Option<String> {
        self.core.state().queue.and_then(|queue| queue.current_key)
    }

    pub fn finish_saves(&mut self) {
        while let Some((seq, sample)) = self.saves.pop_front() {
            let file_id = sample.file_id;
            self.store.insert(file_id, sample);
            let saved = Input::ProgressSaved {
                file_id,
                seq,
                ok: true,
            };
            self.feed(saved).expect("saved");
        }
    }

    pub fn end(mut self) {
        self.close()
            .unwrap_or_else(|e| panic!("{e}\n{}", self.log.join("\n")));
    }

    fn cut(&mut self, health: Health) {
        let position = self.player.file.as_ref().map_or(0, |file| file.position);
        for (id, registration) in &mut self.sources.registrations {
            registration.trouble = Some(super::sources::Trouble::Cut(position));
            registration.health = health.clone();
            self.health.push_back((*id, health.clone()));
        }
    }

    pub fn started(&self, matches: impl Fn(&Work<u32>) -> bool) -> usize {
        self.jobs
            .iter()
            .filter(|(_, work, _)| matches(work))
            .count()
    }
}

// 1
#[test]
fn broken_stream_without_duration_must_not_be_saved_as_watched() {
    let mut world = world();
    world.open_queue(
        &[("a", PROXY_NO_DURATION), ("b", LOCAL_30S)],
        StartAt::Beginning,
    );
    world.settle_all();
    world.play(12_000);
    world.cut(Health::Reconnecting { attempts: 1 });
    // The end reaches the core before the news about the connection.
    let news = std::mem::take(&mut world.health);
    world.play(5_000);
    assert_eq!(world.status(), PlaybackStatus::Error);
    assert_eq!(world.current().as_deref(), Some("a"));
    world.health = news;
    world.settle_all();
    world.finish_saves();
    let saved = &world.store[&102];
    assert_eq!((saved.position_ms, saved.completed), (12_000, false));
    world.end();
}

// 2
#[test]
fn failed_open_must_not_inherit_previous_files_duration_and_position() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S), ("b", UNPLAYABLE)], StartAt::Beginning);
    world.settle_all();
    world.play(20_000);
    world.must(Command::Next);
    world.settle_all();
    let state = world.core.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!((state.position_ms, state.duration_ms), (0, None));
    world.finish_saves();
    assert!(!world.store.contains_key(&106));
    world.end();
}

#[test]
fn failed_open_must_keep_the_requested_start_position() {
    let mut world = world();
    world.open_queue(&[("a", UNPLAYABLE)], StartAt::Position(42_000));
    world.settle_all();
    assert_eq!(world.core.state().position_ms, 42_000);
    world.must(Command::Play);
    let prepare = |command: &PlayerCommand| match command {
        PlayerCommand::Load(params) => params.start_ms,
        _ => None,
    };
    while world.queue.is_empty() || world.queue.iter().all(|(_, c)| prepare(c).is_none()) {
        assert!(!world.jobs.is_empty() || !world.queue.is_empty() || world.reply.is_some());
        world.step(super::world::Op::Job(1 << 8)).expect("job");
        if world.queue.iter().any(|(_, c)| prepare(c).is_some()) {
            break;
        }
        world.step(super::world::Op::Run(1)).expect("run");
        world.step(super::world::Op::Reply).expect("reply");
    }
    let starts: Vec<_> = world.queue.iter().filter_map(|(_, c)| prepare(c)).collect();
    assert_eq!(starts, [42_000]);
    world.end();
}

// 3
fn bad_open() -> Command<u32> {
    Command::Open(OpenSpec {
        source: LOCAL_30S,
        target: OpenTarget::Url("not an address".into()),
        title: None,
        file_id: None,
        start_at: StartAt::Beginning,
        paused: true,
    })
}

#[test]
fn rejected_open_must_not_drop_the_open_in_progress() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    assert!(world.core.command(world.now, bad_open()).is_err());
    let bad_fd = Command::Open(OpenSpec {
        source: 0,
        target: OpenTarget::Descriptor {
            regular_file: false,
        },
        title: None,
        file_id: None,
        start_at: StartAt::Beginning,
        paused: false,
    });
    assert!(world.core.command(world.now, bad_fd).is_err());
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    assert_eq!(world.current().as_deref(), Some("a"));
    world.end();
}

#[test]
fn playing_on_after_a_rejected_open_must_keep_saving_progress() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    assert!(world.core.command(world.now, bad_open()).is_err());
    world.play(12_000);
    world.finish_saves();
    assert_eq!(world.store[&101].position_ms, 12_000);
    world.end();
}

// 4
#[test]
fn editing_the_queue_while_advancing_must_not_stall_playback() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.play(40_000);
    assert_eq!(world.current().as_deref(), Some("b"));
    let mut world = self::world();
    world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::Next);
    let items = vec![item("b", PROXY_90S), item("c", LOCAL_30S)];
    world.must(Command::ReplaceQueue(items));
    world.must(Command::MoveItem {
        key: "c".into(),
        to: 0,
    });
    world.must(Command::SetQueueMode(QueueMode::RepeatAll));
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    assert_eq!(world.current().as_deref(), Some("b"));
    world.end();
}

// 5
#[test]
fn sleep_timer_firing_between_two_items_must_stop_the_next_item() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::SetSleepTimer(SleepTimer::Minutes(1)));
    world.must(Command::Next);
    assert_eq!(world.status(), PlaybackStatus::Opening);
    world.now += 61_000;
    world.feed(Input::Timer).expect("timer");
    world.settle_all();
    assert_eq!(world.current().as_deref(), Some("b"));
    assert_eq!(world.status(), PlaybackStatus::Paused);
    assert!(world.player.paused);
    assert_eq!(world.player.volume, 100.0);
    world.end();
}

#[test]
fn pause_between_two_items_must_apply_to_the_next_item() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::Next);
    world.must(Command::Pause);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Paused);
    assert!(world.player.paused);
    world.end();
}

// 6
#[test]
fn replayed_item_must_clear_finished_and_still_run_end_of_item_timer() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.play(40_000);
    let finished = |world: &World| world.core.state().queue.is_some_and(|queue| queue.finished);
    assert!(finished(&world));
    world.must(Command::Play);
    assert!(!finished(&world));
    world.must(Command::SetSleepTimer(SleepTimer::EndOfItem));
    world.settle_all();
    world.play(40_000);
    let state = world.core.state();
    assert_eq!(state.status, PlaybackStatus::Ended);
    let queue = state.queue.expect("queue");
    assert_eq!(queue.sleep_timer, SleepTimer::Off);
    assert!(state.paused);
    world.end();
}

#[test]
fn items_added_after_the_end_must_play_after_a_replay() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.play(40_000);
    let items = vec![item("a", LOCAL_30S), item("b", PROXY_90S)];
    world.must(Command::ReplaceQueue(items));
    world.must(Command::SeekTo {
        position_ms: 1_000,
        mode: SeekMode::Exact,
    });
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.play(40_000);
    assert_eq!(world.current().as_deref(), Some("b"));
    world.end();
}

// 7
#[test]
fn cancelling_the_timer_during_the_fade_must_not_leave_the_volume_low() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::SetVolume(80.0));
    world.must(Command::SetSleepTimer(SleepTimer::Minutes(1)));
    world.now += 55_000;
    world.feed(Input::Timer).expect("timer");
    world.settle_all();
    assert_eq!(world.player.volume, 40.0);
    assert_eq!(world.core.state().volume, 80.0);
    world.must(Command::SetVolume(60.0));
    // A fade step and the cancellation are both on their way.
    world.now += 200;
    world.feed(Input::Timer).expect("timer");
    world.must(Command::SetSleepTimer(SleepTimer::Off));
    world.settle_all();
    assert_eq!(world.player.volume, 60.0);
    world.end();
}

// 8
#[test]
fn play_after_a_failed_open_must_not_wait_for_the_network_on_the_caller() {
    let mut world = world();
    world.open_queue(&[("a", UNREACHABLE)], StartAt::Beginning);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Error);
    world.must(Command::Play);
    assert_eq!(world.status(), PlaybackStatus::Opening);
    assert_eq!(
        world.started(|work| matches!(work, Work::Resolve { .. })),
        1
    );
    world.end();
}

// 9
fn active_subtitle(world: &World) -> Option<String> {
    let state = world.core.state();
    let id = state.active_subtitle_track_id?;
    let kind = velox_player::TrackType::Subtitle;
    let track = state
        .tracks
        .into_iter()
        .find(|t| t.track_type == kind && t.id == id)?;
    Some(
        track
            .external_filename
            .unwrap_or_else(|| format!("track {id}")),
    )
}

#[test]
fn reload_must_restore_the_selected_subtitle_before_downloading_others() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    let request = RequestId(9_000);
    world.requests.insert(request, None);
    world.must(Command::AddSubtitle {
        request,
        source: SubtitleSourceId(1),
        name: Some("Example.ja.srt".into()),
        title: None,
        lang: None,
        select: true,
    });
    world.settle_all();
    let chosen = active_subtitle(&world).expect("a subtitle");
    assert!(chosen.ends_with("user.srt"));
    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();
    assert_eq!(active_subtitle(&world), Some(chosen.clone()));
    let added = world
        .log
        .iter()
        .rev()
        .filter(|line| line.contains("player ran AddSubtitle"));
    let last_round: Vec<_> = added.take(3).collect();
    assert!(
        last_round.last().is_some_and(|line| line.contains(&chosen)),
        "{last_round:?}"
    );
    world.end();
}

#[test]
fn reload_must_not_override_a_subtitle_picked_after_the_reload() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    let external = 3;
    world.must(Command::SelectSubtitle(Some(external)));
    world.settle_all();
    world.feed(Input::ProxyRebound).expect("rebound");
    assert_eq!(world.status(), PlaybackStatus::Loading);
    while world.status() != PlaybackStatus::Playing {
        world.step(super::world::Op::Job(1 << 8)).expect("job");
        world.step(super::world::Op::Run(1)).expect("run");
        world.step(super::world::Op::Reply).expect("reply");
        world.step(super::world::Op::Turn(0)).expect("turn");
        world.step(super::world::Op::Pick(0)).expect("pick");
        world.step(super::world::Op::Deliver).expect("deliver");
    }
    // The old choice has not been added again yet.
    world.must(Command::SelectSubtitle(Some(2)));
    world.settle_all();
    assert_eq!(active_subtitle(&world).as_deref(), Some("track 2"));
    world.end();
}

// 10
#[test]
fn a_descriptor_is_closed_once_the_player_is_done_with_it() {
    let releases = |world: &World| {
        let taken = |line: &&String| line.contains("Release(Descriptor");
        world.log.iter().filter(taken).count()
    };
    // Read by the player: closed when its entry ends, never by the player.
    let mut world = world();
    world.open_queue(&[("a", DESCRIPTOR_45S)], StartAt::Beginning);
    world.settle_all();
    assert_eq!(releases(&world), 0);
    world.must(Command::Stop);
    world.settle_all();
    assert_eq!(releases(&world), 1);
    world.end();
    // Stopped before the player opened it: released exactly once.
    let mut world = self::world();
    world.open_queue(&[("a", DESCRIPTOR_45S)], StartAt::Beginning);
    world.step(super::world::Op::Job(1 << 8)).expect("resolve");
    world.step(super::world::Op::Job(1 << 8)).expect("prepare");
    world.must(Command::Stop);
    world.settle_all();
    assert_eq!(releases(&world), 1);
    world.end();
}

// 11
#[test]
fn late_buffer_refresh_must_not_bring_back_reconnecting() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    let id = *world
        .sources
        .registrations
        .keys()
        .next()
        .expect("registered");
    let health = |health| Input::SourceHealth {
        registration: id,
        health,
    };
    world
        .feed(health(Health::Reconnecting { attempts: 2 }))
        .expect("health");
    let reconnecting = velox_player::ConnectionState::Reconnecting {
        attempts: 2,
        buffered_left_ms: Some(10_000),
    };
    assert_eq!(world.core.state().connection, reconnecting);
    world.feed(health(Health::Healthy)).expect("health");
    let late = Input::Player(PlayerSignal::Prop(Prop::CacheEnd(Some(4_000))));
    world.feed(late).expect("late buffer");
    assert_eq!(
        world.core.state().connection,
        velox_player::ConnectionState::Ok
    );
    assert_eq!(
        world.oracle.published.connection,
        velox_player::ConnectionState::Ok
    );
    world.end();
}

// 12
#[test]
fn opening_the_same_item_twice_must_keep_the_ui_on_opening() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::Jump("a".into()));
    assert_eq!(world.status(), PlaybackStatus::Opening);
    world.must(Command::Jump("a".into()));
    // The first of the two resolves late.
    world.step(super::world::Op::Job(1 << 8)).expect("late job");
    assert_eq!(world.status(), PlaybackStatus::Opening);
    assert_eq!(world.oracle.published.status, PlaybackStatus::Opening);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.end();
}

// 13
#[test]
fn removing_the_current_item_while_it_opens_must_still_advance_at_its_end() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
    world.must(Command::ReplaceQueue(vec![item("b", PROXY_90S)]));
    assert_eq!(world.current(), None);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.play(40_000);
    assert_eq!(world.current().as_deref(), Some("b"));
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.end();
}

// 14
#[test]
fn shuffle_must_play_the_only_item_left_after_removing_the_current_one() {
    let mut world = world();
    world.must(Command::SetQueueMode(QueueMode::Shuffle));
    world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::Jump("b".into()));
    world.settle_all();
    world.must(Command::Jump("a".into()));
    world.settle_all();
    // Both were played, and the current one leaves the queue.
    world.must(Command::ReplaceQueue(vec![item("b", PROXY_90S)]));
    world.play(40_000);
    assert_eq!(world.current().as_deref(), Some("b"));
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.end();
}

// 15: threads and health subscriptions belong to the shell. The core asks for
// one retry per request and never starts work for it.
#[test]
fn retrying_the_same_file_must_not_pile_up_threads() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.cut(Health::Reconnecting { attempts: 1 });
    for _ in 0..50 {
        world.must(Command::Retry);
    }
    assert_eq!(world.jobs.len(), 0);
    world.settle_all();
    assert_eq!(world.sources.registrations.len(), 1);
    world.end();
}

// 16: pruning belongs to the shell. The core keeps the pair protected, as one
// resource, until the player has let go of the video.
#[test]
fn cache_pruning_must_keep_both_files_of_the_active_vobsub_pair() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    let released = |world: &World| {
        world
            .log
            .iter()
            .any(|line| line.contains("Release(Subtitle"))
    };
    let request = RequestId(9_000);
    world.requests.insert(request, None);
    let path = "Subs/Example.zh.idx".to_string();
    world.must(Command::DownloadCompanion { request, path });
    let pair = |line: &String| line.contains("pair: Some(\"Subs/Example.zh.sub\")");
    assert!(
        world.log.iter().any(pair),
        "the pair is downloaded together"
    );
    world.settle_all();
    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();
    assert!(!released(&world));
    world.must(Command::Stop);
    assert!(!released(&world), "the player still has the files open");
    world.settle_all();
    assert!(released(&world));
    world.end();
}

// 17: callbacks run outside the lock in the shell. For the core a stop is just
// the next input, at any moment.
#[test]
fn listener_may_stop_the_session_while_a_file_is_being_opened() {
    for jobs in 0..3 {
        let mut world = world();
        world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
        for _ in 0..jobs {
            world.step(super::world::Op::Job(1 << 8)).expect("job");
        }
        world.must(Command::Stop);
        world.settle_all();
        assert_eq!(world.status(), PlaybackStatus::Idle);
        world.end();
    }
}

#[test]
fn listener_may_stop_the_session_when_the_sleep_timer_fires() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::SetSleepTimer(SleepTimer::Minutes(1)));
    world.now += 60_000;
    world.feed(Input::Timer).expect("timer");
    world.must(Command::Stop);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Idle);
    assert_eq!(world.timer, None);
    assert_eq!(world.player.volume, 100.0);
    world.end();
}

#[test]
fn changed_source_is_opened_again_when_the_user_retries() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.play(5_000);
    world.cut(failed(ConnectionLostKind::SourceChanged));
    world.settle_all();
    world.must(Command::Retry);
    assert_eq!(world.status(), PlaybackStatus::Opening);
    assert_eq!(
        world.started(|work| matches!(work, Work::Resolve { .. })),
        1
    );
    world.settle_all();
    assert_eq!(world.core.state().position_ms, 5_000);
    world.end();
}
