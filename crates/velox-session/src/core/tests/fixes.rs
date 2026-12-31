//! Waiting for data, lost sources, retrying, the queue around removed items,
//! and what the end of a file shows. Each rule on its own.

use super::super::*;
use super::regression::world;
use super::sources::Trouble;
use super::world::{failed, item, World};
use crate::session::StartAt;
use velox_player::{ConnectionLostKind, ConnectionState, PlaybackStatus, QueueMode, SeekMode};

const LOCAL_30S: u32 = 0;
const PROXY_90S: u32 = 1;

impl World {
    /// Time passes; the player and background work stay where they are.
    fn wait(&mut self, ms: u64) {
        self.now += ms;
        self.fire_timer()
            .unwrap_or_else(|e| panic!("{e}\n{}", self.log.join("\n")));
    }

    fn health(&mut self, health: Health) {
        let (&registration, entry) = self
            .sources
            .registrations
            .iter_mut()
            .next()
            .expect("a registration");
        entry.health = health.clone();
        if health == Health::Healthy {
            entry.trouble = None;
        }
        self.feed(Input::SourceHealth {
            registration,
            health,
        })
        .expect("health");
    }

    fn seek(&mut self, ms: u64) {
        self.must(Command::SeekTo {
            position_ms: ms,
            mode: SeekMode::Exact,
        });
    }

    fn position(&self) -> u64 {
        self.core.state().position_ms
    }
}

/// A proxied file that played for five seconds.
fn playing() -> World {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.play(5_000);
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world
}

/// The same, with the player now out of data.
fn starved() -> World {
    let mut world = playing();
    let at = world.position();
    let registration = world.sources.registrations.values_mut().next().unwrap();
    registration.trouble = Some(Trouble::Stall(at));
    world.play(1_000);
    assert_eq!(world.status(), PlaybackStatus::Buffering);
    world
}

fn lost() -> Health {
    failed(ConnectionLostKind::Unreachable)
}

fn assert_unreachable(world: &World) {
    let state = world.core.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert!(
        matches!(
            state.connection,
            ConnectionState::Lost {
                category: ConnectionLostKind::Unreachable,
                ..
            }
        ),
        "{:?}",
        state.connection
    );
}

#[test]
fn a_slow_seek_shows_as_buffering_and_a_quick_one_does_not() {
    let mut world = playing();
    world.seek(40_000);
    world.wait(499);
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.wait(1);
    assert_eq!(world.status(), PlaybackStatus::Buffering);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.end();
}

#[test]
fn a_lost_source_ends_a_starved_file_after_two_seconds() {
    let mut world = starved();
    world.health(lost());
    world.wait(1_000);
    // Its next try does not take the failure back, nor give a new reason.
    world.health(Health::Reconnecting { attempts: 1 });
    world.wait(999);
    assert_eq!(world.status(), PlaybackStatus::Buffering);
    world.wait(1);
    assert_unreachable(&world);
    world.end();
}

#[test]
fn a_source_back_within_two_seconds_is_no_error() {
    let mut world = starved();
    world.health(lost());
    world.wait(1_999);
    world.health(Health::Healthy);
    world.wait(10_000);
    assert_ne!(world.status(), PlaybackStatus::Error);
    world.play(1_000);
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.end();
}

#[test]
fn a_paused_file_waits_for_its_lost_source() {
    let mut world = starved();
    world.must(Command::Pause);
    world.settle_all();
    world.health(lost());
    world.wait(60_000);
    assert_eq!(world.status(), PlaybackStatus::Paused);
    world.must(Command::Play);
    world.settle_all();
    world.wait(2_000);
    assert_unreachable(&world);
    world.end();
}

