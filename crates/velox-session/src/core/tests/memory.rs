//! Remembered tracks and delays, through the core.

use super::super::*;
use super::regression::world;
use super::world::World;
use crate::session::StartAt;
use velox_model::tracks::{TrackChoice, TrackChoices, TrackDescription, TrackSlot};
use velox_player::{SubtitleRole, TrackType};

// Sources of the fake world. Every file of it has audio 1 (en) and 2 (ja), and
// subtitles 1 (en) and 2 (ja).
const LOCAL_30S: u32 = 0;
const PROXY_90S: u32 = 1;

fn open() -> World {
    let mut world = world();
    world.faults = false;
    world.open_queue(&[("a", PROXY_90S), ("b", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    world
}

fn next(world: &mut World) {
    world.must(Command::Next);
    world.settle_all();
}

/// The selected track of a kind, in the player itself.
fn selected(world: &World, kind: TrackType, role: SubtitleRole) -> Option<i64> {
    let file = world.player.file.as_ref().expect("a file");
    file.tracks
        .iter()
        .find(|track| {
            track.track_type == kind
                && track.is_selected
                && track.subtitle_role.unwrap_or(SubtitleRole::Primary) == role
        })
        .map(|track| track.id)
}

fn audio(world: &World) -> Option<i64> {
    selected(world, TrackType::Audio, SubtitleRole::Primary)
}

fn subtitle(world: &World) -> Option<i64> {
    selected(world, TrackType::Subtitle, SubtitleRole::Primary)
}

fn second(world: &World) -> Option<i64> {
    selected(world, TrackType::Subtitle, SubtitleRole::Secondary)
}

fn in_language(language: &str) -> Option<TrackChoice> {
    Some(TrackChoice::Track(TrackDescription {
        language: Some(language.into()),
        ..TrackDescription::default()
    }))
}

#[test]
fn what_the_user_picks_is_saved_and_what_is_automatic_is_not() {
    let mut world = open();
    assert_eq!(world.writes, []);

    world.must(Command::SelectAudio(2));
    world.settle_all();

    let [TrackWrite::Choice(TrackSlot::Audio, TrackChoice::Track(saved))] = &world.writes[..]
    else {
        panic!("{:?}", world.writes);
    };
    assert_eq!(saved.language.as_deref(), Some("ja"));
    assert_eq!(saved.track_id, 2);
    assert_eq!((saved.ordinal, saved.count), (1, 2));
    world.end();
}

#[test]
fn the_next_item_follows_without_saving_again() {
    let mut world = open();
    world.must(Command::SelectAudio(2));
    world.must(Command::SelectSubtitle(Some(2)));
    world.settle_all();
    let saved = world.writes.len();

    next(&mut world);

    assert_eq!((audio(&world), subtitle(&world)), (Some(2), Some(2)));
    let state = world.core.state();
    assert_eq!(
        state.queue.and_then(|q| q.current_key).as_deref(),
        Some("b")
    );
    assert_eq!(world.writes.len(), saved);
    world.end();
}

#[test]
fn another_file_opened_later_follows() {
    let mut world = open();
    world.must(Command::SelectAudio(2));
    world.settle_all();
    world.open_queue(&[("other-version", LOCAL_30S)], StartAt::Beginning);
    world.settle_all();
    assert_eq!(audio(&world), Some(2));
    world.end();
}

#[test]
fn subtitles_switched_off_stay_off_from_the_load_on() {
    let mut world = open();
    world.must(Command::SelectSubtitle(Some(1)));
    world.must(Command::SelectSubtitle(None));
    world.settle_all();
    assert_eq!(world.choices.subtitle, Some(TrackChoice::Off));

    next(&mut world);

    let params = &world.player.file.as_ref().expect("a file").params;
    assert_eq!(params.subtitle, LoadTrack::Off);
    assert_eq!(subtitle(&world), None);
    world.end();
}

#[test]
fn the_second_subtitle_comes_back() {
    let mut world = open();
    world.must(Command::SelectSubtitle(Some(2)));
    world.must(Command::SelectSecondarySubtitle(Some(1)));
    world.settle_all();

    next(&mut world);

    assert_eq!((subtitle(&world), second(&world)), (Some(2), Some(1)));
    world.end();
}

#[test]
fn two_choices_of_one_subtitle_keep_the_main_one() {
    let mut world = open();
    world.choices.subtitle = in_language("ja");
    world.choices.secondary = in_language("ja");
    next(&mut world);
    assert_eq!((subtitle(&world), second(&world)), (Some(2), None));
    world.end();
}

#[test]
fn a_language_that_is_not_there_is_as_if_nothing_was_remembered() {
    let mut plain = open();
    next(&mut plain);

    let mut world = open();
    world.choices.audio = in_language("fr");
    world.choices.subtitle = in_language("fr");
    next(&mut world);

    assert_eq!(audio(&world), audio(&plain));
    assert_eq!(subtitle(&world), subtitle(&plain));
    assert_eq!(world.writes, []);
    plain.end();
    world.end();
}

#[test]
fn a_reload_keeps_what_is_selected() {
    let mut world = open();
    world.must(Command::SelectAudio(1));
    world.must(Command::SelectSubtitle(Some(1)));
    world.settle_all();
    // What is kept changes elsewhere; the file playing does not.
    world.choices.audio = in_language("ja");
    world.choices.subtitle = in_language("ja");

    world.feed(Input::ProxyRebound).expect("rebound");
    world.settle_all();

    assert_eq!((audio(&world), subtitle(&world)), (Some(1), Some(1)));
    world.end();
}

#[test]
fn switched_off_it_neither_saves_nor_uses() {
    let mut world = world();
    world.faults = false;
    let config = PlayerConfig {
        remember_tracks: false,
        ..PlayerConfig::default()
    };
    world.must(Command::UpdateConfig(Box::new(config)));
    world.choices.audio = in_language("ja");
    let kept: TrackChoices = world.choices.clone();
    world.open_queue(&[("a", PROXY_90S)], StartAt::Beginning);
    world.settle_all();
    // The automatic selection, not the Japanese track kept.
    assert_eq!(audio(&world), Some(1));

    world.must(Command::SelectAudio(1));
    world.must(Command::SetAudioDelay(100));
    world.settle_all();

    assert_eq!(world.writes, []);
    assert_eq!(world.choices, kept);

    // Asking to forget still does.
    world.must(Command::ForgetTrackChoices);
    world.settle_all();
    assert_eq!(world.writes, [TrackWrite::Forget]);
    world.end();
}

#[test]
fn delays_come_back_with_their_file() {
    let mut world = open();
    world.must(Command::SetAudioDelay(250));
    world.must(Command::SetSubtitleDelay(-500));
    world.settle_all();

    next(&mut world);
    let state = world.core.state();
    assert_eq!((state.audio_delay_ms, state.subtitle_delay_ms), (0, 0));

    world.must(Command::Previous);
    world.settle_all();
    let state = world.core.state();
    assert_eq!((state.audio_delay_ms, state.subtitle_delay_ms), (250, -500));
    let params = &world.player.file.as_ref().expect("a file").params;
    assert_eq!(
        (params.audio_delay_ms, params.subtitle_delay_ms),
        (250, -500)
    );

    world.must(Command::SetAudioDelay(0));
    world.settle_all();
    assert_eq!(world.writes.last(), Some(&TrackWrite::AudioDelay(0)));
    world.end();
}

#[test]
fn forgotten_choices_are_not_used_again() {
    let mut world = open();
    world.must(Command::SelectAudio(2));
    world.must(Command::ForgetTrackChoices);
    world.settle_all();
    assert!(world.choices.is_empty());
    // What plays now stays as it is.
    assert_eq!(audio(&world), Some(2));

    next(&mut world);
    // Back to the automatic selection.
    assert_eq!(audio(&world), Some(1));
    world.end();
}
