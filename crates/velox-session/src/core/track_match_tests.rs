use super::*;

type List = Vec<(i64, TrackDescription)>;

fn track(
    id: i64,
    track_type: TrackType,
    lang: Option<&str>,
    title: Option<&str>,
    codec: &str,
) -> MediaTrack {
    MediaTrack {
        id,
        track_type,
        title: title.map(str::to_string),
        lang: lang.map(str::to_string),
        codec: Some(codec.to_string()),
        codec_profile: None,
        is_default: false,
        is_forced: false,
        is_selected: false,
        is_external: false,
        external_filename: None,
        channels: None,
        channel_layout: None,
        width: None,
        height: None,
        fps: None,
        is_album_art: false,
        hearing_impaired: false,
        subtitle_role: None,
        dolby_vision_profile: None,
    }
}

fn audio(id: i64, lang: Option<&str>, title: Option<&str>) -> MediaTrack {
    track(id, TrackType::Audio, lang, title, "aac")
}

fn sub(id: i64, lang: Option<&str>, title: Option<&str>) -> MediaTrack {
    track(id, TrackType::Subtitle, lang, title, "subrip")
}

fn list(tracks: &[MediaTrack]) -> List {
    let mut list: List = tracks.iter().map(|t| (t.id, describe(t))).collect();
    place(&mut list);
    list
}

/// Subtitle files as `(language, tag)`.
fn files(entries: &[(&str, &str)]) -> List {
    let mut list: List = entries
        .iter()
        .zip(1..)
        .map(|((lang, tag), id)| {
            let mut found = describe_subtitle_file(None, Some(lang), Some("srt"), false);
            found.external_tag = Some(tag.to_string());
            (id, found)
        })
        .collect();
    place(&mut list);
    list
}

/// Chooses `id` in one file and looks for it in another.
fn carried(from: &List, id: i64, to: &List) -> Option<i64> {
    let mut wanted = from
        .iter()
        .find(|(found, _)| *found == id)
        .expect("chosen track")
        .1
        .clone();
    wanted.file_id = Some(1);
    best_match(&wanted, to, Some(2))
}

fn japanese_with_commentary() -> [MediaTrack; 2] {
    [
        audio(1, Some("jpn"), Some("Main")),
        audio(2, Some("jpn"), Some("Director commentary")),
    ]
}

#[test]
fn the_commentary_stays_the_commentary() {
    let from = list(&japanese_with_commentary());
    let to = list(&[
        audio(1, Some("jpn"), Some("Commentary")),
        audio(2, Some("jpn"), None),
    ]);
    assert_eq!(carried(&from, 2, &to), Some(1));
}

#[test]
fn the_main_track_does_not_become_the_commentary() {
    let from = list(&japanese_with_commentary());
    let to = list(&[
        audio(1, Some("jpn"), Some("Cast commentary")),
        audio(2, Some("jpn"), Some("Surround")),
    ]);
    assert_eq!(carried(&from, 1, &to), Some(2));
}

#[test]
fn japanese_and_mandarin_follow_the_language() {
    let from = list(&[audio(1, Some("jpn"), None), audio(2, Some("cmn"), None)]);
    let to = list(&[audio(1, Some("zho"), None), audio(2, Some("ja"), None)]);
    assert_eq!(carried(&from, 1, &to), Some(2));
    assert_eq!(carried(&from, 2, &to), Some(1));
}

#[test]
fn a_title_without_a_language_is_found_by_its_title() {
    let from = list(&[
        audio(1, None, Some("Stereo mix")),
        audio(2, None, Some("Room sound")),
    ]);
    let to = list(&[
        audio(1, None, Some("Room sound")),
        audio(2, None, Some("Stereo mix")),
        audio(3, None, Some("Extra")),
    ]);
    assert_eq!(carried(&from, 2, &to), Some(1));
}

#[test]
fn a_title_that_is_gone_and_another_track_count_match_nothing() {
    let from = list(&[audio(1, None, Some("Room sound"))]);
    let to = list(&[audio(1, None, None), audio(2, None, None)]);
    assert_eq!(carried(&from, 1, &to), None);
}

#[test]
fn simplified_and_traditional_files_are_told_apart() {
    let from = files(&[("zh-Hans", "chs"), ("zh-Hant", "cht")]);
    let to = files(&[("zh-Hant", "cht"), ("zh-Hans", "chs")]);
    assert_eq!(carried(&from, 1, &to), Some(2));
    assert_eq!(carried(&from, 2, &to), Some(1));
}