/// The player would go on connecting for minutes.
#[test]
fn a_source_lost_while_loading_ends_the_attempt_and_stops_the_player() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    // Resolve and prepare; the load is left unanswered.
    for _ in 0..2 {
        world.step(super::world::Op::Job(1 << 8)).expect("job");
    }
    assert_eq!(world.status(), PlaybackStatus::Loading);
    world.health(lost());
    world.wait(1_999);
    assert_eq!(world.status(), PlaybackStatus::Loading);
    world.wait(1);
    assert_unreachable(&world);
    let sent = world.queue.iter().map(|(_, command)| command);
    assert!(sent.into_iter().any(|c| *c == PlayerCommand::Stop));
    world.settle_all();
    assert!(world.player.file.is_none());
    world.health(Health::Healthy);
    world.must(Command::Retry);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    world.end();
}

#[test]
fn a_retry_starts_where_the_user_dragged_and_keeps_the_seen_position() {
    let mut world = starved();
    let seen = world.position();
    world.seek(60_000);
    world.health(lost());
    world.wait(500);
    world.wait(2_000);
    assert_unreachable(&world);
    assert_eq!(world.position(), seen);
    let (_, saved) = world.saves.back().expect("saved on failure");
    assert_eq!(saved.position_ms, seen);
    world.settle_all();
    world.health(Health::Healthy);
    world.must(Command::Retry);
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    assert_eq!(world.position(), 60_000);
    world.end();
}

#[test]
fn a_removed_current_item_keeps_its_neighbours_across_a_mode_change() {
    for (forward, expected) in [(true, "c"), (false, "a")] {
        let mut world = world();
        let items = [("a", LOCAL_30S), ("b", LOCAL_30S), ("c", LOCAL_30S)];
        world.open_queue(&items, StartAt::Beginning);
        world.must(Command::Jump("b".into()));
        world.settle_all();
        world.must(Command::ReplaceQueue(vec![
            item("a", LOCAL_30S),
            item("c", LOCAL_30S),
        ]));
        world.must(Command::SetQueueMode(QueueMode::RepeatAll));
        world.must(if forward {
            Command::Next
        } else {
            Command::Previous
        });
        world.settle_all();
        let queue = world.core.state().queue.expect("a queue");
        assert_eq!(queue.current_key.as_deref(), Some(expected));
        world.end();
    }
}

#[test]
fn previous_in_shuffle_never_stays_on_the_current_item() {
    let mut world = world();
    world.must(Command::SetQueueMode(QueueMode::Shuffle));
    let keys = ["a", "b", "c"];
    world.open_queue(&keys.map(|key| (key, LOCAL_30S)), StartAt::Beginning);
    world.settle_all();
    let current = |world: &World| world.core.state().queue.unwrap().current_key.unwrap();
    let mut heard = vec![current(&world)];
    for _ in 0..2 {
        world.must(Command::Next);
        world.settle_all();
        heard.push(current(&world));
    }
    // With the third one gone, the second is on top of the history and is
    // then chosen again.
    let kept = [item(&heard[0], LOCAL_30S), item(&heard[1], LOCAL_30S)];
    world.must(Command::ReplaceQueue(kept.to_vec()));
    world.must(Command::Jump(heard[1].clone()));
    world.settle_all();
    world.must(Command::Previous);
    world.settle_all();
    assert_eq!(current(&world), heard[0]);
    world.end();
}

#[test]
fn a_finished_file_is_shown_at_its_full_length() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.play(40_000);
    assert_eq!(world.status(), PlaybackStatus::Ended);
    // The last position the player reports is often a little short.
    let short = Input::Player(PlayerSignal::Prop(Prop::Position(Some(29_800))));
    world.feed(short).expect("position");
    assert_eq!(world.position(), 30_000);
    world.end();
}

#[test]
fn an_emptied_queue_still_asks_to_close_at_the_end() {
    let mut world = world();
    world.must(Command::SetAfterPlayback(AfterPlayback::Close));
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::ReplaceQueue(Vec::new()));
    world.play(40_000);
    assert_eq!(world.status(), PlaybackStatus::Ended);
    let queue = world.core.state().queue.expect("a queue");
    assert!(queue.close_requested);
    world.end();
}
