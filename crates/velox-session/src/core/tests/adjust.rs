//! Picture, sound, and subtitle settings, steps, and the A-B loop.

use super::super::*;
use super::regression::world;
use super::world::{Op, World};
use crate::session::StartAt;
use velox_player::{PictureSettings, SeekMode, SoundSettings, SubtitlePlacement, SubtitleStyle};

const LOCAL_30S: u32 = 0;
const PROXY_90S: u32 = 1;

fn loaded(source: u32) -> World {
    let mut world = world();
    world.open_queue(&[("a", source), ("b", source)], StartAt::Beginning);
    world.settle_all();
    world.play(1_000);
    world
}

fn adjust(world: &mut World, command: AdjustCommand) {
    // Past the pause that follows the previous change.
    world.play(200);
    world.must(Command::Adjust(command));
    world.settle_all();
}

fn brightness(value: i32) -> AdjustCommand {
    AdjustCommand::Picture(PictureSettings {
        brightness: value,
        ..Default::default()
    })
}

fn sound(boost_percent: u32) -> AdjustCommand {
    AdjustCommand::Sound(SoundSettings {
        boost_percent,
        ..Default::default()
    })
}

fn style(size_percent: u32) -> AdjustCommand {
    AdjustCommand::SubtitleStyle(SubtitleStyle {
        size_percent,
        ..Default::default()
    })
}

/// What the player ran since `mark` that mentions `what`.
fn ran(world: &World, mark: usize, what: &str) -> Vec<String> {
    world.log[mark..]
        .iter()
        .filter(|line| line.contains("player ran") && line.contains(what))
        .cloned()
        .collect()
}

fn options(world: &World, mark: usize, name: &str) -> Vec<String> {
    let start = format!("SetOption {{ name: \"{name}\", value: \"");
    ran(world, mark, &start)
        .iter()
        .map(|line| {
            let rest = &line[line.find(&start).unwrap() + start.len()..];
            rest[..rest.find("\" }").unwrap()].to_string()
        })
        .collect()
}

#[test]
fn nothing_is_sent_until_something_changes() {
    let world = loaded(LOCAL_30S);
    for name in [
        "brightness",
        "panscan",
        "sub-scale",
        "secondary-sub-scale",
        "sub-color",
        "af",
        "ab-loop-a",
    ] {
        assert_eq!(options(&world, 0, name), Vec::<String>::new(), "{name}");
    }
}

#[test]
fn only_changed_settings_reach_the_player() {
    let mut world = loaded(LOCAL_30S);
    let mark = world.log.len();
    adjust(&mut world, brightness(10));
    assert_eq!(ran(&world, mark, "SetOption").len(), 1);
    assert_eq!(options(&world, mark, "brightness"), ["10"]);

    let mark = world.log.len();
    adjust(&mut world, brightness(10));
    adjust(&mut world, sound(100));
    adjust(&mut world, style(100));
    assert_eq!(ran(&world, mark, "SetOption"), Vec::<String>::new());

    adjust(&mut world, style(150));
    assert_eq!(ran(&world, mark, "SetOption").len(), 1);
    assert_eq!(options(&world, mark, "sub-scale"), ["1.50"]);
}

#[test]
fn values_out_of_range_are_refused() {
    let mut world = loaded(LOCAL_30S);
    let before = world.core.state();
    let mut loud = SoundSettings::default();
    loud.equalizer[3] = 12.5;
    for command in [
        brightness(51),
        AdjustCommand::Picture(PictureSettings {
            rotation: 45,
            ..Default::default()
        }),
        sound(201),
        sound(99),
        AdjustCommand::Sound(loud),
        style(181),
    ] {
        let result = world
            .core
            .command(world.now, Command::Adjust(command.clone()));
        assert!(
            matches!(result, Err(CommandError::InvalidArgument { .. })),
            "{command:?}"
        );
    }
    assert_eq!(world.core.state(), before);
}

#[test]
fn a_dragged_slider_is_not_sent_value_by_value() {
    let mut world = loaded(LOCAL_30S);
    world.play(200);
    let mark = world.log.len();
    for value in 1..=30 {
        world.must(Command::Adjust(brightness(value)));
        world.now += 10;
        world.settle_all();
    }
    world.play(200);
    let sent = options(&world, mark, "brightness");
    assert!((2..=5).contains(&sent.len()), "{sent:?}");
    assert_eq!(sent.last().unwrap(), "30");
}