#[test]
fn traditional_never_stands_for_simplified() {
    let from = files(&[("zh-Hans", "chs")]);
    let to = files(&[("zh-Hant", "cht")]);
    assert_eq!(carried(&from, 1, &to), None);
}

#[test]
fn chinese_of_no_stated_script_stands_for_either() {
    let from = files(&[("zh-Hans", "chs")]);
    let to = list(&[sub(7, Some("chi"), None)]);
    assert_eq!(carried(&from, 1, &to), Some(7));
}

#[test]
fn the_same_external_tag_wins_over_another_of_the_language() {
    let from = files(&[("zh-Hans", "chs.styled")]);
    let to = files(&[("zh-Hans", "chs"), ("zh-Hans", "chs.styled")]);
    assert_eq!(carried(&from, 1, &to), Some(2));
}

#[test]
fn an_embedded_ass_track_carries_to_an_external_srt() {
    let from = list(&[track(3, TrackType::Subtitle, Some("eng"), None, "ass")]);
    let to = files(&[("fre", "fr"), ("en", "en")]);
    assert_eq!(carried(&from, 3, &to), Some(2));
}

#[test]
fn a_bitmap_track_carries_to_a_text_one() {
    let from = list(&[track(
        3,
        TrackType::Subtitle,
        Some("eng"),
        None,
        "hdmv_pgs_subtitle",
    )]);
    let to = list(&[sub(1, Some("fre"), None), sub(2, Some("eng"), None)]);
    assert_eq!(carried(&from, 3, &to), Some(2));
}

#[test]
fn the_same_kind_of_subtitle_is_preferred() {
    let from = list(&[track(1, TrackType::Subtitle, Some("eng"), None, "ass")]);
    let to = list(&[
        track(
            1,
            TrackType::Subtitle,
            Some("eng"),
            None,
            "hdmv_pgs_subtitle",
        ),
        track(2, TrackType::Subtitle, Some("eng"), None, "ssa"),
    ]);
    assert_eq!(carried(&from, 1, &to), Some(2));
}

fn full_and_forced() -> [MediaTrack; 2] {
    let mut forced = sub(2, Some("eng"), None);
    forced.is_forced = true;
    [sub(1, Some("eng"), None), forced]
}

#[test]
fn forced_stays_forced_and_full_stays_full() {
    let from = list(&full_and_forced());
    let to = list(&[
        sub(1, Some("eng"), Some("Forced")),
        sub(2, Some("eng"), None),
    ]);
    assert_eq!(carried(&from, 2, &to), Some(1));
    assert_eq!(carried(&from, 1, &to), Some(2));
}

#[test]
fn hearing_impaired_is_kept_apart() {
    let mut marked = sub(2, Some("eng"), None);
    marked.hearing_impaired = true;
    let from = list(&[sub(1, Some("eng"), None), marked]);
    let to = list(&[sub(1, Some("eng"), Some("SDH")), sub(2, Some("eng"), None)]);
    assert_eq!(carried(&from, 2, &to), Some(1));
    assert_eq!(carried(&from, 1, &to), Some(2));
}

#[test]
fn the_next_episode_lacking_the_language_matches_nothing() {
    let from = list(&[audio(1, Some("jpn"), None), audio(2, Some("eng"), None)]);
    let to = list(&[audio(1, Some("jpn"), None)]);
    assert_eq!(carried(&from, 2, &to), None);
}

#[test]
fn a_new_order_in_the_next_episode_does_not_matter() {
    let from = list(&[audio(1, Some("jpn"), None), audio(2, Some("eng"), None)]);
    let to = list(&[audio(1, Some("eng"), None), audio(2, Some("jpn"), None)]);
    assert_eq!(carried(&from, 1, &to), Some(2));
    assert_eq!(carried(&from, 2, &to), Some(1));
}

#[test]
fn the_codec_and_channels_tell_two_mixes_apart() {
    let mix = |id, codec, channels| {
        let mut mix = track(id, TrackType::Audio, Some("eng"), None, codec);
        mix.channels = Some(channels);
        mix
    };
    let from = list(&[mix(1, "aac", 2), mix(2, "truehd", 8)]);
    let to = list(&[mix(1, "flac", 8), mix(2, "aac", 2)]);
    assert_eq!(carried(&from, 2, &to), Some(1));
    assert_eq!(carried(&from, 1, &to), Some(2));
}

