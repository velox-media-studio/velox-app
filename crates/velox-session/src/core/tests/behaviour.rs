//! Behaviour the random histories do not judge: rules about when something
//! happens, and the translation to native calls.

use super::super::bridge::BridgeCall;
use super::super::*;
use super::regression;
use super::regression::world;
use super::world::item;
use crate::progress::ProgressSample;
use crate::session::StartAt;
use velox_player::{EndFileReason, PlaybackStatus, PlayerEvent, PropertyValue, QueueMode};

const LOCAL_30S: u32 = 0;
const PROXY_90S: u32 = 1;

fn loads(world: &super::world::World) -> usize {
    let ran = |line: &&String| line.contains("player ran Load");
    world.log.iter().filter(ran).count()
}

#[test]
fn delays_survive_a_reload_and_end_with_the_file() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S), ("b", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::SetAudioDelay(250));
    world.must(Command::SetSubtitleDelay(-500));
    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();
    let state = world.core.state();
    assert_eq!((state.audio_delay_ms, state.subtitle_delay_ms), (250, -500));
    let params = &world.player.file.as_ref().expect("a file").params;
    assert_eq!(
        (params.audio_delay_ms, params.subtitle_delay_ms),
        (250, -500)
    );
    world.must(Command::Next);
    world.settle_all();
    let state = world.core.state();
    assert_eq!((state.audio_delay_ms, state.subtitle_delay_ms), (0, 0));
    world.end();
}

#[test]
fn the_next_item_resumes_only_between_one_minute_and_ninety_percent() {
    for (saved, expected) in [(59_999, 0), (60_000, 60_000), (80_999, 80_999), (81_000, 0)] {
        let mut world = world();
        world.store.insert(
            101,
            ProgressSample {
                file_id: 101,
                position_ms: saved,
                duration_ms: Some(90_000),
                completed: false,
                urgent: false,
            },
        );
        world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
        world.settle_all();
        world.must(Command::Next);
        world.settle_all();
        assert_eq!(world.core.state().position_ms, expected, "saved at {saved}");
        world.end();
    }
}

#[test]
fn progress_is_saved_every_ten_seconds_but_not_while_paused() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    for _ in 0..25 {
        world.play(1_000);
    }
    let positions: Vec<_> = world
        .saves
        .iter()
        .map(|(_, sample)| sample.position_ms)
        .collect();
    assert_eq!(positions, [10_000, 20_000]);
    world.must(Command::Pause);
    assert_eq!(world.saves.len(), 3, "pausing saves at once");
    world.settle_all();
    for _ in 0..25 {
        world.play(1_000);
    }
    assert_eq!(world.saves.len(), 3);
    world.end();
}

#[test]
fn after_playback_decides_what_the_end_does() {
    for after in [AfterPlayback::Pause, AfterPlayback::Close] {
        let mut world = world();
        world.must(Command::SetAfterPlayback(after));
        world.open_queue(&[("a", LOCAL_30S), ("b", PROXY_90S)], StartAt::Beginning);
        world.settle_all();
        world.play(40_000);
        let state = world.core.state();
        assert_eq!(state.status, PlaybackStatus::Ended);
        assert_eq!(state.paused, after == AfterPlayback::Pause);
        let queue = state.queue.expect("a queue");
        assert_eq!(queue.close_requested, after == AfterPlayback::Close);
        assert!(!queue.finished);
        world.must(Command::Next);
        world.settle_all();
        assert_eq!(world.status(), PlaybackStatus::Playing);
        world.end();
    }
}

#[test]
fn the_next_item_is_resolved_early_and_dropped_when_the_order_changes() {
    let mut world = world();
    world.open_queue(
        &[("a", LOCAL_30S), ("b", PROXY_90S), ("c", 3)],
        StartAt::Beginning,
    );
    world.settle_all();
    let resolved = |world: &super::world::World, source: u32| {
        let work = format!("Resolve {{ source: {source}, again: false }}");
        world.log.iter().filter(|line| line.contains(&work)).count()
    };
    assert_eq!((resolved(&world, 1), resolved(&world, 3)), (1, 0));
    assert_eq!(loads(&world), 1);
    world.must(Command::MoveItem {
        key: "c".into(),
        to: 1,
    });
    let dropped = |line: &String| line.contains("Release(Media");
    assert!(world.log.iter().any(dropped));
    world.settle_all();
    assert_eq!(resolved(&world, 3), 1);
    world.must(Command::Next);
    assert_eq!(resolved(&world, 3), 1, "the prepared media is used");
    world.end();
}