#[test]
fn settings_stay_over_the_next_file_a_retry_and_a_reload() {
    let mut world = loaded(PROXY_90S);
    adjust(&mut world, brightness(10));
    adjust(&mut world, sound(150));
    adjust(&mut world, style(150));
    let mark = world.log.len();
    for command in [Command::Next, Command::Retry] {
        world.must(command);
        world.settle_all();
        world.play(1_000);
    }
    world.sources.generation += 1;
    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();
    world.play(1_000);

    let state = world.core.state();
    assert_eq!(state.picture.brightness, 10);
    assert_eq!(state.sound.boost_percent, 150);
    assert_eq!(state.subtitle_style.size_percent, 150);
    // The player keeps them; nothing puts a default back.
    for name in ["brightness", "sub-scale"] {
        assert_eq!(options(&world, mark, name), Vec::<String>::new(), "{name}");
    }
    assert!(options(&world, mark, "af")
        .iter()
        .all(|af| af.contains("volume=1.50")));
}

#[test]
fn hdr_and_hardware_decoding_live_in_the_config() {
    let mut world = loaded(LOCAL_30S);
    let mark = world.log.len();
    adjust(
        &mut world,
        AdjustCommand::Picture(PictureSettings {
            hardware_decoding: false,
            hdr_passthrough: true,
            ..Default::default()
        }),
    );
    assert_eq!(options(&world, mark, "hwdec"), ["no"]);
    let state = world.core.state();
    assert!(!state.picture.hardware_decoding);
    assert!(state.picture.hdr_passthrough);

    let mark = world.log.len();
    adjust(&mut world, brightness(0));
    assert_eq!(options(&world, mark, "hwdec").len(), 1);
    assert_ne!(options(&world, mark, "hwdec"), ["no"]);
    assert!(world.core.state().picture.hardware_decoding);
}

#[test]
fn a_boost_is_changed_by_command_and_written_down_when_it_is_quiet() {
    let mut world = loaded(LOCAL_30S);
    let mark = world.log.len();
    adjust(&mut world, sound(150));
    assert!(options(&world, mark, "af")[0].contains("volume=1.50"));

    let mark = world.log.len();
    adjust(&mut world, sound(180));
    assert_eq!(options(&world, mark, "af"), Vec::<String>::new());
    assert_eq!(
        ran(&world, mark, "\"volume\", \"1.80\", \"volume\"").len(),
        1
    );

    let mark = world.log.len();
    world.must(Command::Pause);
    world.settle_all();
    world.play(200);
    assert!(options(&world, mark, "af")[0].contains("volume=1.80"));
}

#[test]
fn a_seek_writes_down_what_commands_changed() {
    let mut world = loaded(LOCAL_30S);
    adjust(&mut world, sound(150));
    adjust(&mut world, sound(180));
    let mark = world.log.len();
    world.must(Command::SeekBy {
        delta_ms: 5_000,
        mode: velox_player::SeekMode::Fast,
    });
    world.settle_all();
    world.play(500);
    assert!(options(&world, mark, "af")[0].contains("volume=1.80"));
}

#[test]
fn a_filter_that_refuses_a_command_is_rebuilt() {
    let mut world = loaded(LOCAL_30S);
    adjust(&mut world, sound(150));
    world.play(200);
    let mark = world.log.len();
    world.must(Command::Adjust(sound(180)));
    // A multiple of 16 makes the player refuse.
    world.step(Op::Run(0)).expect("refused command");
    world.settle_all();
    world.play(200);
    assert!(options(&world, mark, "af")[0].contains("volume=1.80"));
}