#[test]
fn the_place_decides_between_equals() {
    let pair = [sub(1, Some("eng"), None), sub(2, Some("eng"), None)];
    let from = list(&pair);
    assert_eq!(carried(&from, 2, &list(&pair)), Some(2));
    assert_eq!(carried(&from, 1, &list(&pair)), Some(1));
}

#[test]
fn chinese_is_spelled_in_many_ways() {
    for spelling in ["chi", "zho", "zh", "cmn"] {
        assert_eq!(language_of(Some(spelling), None).as_deref(), Some("zh"));
    }
    for spelling in ["zh-Hans", "zh_CN", "chs", "sc", "ZH-SG"] {
        assert_eq!(
            language_of(Some(spelling), None).as_deref(),
            Some("zh-hans"),
            "{spelling}"
        );
    }
    for spelling in ["zh-Hant", "zh-TW", "cht", "tc"] {
        assert_eq!(
            language_of(Some(spelling), None).as_deref(),
            Some("zh-hant"),
            "{spelling}"
        );
    }
}

#[test]
fn the_title_says_which_chinese_is_meant() {
    let script = |title| language_of(Some("chi"), Some(title));
    assert_eq!(script("简体中文").as_deref(), Some("zh-hans"));
    assert_eq!(script("繁體中文").as_deref(), Some("zh-hant"));
    assert_eq!(script("简繁").as_deref(), Some("zh"));
    assert_eq!(language_of(None, Some("简体中文")), None);
}

#[test]
fn a_track_that_names_no_language_has_none() {
    for spelling in ["", "und", "mis", "zxx"] {
        assert_eq!(language_of(Some(spelling), None), None, "{spelling:?}");
    }
}

#[test]
fn unlabelled_tracks_match_by_place_only_when_the_number_is_the_same() {
    let old = [audio(1, None, None), audio(2, None, None)];
    let from = list(&old);
    assert_eq!(carried(&from, 2, &list(&old)), Some(2));
    let three = list(&[
        audio(1, None, None),
        audio(2, None, None),
        audio(3, None, None),
    ]);
    assert_eq!(carried(&from, 2, &three), None);
}

#[test]
fn a_labelled_track_does_not_stand_for_an_unlabelled_one() {
    let from = list(&[audio(1, None, None)]);
    let to = list(&[audio(1, Some("eng"), None)]);
    assert_eq!(carried(&from, 1, &to), None);
    assert_eq!(carried(&to, 1, &from), None);
}

#[test]
fn the_very_track_of_the_same_file_wins() {
    let tracks = list(&[sub(1, Some("eng"), None), sub(2, Some("eng"), None)]);
    let mut wanted = tracks[1].1.clone();
    wanted.file_id = Some(5);
    assert_eq!(best_match(&wanted, &tracks, Some(5)), Some(2));
}

#[test]
fn a_changed_track_table_is_scored_again() {
    let before = list(&[audio(1, Some("jpn"), None), audio(2, Some("eng"), None)]);
    let mut wanted = before[1].1.clone();
    wanted.file_id = Some(5);
    let after = list(&[audio(1, Some("eng"), None), audio(2, Some("jpn"), None)]);
    assert_eq!(best_match(&wanted, &after, Some(5)), Some(1));
}

#[test]
fn a_file_tag_is_what_follows_the_video_name() {
    assert_eq!(
        file_tag("Harbor.S01E02.CHS.srt", "harbor.s01e02").as_deref(),
        Some("chs")
    );
    assert_eq!(file_tag("Harbor.srt", "harbor"), None);
    assert_eq!(
        file_tag("other.sc.ass", "harbor").as_deref(),
        Some("other.sc")
    );
}

#[test]
fn codecs_fall_into_families() {
    let family = |codec, profile| codec_family(Some(codec), profile);
    assert_eq!(family("truehd", None), TrackCodec::Lossless);
    assert_eq!(family("dts", Some("DTS-HD MA")), TrackCodec::Lossless);
    assert_eq!(family("dts", None), TrackCodec::Dts);
    assert_eq!(family("eac3", None), TrackCodec::Dolby);
    assert_eq!(family("subrip", None), TrackCodec::Text);
    assert_eq!(family("ssa", None), TrackCodec::Ass);
    assert_eq!(family("hdmv_pgs_subtitle", None), TrackCodec::Bitmap);
}

#[test]
fn the_player_is_given_every_spelling_of_a_chinese_script() {
    assert_eq!(player_languages("zh-hans"), ["zh-Hans", "chs", "sc"]);
    assert_eq!(player_languages("zh-hant"), ["zh-Hant", "cht", "tc"]);
    assert_eq!(player_languages("ja"), ["ja"]);
}