#[test]
fn a_playlist_file_continues_with_its_first_entry() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.step(super::world::Op::Job(1 << 8)).expect("resolve");
    world.step(super::world::Op::Job(1 << 8)).expect("prepare");
    world.step(super::world::Op::Run(1)).expect("load");
    world.step(super::world::Op::Reply).expect("reply");
    let mut event = |event| {
        world
            .core
            .handle(world.now, Input::Player(PlayerSignal::Event(event)));
        world.core.state().status
    };
    event(PlayerEvent::StartFile { entry_id: 1 });
    let redirect = PlayerEvent::EndFile {
        entry_id: 1,
        reason: EndFileReason::Redirect,
        error_code: 0,
    };
    assert_eq!(event(redirect), PlaybackStatus::Loading);
    event(PlayerEvent::StartFile { entry_id: 2 });
    assert_eq!(event(PlayerEvent::FileLoaded), PlaybackStatus::Playing);
}

#[test]
fn an_option_the_player_refused_is_sent_with_the_next_update() {
    let mut core = SessionCore::<u32>::new(PlayerConfig::default(), CoreOptions::default());
    let mut config = PlayerConfig::default();
    config.subtitle.preferred_languages = vec!["ja".into()];
    let update = |core: &mut SessionCore<u32>, fail: bool| {
        let command = Command::UpdateConfig(Box::new(config.clone()));
        let effects = core.command(0, command).expect("accepted");
        let sent = effects.into_iter().filter_map(|effect| match effect {
            Effect::Player {
                id,
                command: PlayerCommand::SetOption { name, .. },
            } => Some((id, name)),
            _ => None,
        });
        let sent: Vec<_> = sent.collect();
        for (id, _) in &sent {
            let result = match fail {
                true => Err("refused".into()),
                false => Ok(PlayerReply::Done),
            };
            core.handle(0, Input::PlayerReply { id: *id, result });
        }
        sent.into_iter().map(|(_, name)| name).collect::<Vec<_>>()
    };
    let first = update(&mut core, true);
    assert!(!first.is_empty());
    assert_eq!(update(&mut core, false), first);
    assert!(update(&mut core, false).is_empty());
}

#[test]
fn the_sleep_timer_pauses_before_it_restores_the_volume() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::SetSleepTimer(velox_player::SleepTimer::Minutes(1)));
    world.now += 59_000;
    world.feed(Input::Timer).expect("timer");
    world.settle_all();
    world.now += 1_000;
    world.feed(Input::Timer).expect("timer");
    let commands: Vec<_> = world
        .queue
        .iter()
        .map(|(_, command)| command.clone())
        .collect();
    let expected = [
        PlayerCommand::SetPaused(true),
        PlayerCommand::SetVolume(100.0),
    ];
    assert_eq!(commands, expected);
    world.end();
}

#[test]
fn companion_downloads_wait_for_the_video_buffer() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    // The same video again, but this time with hardly anything buffered.
    world.must(Command::Jump("a".into()));
    while world.status() != PlaybackStatus::Playing {
        world.step(super::world::Op::Run(1)).expect("run");
        world.step(super::world::Op::Reply).expect("reply");
        world.step(super::world::Op::Turn(0)).expect("turn");
        world.step(super::world::Op::Pick(0)).expect("pick");
        world.step(super::world::Op::Deliver).expect("deliver");
        world.step(super::world::Op::Job(1 << 8)).expect("job");
    }
    let buffered = |ms| Input::Player(PlayerSignal::Prop(Prop::CacheEnd(Some(ms))));
    world.feed(buffered(4_000)).expect("buffered");
    while let Some((id, command)) = world.queue.pop_front() {
        let result = world.player.run(&command, false);
        world
            .feed(Input::PlayerReply { id, result })
            .expect("reply");
    }
    let listing = |world: &super::world::World| {
        world.started(|work| {
            matches!(
                work,
                Work::ListCompanions { .. } | Work::DownloadCompanion { .. }
            )
        })
    };
    assert_eq!(listing(&world), 1, "the first listing is cheap");
    world.step(super::world::Op::Job(1 << 8)).expect("listed");
    assert_eq!(listing(&world), 0);
    world.feed(buffered(5_000)).expect("buffered");
    assert_eq!(listing(&world), 1);
    world.end();
}