#[test]
fn the_loop_runs_only_with_both_ends() {
    let mut world = loaded(LOCAL_30S);
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::SetLoopStart(2_000));
    assert_eq!(options(&world, mark, "ab-loop-a"), Vec::<String>::new());
    adjust(&mut world, AdjustCommand::SetLoopEnd(8_000));
    assert_eq!(options(&world, mark, "ab-loop-a"), ["2.000"]);
    assert_eq!(options(&world, mark, "ab-loop-b"), ["8.000"]);
    assert_eq!(ran(&world, mark, "Seek {"), Vec::<String>::new());

    for command in [
        AdjustCommand::SetLoopEnd(2_000),
        AdjustCommand::SetLoopStart(9_000),
        AdjustCommand::SetLoopEnd(31_000),
    ] {
        assert!(world
            .core
            .command(world.now, Command::Adjust(command))
            .is_err());
    }
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::ClearLoop);
    assert_eq!(options(&world, mark, "ab-loop-a"), ["no"]);
    assert_eq!(options(&world, mark, "ab-loop-b"), ["no"]);
    assert!(world
        .core
        .command(world.now, Command::Adjust(AdjustCommand::SetLoopEnd(8_000)))
        .is_err());
}

#[test]
fn a_loop_end_behind_the_position_starts_the_loop() {
    let mut world = loaded(LOCAL_30S);
    world.play(9_000);
    adjust(&mut world, AdjustCommand::SetLoopStart(1_000));
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::SetLoopEnd(5_000));
    let seeks = ran(&world, mark, "Seek {");
    let wanted = format!("{:?}", SeekTarget::Absolute(1_000));
    assert!(seeks.len() == 1 && seeks[0].contains(&wanted), "{seeks:?}");
}

#[test]
fn the_loop_ends_with_the_file_and_stays_over_a_retry_and_a_reload() {
    let mut world = loaded(PROXY_90S);
    adjust(&mut world, AdjustCommand::SetLoopStart(2_000));
    adjust(&mut world, AdjustCommand::SetLoopEnd(8_000));
    world.must(Command::Retry);
    world.settle_all();
    world.sources.generation += 1;
    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();
    assert_eq!(world.core.state().ab_loop.end_ms, Some(8_000));

    let mark = world.log.len();
    world.must(Command::Next);
    world.settle_all();
    world.play(500);
    assert_eq!(world.core.state().ab_loop, Default::default());
    assert_eq!(options(&world, mark, "ab-loop-a"), ["no"]);
    assert_eq!(options(&world, mark, "ab-loop-b"), ["no"]);
}

/// Loaded with a loop from 2 s to 8 s, playing at about `position`.
fn looping(source: u32, position: u64) -> World {
    let mut world = loaded(source);
    adjust(&mut world, AdjustCommand::SetLoopStart(2_000));
    adjust(&mut world, AdjustCommand::SetLoopEnd(8_000));
    // `loaded` and the two changes have played 1.4 s already.
    let now = world.core.state().position_ms;
    world.play(position - now);
    world
}

fn seek_to(position: u64) -> String {
    format!("{:?}", SeekTarget::Absolute(position))
}

#[test]
fn taking_the_loop_end_away_close_to_it_seeks_in_place() {
    for command in [AdjustCommand::ClearLoop, AdjustCommand::SetLoopEnd(20_000)] {
        for paused in [false, true] {
            let mut world = looping(PROXY_90S, 7_500);
            if paused {
                world.must(Command::Pause);
                world.settle_all();
            }
            let position = world.core.state().position_ms;
            let mark = world.log.len();
            world.must(Command::Adjust(command.clone()));
            world.settle_all();
            let seeks = ran(&world, mark, "Seek {");
            assert!(
                seeks.len() == 1 && seeks[0].contains(&seek_to(position)),
                "{command:?} {paused}: {position} {seeks:?}"
            );
            // The end point goes first.
            let first = |what: &str| world.log[mark..].iter().position(|l| l.contains(what));
            assert!(first("name: \"ab-loop-b\"") < first("Seek {"));
            world.play(1_000);
            let state = world.core.state();
            assert_eq!(state.paused, paused);
            assert!(state.error.is_none());
        }
    }
}

#[test]
fn taking_the_loop_end_away_far_from_it_does_not_seek() {
    for command in [AdjustCommand::ClearLoop, AdjustCommand::SetLoopEnd(20_000)] {
        let mut world = looping(PROXY_90S, 5_000);
        let mark = world.log.len();
        adjust(&mut world, command);
        assert_eq!(ran(&world, mark, "Seek {"), Vec::<String>::new());
    }
    // Past the end after a seek, the loop holds nothing back.
    let mut world = looping(PROXY_90S, 5_000);
    world.must(Command::SeekTo {
        position_ms: 30_000,
        mode: SeekMode::Exact,
    });
    world.settle_all();
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::ClearLoop);
    assert_eq!(ran(&world, mark, "Seek {"), Vec::<String>::new());
}