#[test]
fn a_flush_writes_refused_samples_again_and_waits_for_them() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.play(12_000);
    let (seq, sample) = world.saves.pop_front().expect("a sample");
    let file_id = sample.file_id;
    world
        .feed(Input::ProgressSaved {
            file_id,
            seq,
            ok: false,
        })
        .expect("refused");
    world.must(Command::Stop);
    world.saves.clear();
    let request = RequestId(9_000);
    world.requests.insert(request, None);
    world.must(Command::Flush(request));
    assert_eq!(world.requests[&request], None);
    let (seq, sample) = world
        .saves
        .pop_front()
        .map_or((0, None), |(q, s)| (q, Some(s)));
    // Stopping wrote the newest position already; its answer is still due.
    let seq = if sample.is_some() { seq } else { 2 };
    world
        .feed(Input::ProgressSaved {
            file_id,
            seq,
            ok: true,
        })
        .expect("saved");
    assert_eq!(world.requests[&request], Some(Ok(())));
}

#[test]
fn a_load_becomes_one_command_with_file_options() {
    let params = LoadParams {
        attempt: AttemptId(1),
        url: "http://127.0.0.1:1/x".into(),
        title: "Title, with comma".into(),
        start_ms: Some(1_500),
        paused: true,
        speed: 1.5,
        volume: 50.0,
        muted: false,
        video: false,
        audio: LoadTrack::Id(2),
        subtitle: LoadTrack::Off,
        secondary_subtitle: LoadTrack::Auto,
        audio_delay_ms: -250,
        subtitle_delay_ms: 0,
        audio_languages: None,
        subtitle_languages: None,
        video_crop: "1920x800+0+140".into(),
        gather_first: false,
    };
    let calls = PlayerCommand::Load(Box::new(params)).bridge_calls();
    let title = BridgeCall::SetString("force-media-title".into(), "Title, with comma".into());
    assert_eq!(calls[0], title);
    let options =
        "start=1.500,aid=2,sid=no,audio-delay=-0.250,video-crop=1920x800+0+140,hr-seek-demuxer-offset=0,vid=no,pause=yes";
    let load = ["loadfile", "http://127.0.0.1:1/x", "replace", "-1", options];
    let load = BridgeCall::Load(load.map(str::to_string).to_vec());
    assert_eq!(calls.last(), Some(&load));
    let seek = PlayerCommand::Seek {
        target: SeekTarget::Relative(-10_000),
        mode: velox_player::SeekMode::Fast,
    };
    let args = ["seek", "-10.000", "relative+keyframes"].map(str::to_string);
    assert_eq!(seek.bridge_calls(), [BridgeCall::Command(args.to_vec())]);
}

#[test]
fn every_queried_property_can_be_parsed() {
    for name in QueryKind::Full.properties() {
        assert!(
            Prop::parse(name, PropertyValue::Unavailable).is_some(),
            "{name}"
        );
    }
    let parse = |name, value| Prop::parse(name, value);
    let position = parse("time-pos", PropertyValue::Double(1.2345));
    assert_eq!(position, Some(Prop::Position(Some(1_235))));
    let negative = parse("time-pos", PropertyValue::Double(-0.02));
    assert_eq!(negative, Some(Prop::Position(Some(0))));
    assert_eq!(
        parse("eof-reached", PropertyValue::Flag(true)),
        Some(Prop::EofReached(true))
    );
    assert_eq!(parse("pause", PropertyValue::Flag(true)), None);
}

#[test]
fn a_late_position_must_not_turn_a_real_end_into_an_interruption() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.player.turn(100_000, &world.sources);
    let position = |ms| Input::Player(PlayerSignal::Prop(Prop::Position(Some(ms))));
    while world.started(|work| matches!(work, Work::CheckEnd { .. })) == 0 {
        world.step(super::world::Op::Pick(0)).expect("pick");
        world.step(super::world::Op::Deliver).expect("deliver");
        world.step(super::world::Op::Run(1)).expect("run");
        world.step(super::world::Op::Reply).expect("reply");
    }
    world.feed(position(1_000)).expect("late position");
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Ended);
    world.finish_saves();
    assert!(world.store[&101].completed);
    world.end();
}

#[test]
fn a_refused_seek_after_a_replay_must_not_show_the_end_again() {
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.play(40_000);
    world.must(Command::Play);
    let mode = velox_player::SeekMode::Exact;
    world.must(Command::SeekTo {
        position_ms: 5_000,
        mode,
    });
    world.step(super::world::Op::Run(1)).expect("replay");
    world.step(super::world::Op::Reply).expect("reply");
    world.step(super::world::Op::Run(16)).expect("refused seek");
    world.step(super::world::Op::Reply).expect("reply");
    world.settle_all();
    assert_eq!(world.status(), PlaybackStatus::Playing);
    assert_eq!(world.core.state().position_ms, 0);
    world.end();
}

#[test]
fn a_moved_item_keeps_its_place_in_the_walk() {
    let mut world = world();
    let items = [("a", LOCAL_30S), ("b", PROXY_90S), ("c", LOCAL_30S)];
    world.open_queue(&items, StartAt::Beginning);
    world.settle_all();
    // Without its current item the queue continues after the old neighbour.
    world.must(Command::Jump("b".into()));
    world.must(Command::ReplaceQueue(vec![
        item("a", LOCAL_30S),
        item("c", LOCAL_30S),
    ]));
    let queue = world.core.state().queue.expect("a queue");
    assert_eq!(
        (queue.current_key, queue.next_title.as_deref()),
        (None, Some("c"))
    );
    world.settle_all();
    world.end();
}

#[test]
fn loading_shows_the_title() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.step(super::world::Op::Job(1 << 8)).expect("resolve");
    world.step(super::world::Op::Job(1 << 8)).expect("prepare");
    let state = world.core.state();
    assert_eq!(state.status, PlaybackStatus::Loading);
    assert_eq!(state.title.as_deref(), Some("a"));
    world.end();
}

#[test]
fn reload_keeps_old_metadata_until_the_new_values_arrive() {
    let mut world = world();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    world.play(12_000);
    let before = world.core.state();
    assert_eq!(before.title.as_deref(), Some("a"));
    assert_eq!(before.duration_ms, Some(90_000));
    assert!(!before.tracks.is_empty());
    assert!(before.buffered_ms.is_some());
    let chapters = vec![velox_player::Chapter {
        title: Some("one".into()),
        start_ms: 0,
    }];
    world
        .feed(Input::Player(PlayerSignal::Prop(Prop::Chapters(
            chapters.clone(),
        ))))
        .expect("chapters");
    let before = world.core.state();
    assert_eq!(before.chapters, chapters);
    world.feed(Input::ProxyRebound).expect("rebound");
    let loading = world.core.state();
    assert_eq!(loading.status, PlaybackStatus::Loading);
    assert_eq!(loading.title.as_deref(), Some("a"));
    assert_eq!(loading.duration_ms, Some(90_000));
    assert_eq!(loading.tracks, before.tracks);
    assert_eq!(loading.chapters, chapters);
    assert!(loading.buffered_ms.is_some());
    assert_eq!(loading.position_ms, before.position_ms);
    world.settle_all();
    world
        .feed(Input::Player(PlayerSignal::Prop(Prop::Title(Some(
            "fresh".into(),
        )))))
        .expect("new title");
    assert_eq!(world.core.state().title.as_deref(), Some("fresh"));
    world.end();
}

#[test]
fn removed_last_item_finishes_but_a_fully_replaced_queue_starts_at_its_first() {
    // Sequential: removing the last item while it plays ends like the last item.
    let mut world = world();
    world.open_queue(&[("a", LOCAL_30S), ("b", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::Jump("b".into()));
    world.settle_all();
    world.must(Command::ReplaceQueue(vec![item("a", LOCAL_30S)]));
    world.play(40_000);
    let state = world.core.state();
    assert_eq!(state.status, PlaybackStatus::Ended);
    assert!(state.queue.as_ref().is_some_and(|q| q.finished));
    assert_eq!(world.core.state().queue.and_then(|q| q.current_key), None);
    world.end();

    // Replacing every item: the first new item follows the removed current.
    let mut world = regression::world();
    world.open_queue(&[("a", LOCAL_30S), ("b", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::ReplaceQueue(vec![
        item("c", LOCAL_30S),
        item("d", LOCAL_30S),
    ]));
    world.play(40_000);
    let state = world.core.state();
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert_eq!(
        world
            .core
            .state()
            .queue
            .and_then(|q| q.current_key)
            .as_deref(),
        Some("c")
    );
    world.end();

    // RepeatAll wraps from a removed last item to the beginning.
    let mut world = regression::world();
    world.must(Command::SetQueueMode(QueueMode::RepeatAll));
    world.open_queue(&[("a", LOCAL_30S), ("b", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world.must(Command::Jump("b".into()));
    world.settle_all();
    world.must(Command::ReplaceQueue(vec![item("a", LOCAL_30S)]));
    world.play(40_000);
    assert_eq!(world.core.state().status, PlaybackStatus::Playing);
    assert_eq!(
        world
            .core
            .state()
            .queue
            .and_then(|q| q.current_key)
            .as_deref(),
        Some("a")
    );
    world.end();
}