#[test]
fn a_faster_playback_counts_as_close_from_further_away() {
    let mut world = looping(PROXY_90S, 5_000);
    world.must(Command::SetSpeed(4.0));
    world.settle_all();
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::ClearLoop);
    assert_eq!(ran(&world, mark, "Seek {").len(), 1);
}

fn saved_since(world: &World, mark: usize, position: u64) -> bool {
    let wanted = format!("position_ms: {position},");
    world.log[mark..]
        .iter()
        .any(|line| line.contains("-> Save") && line.contains(&wanted))
}

#[test]
fn a_frame_step_pauses_first_and_its_position_is_saved() {
    let mut world = loaded(LOCAL_30S);
    world.play(5_000);
    for backward in [false, true] {
        let mark = world.log.len();
        adjust(&mut world, AdjustCommand::StepFrame { backward });
        world.play(500);
        let state = world.core.state();
        assert!(state.paused && !state.seeking);
        assert!(saved_since(&world, mark, state.position_ms), "{backward}");
    }
    let log = &world.log;
    let first = |what: &str| log.iter().position(|line| line.contains(what)).unwrap();
    assert!(first("player ran SetPaused(true)") < first("player ran Run([\"frame-step\"])"));
}

#[test]
fn a_subtitle_step_needs_a_subtitle_and_saves_where_it_lands() {
    let mut world = loaded(LOCAL_30S);
    world.play(5_000);
    world.must(Command::SelectSubtitle(None));
    world.settle_all();
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::StepSubtitle { backward: false });
    assert_eq!(ran(&world, mark, "sub-seek"), Vec::<String>::new());

    world.must(Command::SelectSubtitle(Some(1)));
    world.must(Command::Pause);
    world.settle_all();
    let before = world.core.state().position_ms;
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::StepSubtitle { backward: false });
    world.play(500);
    let state = world.core.state();
    assert_eq!(state.position_ms, before + 2_000);
    assert!(state.paused && !state.seeking);
    assert!(saved_since(&world, mark, state.position_ms));
}

#[test]
fn steps_need_a_loaded_file() {
    let mut world = world();
    let step = Command::Adjust(AdjustCommand::StepFrame { backward: false });
    assert!(world.core.command(world.now, step).is_err());
    let start = Command::Adjust(AdjustCommand::SetLoopStart(0));
    assert!(world.core.command(world.now, start).is_err());
    // Settings need no file.
    adjust(&mut world, brightness(10));
    assert_eq!(options(&world, 0, "brightness"), ["10"]);
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
}

#[test]
fn an_embedded_subtitle_is_read_further_ahead() {
    let mut world = loaded(LOCAL_30S);
    world.must(Command::SelectSubtitle(None));
    world.settle_all();
    let mark = world.log.len();
    world.must(Command::SelectSubtitle(Some(1)));
    world.settle_all();
    assert_eq!(options(&world, mark, "demuxer-readahead-secs"), ["30"]);
    let mark = world.log.len();
    world.must(Command::SelectSubtitle(None));
    world.settle_all();
    assert_eq!(options(&world, mark, "demuxer-readahead-secs"), ["1"]);
}

#[test]
fn the_subtitle_placement_is_sent_without_a_load_and_stays() {
    let placement = SubtitlePlacement {
        below_picture: true,
        scale_percent: 200,
        ..Default::default()
    };
    let mut world = loaded(PROXY_90S);
    world.must(Command::Pause);
    world.settle_all();
    let mark = world.log.len();
    adjust(&mut world, AdjustCommand::SubtitlePlacement(placement));
    assert_eq!(options(&world, mark, "video-align-y"), ["-1"]);
    assert_eq!(options(&world, mark, "sub-scale"), ["2.00"]);
    assert_eq!(ran(&world, mark, "Load"), Vec::<String>::new());

    let mark = world.log.len();
    for command in [Command::Retry, Command::Next] {
        world.must(command);
        world.settle_all();
        world.play(500);
        assert_eq!(world.core.state().subtitle_placement, placement);
    }
    // The player keeps its options, so nothing is sent back.
    assert_eq!(options(&world, mark, "video-align-y"), Vec::<String>::new());

    let out_of_range = AdjustCommand::SubtitlePlacement(SubtitlePlacement {
        scale_percent: 401,
        ..placement
    });
    assert!(world
        .core
        .command(world.now, Command::Adjust(out_of_range))
        .is_err());
}

const HUGE: (u32, u32, f64) = (7680, 4320, 120.0);
const ORDINARY: (u32, u32, f64) = (3840, 2160, 60.0);

fn sized(size: (u32, u32, f64), source: u32) -> World {
    let mut world = world();
    world.player.size = Some(size);
    world.open_queue(&[("a", source), ("b", source)], StartAt::Beginning);
    world.settle_all();
    world.play(1_000);
    world
}

/// The light options written since `mark`, as `name=value`.
fn light(world: &World, mark: usize) -> Vec<String> {
    velox_player::LIGHT_RENDERING
        .iter()
        .flat_map(|(name, _)| {
            options(world, mark, &format!("file-local-options/{name}"))
                .into_iter()
                .map(move |value| format!("{name}={value}"))
        })
        .collect()
}

fn all_light() -> Vec<String> {
    velox_player::LIGHT_RENDERING
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect()
}

#[test]
fn a_huge_video_renders_light_once_per_load() {
    let mut world = sized(HUGE, LOCAL_30S);
    assert_eq!(light(&world, 0), all_light());
    let mark = world.log.len();
    world.must(Command::SeekTo {
        position_ms: 9_000,
        mode: SeekMode::Exact,
    });
    adjust(&mut world, brightness(5));
    world.play(1_000);
    assert_eq!(light(&world, mark), Vec::<String>::new());
}

#[test]
fn an_ordinary_video_and_sound_alone_write_nothing() {
    assert_eq!(light(&sized(ORDINARY, LOCAL_30S), 0), Vec::<String>::new());
    // No size: nothing to draw.
    assert_eq!(light(&loaded(LOCAL_30S), 0), Vec::<String>::new());
    let mut world = world();
    world.player.size = Some(HUGE);
    world.must(Command::SetVideoEnabled(false));
    world.open_queue(&[("a", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    assert_eq!(light(&world, 0), Vec::<String>::new());
}

#[test]
fn every_load_decides_again() {
    let mut world = sized(HUGE, LOCAL_30S);
    let mark = world.log.len();
    world.player.size = Some(ORDINARY);
    world.must(Command::Next);
    world.settle_all();
    assert_eq!(light(&world, mark), Vec::<String>::new());
    let mark = world.log.len();
    world.player.size = Some(HUGE);
    world.must(Command::Previous);
    world.settle_all();
    assert_eq!(light(&world, mark), all_light());
}

#[test]
fn a_reload_and_a_reopen_write_again() {
    let mut world = sized(HUGE, PROXY_90S);
    let mark = world.log.len();
    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();
    world.play(1_000);
    assert_eq!(light(&world, mark), all_light());
    let mark = world.log.len();
    world
        .player
        .end_file(velox_player::EndFileReason::Error, -13);
    world.settle_all();
    world.must(Command::Retry);
    world.settle_all();
    world.play(1_000);
    assert_eq!(light(&world, mark), all_light());
}

#[test]
fn a_peak_setting_changed_meanwhile_is_written_with_the_next_file() {
    let mut world = world();
    world.core.config.platform = velox_player::PlayerPlatform::Macos;
    world.player.size = Some(HUGE);
    world.open_queue(&[("a", LOCAL_30S), ("b", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    let mark = world.log.len();
    adjust(
        &mut world,
        AdjustCommand::Picture(PictureSettings {
            hdr_passthrough: false,
            ..Default::default()
        }),
    );
    assert_eq!(
        options(&world, mark, "target-colorspace-hint"),
        vec!["no".to_string()]
    );
    // The end of this file would put the old value back over it.
    assert_eq!(
        options(&world, mark, "hdr-compute-peak"),
        Vec::<String>::new()
    );
    world.player.size = Some(ORDINARY);
    world.must(Command::Next);
    world.settle_all();
    assert_eq!(
        options(&world, mark, "hdr-compute-peak"),
        vec!["yes".to_string()]
    );
}
