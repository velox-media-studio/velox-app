//! Pure rules for companion subtitles: ranking, automatic selection, and the
//! automatic download budget. Shared by the old session and the new core.

use crate::subtitles::{
    is_subtitle_folder_name, language_rank, match_companion_subtitles_limited, preferred_language,
    split_relative_path, CompanionEntry, SkipReason, SkippedCompanionSubtitle, SubtitleTagInfo,
    MAX_AUTO_BITMAP_SUBTITLE_BYTES, MAX_BITMAP_SUBTITLE_BYTES, MAX_NETWORK_TEXT_SUBTITLE_BYTES,
    MAX_SUBTITLE_PAIR_BYTES,
};

/// What ranking needs to know about one subtitle.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Facts<'a> {
    pub language: Option<&'a str>,
    pub same_name_without_language: bool,
    pub forced: bool,
    pub default: bool,
    /// ASS and SSA carry their own styling; plain text formats do not.
    pub styled: bool,
    pub sort_name: &'a str,
}

/// The embedded subtitle track the player selected.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Embedded<'a> {
    pub language: Option<&'a str>,
    pub styled: bool,
}

/// Whether a file name or codec name stands for a styled subtitle format.
pub(crate) fn is_styled(name: &str) -> bool {
    let kind = name.rsplit('.').next().unwrap_or(name);
    kind.eq_ignore_ascii_case("ass") || kind.eq_ignore_ascii_case("ssa")
}

fn companion_rank(
    language: Option<&str>,
    same_name_without_language: bool,
    preferences: &[String],
) -> Option<(usize, u8, u8)> {
    if preferences.is_empty() {
        (language.is_none() && same_name_without_language).then_some((0, 2, 1))
    } else {
        language_rank(language, same_name_without_language, preferences)
    }
}

/// Styling only decides between subtitles once a language is wanted.
fn styled_wins(facts: Facts<'_>, preferences: &[String]) -> bool {
    facts.styled && !preferences.is_empty()
}

/// Sort key: preferred languages first, then forced tags, styling, default
/// tags and name.
pub(crate) fn sort_key(
    facts: Facts<'_>,
    preferences: &[String],
) -> (u8, usize, u8, u8, u8, u8, u8, String) {
    let (ranked, index, quality, fallback) = match companion_rank(
        facts.language,
        facts.same_name_without_language,
        preferences,
    ) {
        Some((index, quality, fallback)) => (0u8, index, quality, fallback),
        None => (1u8, usize::MAX, u8::MAX, u8::MAX),
    };
    (
        ranked,
        index,
        quality,
        fallback,
        facts.forced as u8,
        (!styled_wins(facts, preferences)) as u8,
        (!facts.default) as u8,
        facts.sort_name.to_string(),
    )
}

/// Picks the subtitle to select automatically, or `None` to keep what the
/// player chose. `embedded` is the selected embedded track: it stays when it is
/// in a wanted language that no file puts earlier, and it is styled where the
/// file is plain text.
pub(crate) fn pick_automatic<'a>(
    candidates: impl IntoIterator<Item = (usize, Facts<'a>)>,
    embedded: Option<Embedded<'_>>,
    preferences: &[String],
) -> Option<usize> {
    let embedded_rank = if preferences.is_empty() {
        None
    } else {
        language_rank(embedded.and_then(|e| e.language), false, preferences)
    };
    candidates
        .into_iter()
        .filter(|(_, facts)| !facts.forced)
        .filter_map(|(index, facts)| {
            let rank = companion_rank(
                facts.language,
                facts.same_name_without_language,
                preferences,
            )?;
            let keeps_styling = !facts.styled
                && embedded.is_some_and(|track| track.styled)
                && embedded_rank.is_some_and(|(language, ..)| language <= rank.0);
            if keeps_styling || embedded_rank.is_some_and(|embedded| rank > embedded) {
                return None;
            }
            let plain = !styled_wins(facts, preferences);
            Some((
                (rank, plain, !facts.default, facts.sort_name.to_string()),
                index,
            ))
        })
        .min()
        .map(|(_, index)| index)
}

/// A remote companion subtitle in download order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteCandidate {
    pub path: String,
    /// Lower-case file name.
    pub sort_name: String,
    pub tags: SubtitleTagInfo,
    pub same_name_without_language: bool,
    pub size: Option<u64>,
    eligible_auto: bool,
    preferred: bool,
    bitmap: bool,
}

impl RemoteCandidate {
    pub fn facts(&self) -> Facts<'_> {
        Facts {
            language: self.tags.language.as_deref(),
            same_name_without_language: self.same_name_without_language,
            forced: self.tags.forced,
            default: self.tags.default,
            styled: is_styled(&self.sort_name),
            sort_name: &self.sort_name,
        }
    }

    /// Largest size a download of this subtitle may have.
    pub fn size_limit(&self) -> u64 {
        if is_index(&self.path) {
            MAX_SUBTITLE_PAIR_BYTES
        } else if self.bitmap {
            MAX_BITMAP_SUBTITLE_BYTES
        } else {
            MAX_NETWORK_TEXT_SUBTITLE_BYTES
        }
    }

    /// Entry shown when this subtitle was not downloaded by itself.
    pub fn skipped(&self, reason: SkipReason) -> SkippedCompanionSubtitle {
        let title = if self.tags.description.trim().is_empty() {
            stem(split_relative_path(&self.path).1).to_string()
        } else {
            self.tags.description.clone()
        };
        SkippedCompanionSubtitle {
            path: self.path.clone(),
            title,
            language: self.tags.language.clone(),
            size_bytes: self.size,
            reason,
        }
    }
}

pub(crate) fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

pub(crate) fn extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some(ext)
}

/// Path of the bitmap file belonging to an index file, as it appears in the
/// listing.
pub(crate) fn pair_path(entries: &[CompanionEntry], path: &str) -> Option<String> {
    let (parent, name) = split_relative_path(path);
    let stem = stem(name).to_lowercase();
    let target = if parent.is_empty() {
        format!("{stem}.sub")
    } else {
        format!("{}/{stem}.sub", parent.to_lowercase())
    };
    entries
        .iter()
        .find(|entry| !entry.is_dir && entry.path.to_lowercase() == target)
        .map(|entry| entry.path.clone())
}

pub(crate) fn is_index(path: &str) -> bool {
    extension(split_relative_path(path).1).is_some_and(|ext| ext.eq_ignore_ascii_case("idx"))
}

fn remote_size(entries: &[CompanionEntry], path: &str) -> Option<u64> {
    let size_of = |path: &str| {
        entries
            .iter()
            .find(|entry| !entry.is_dir && entry.path.eq_ignore_ascii_case(path))
            .and_then(|entry| entry.size)
    };
    let own = size_of(path)?;
    if is_index(path) {
        return Some(own.saturating_add(size_of(&pair_path(entries, path)?)?));
    }
    Some(own)
}

/// Matches a listing against the video and returns candidates best first.
pub(crate) fn rank_remote(
    video_filename: &str,
    entries: &[CompanionEntry],
    preferences: &[String],
    limit: usize,
) -> Vec<RemoteCandidate> {
    let video = split_relative_path(video_filename).1;
    let video_stem = stem(video).to_lowercase();
    let mut candidates: Vec<RemoteCandidate> =
        match_companion_subtitles_limited(video, entries, usize::MAX)
            .into_iter()
            .map(|found| {
                let name = split_relative_path(&found.path).1;
                let language = found.tags.language.as_deref();
                let same_name = language.is_none() && stem(name).to_lowercase() == video_stem;
                RemoteCandidate {
                    sort_name: name.to_lowercase(),
                    same_name_without_language: same_name,
                    size: remote_size(entries, &found.path),
                    eligible_auto: !found.tags.forced
                        && companion_rank(language, same_name, preferences).is_some(),
                    preferred: preferred_language(language, preferences),
                    bitmap: extension(name)
                        .is_some_and(|ext| matches!(&*ext.to_ascii_lowercase(), "sup" | "idx")),
                    path: found.path,
                    tags: found.tags,
                }
            })
            .collect();
    candidates.sort_by_cached_key(|candidate| {
        (
            sort_key(candidate.facts(), preferences),
            candidate.path.clone(),
        )
    });
    candidates.truncate(limit);
    candidates
}

/// What to do with the next candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fetch {
    AlreadyHave,
    Skip(SkipReason),
    Download {
        /// Compete for automatic selection.
        auto: bool,
        byte_cap: Option<u64>,
    },
}

/// Automatic download budget of one video.
#[derive(Debug, Clone, Default)]
pub(crate) struct Budget {
    auto_claimed: bool,
    bitmap_bytes: u64,
}

impl Budget {
    /// Counts a bitmap subtitle that is already in the cache.
    pub fn count_cached(&mut self, candidate: &RemoteCandidate) {
        if candidate.bitmap {
            self.bitmap_bytes = self
                .bitmap_bytes
                .saturating_add(candidate.size.unwrap_or(0));
        }
    }

    pub fn decide(&mut self, candidate: &RemoteCandidate, have: bool) -> Fetch {
        let auto = candidate.eligible_auto && !self.auto_claimed;
        if have {
            self.auto_claimed |= candidate.eligible_auto;
            return Fetch::AlreadyHave;
        }
        let limit = candidate.size_limit();
        if candidate.size.is_some_and(|size| size > limit) {
            return Fetch::Skip(SkipReason::TooLarge);
        }
        if !candidate.bitmap {
            return Fetch::Download {
                auto,
                byte_cap: Some(limit),
            };
        }
        let left = MAX_AUTO_BITMAP_SUBTITLE_BYTES.saturating_sub(self.bitmap_bytes);
        if !(auto || candidate.preferred) {
            return Fetch::Skip(SkipReason::LanguageNotPreferred);
        }
        if left == 0 || candidate.size.is_some_and(|size| size > left) {
            return Fetch::Skip(SkipReason::OverDownloadLimit);
        }
        Fetch::Download {
            auto,
            byte_cap: Some(left.min(limit)),
        }
    }

    pub fn downloaded(&mut self, candidate: &RemoteCandidate, auto: bool, bytes: u64) {
        if candidate.bitmap {
            let used = candidate.size.unwrap_or(bytes);
            self.bitmap_bytes = self.bitmap_bytes.saturating_add(used);
        }
        self.auto_claimed |= auto;
    }

    /// A failed bitmap download of unknown size probably hit the cap, so the
    /// user can still ask for it.
    pub fn offer_after_failure(candidate: &RemoteCandidate) -> bool {
        candidate.bitmap && candidate.size.is_none()
    }
}

/// Subtitle folders next to the video.
pub(crate) fn subtitle_dirs(root: &[CompanionEntry]) -> Vec<String> {
    root.iter()
        .filter(|entry| entry.is_dir && !entry.path.contains('/'))
        .filter(|entry| is_subtitle_folder_name(&entry.path))
        .map(|entry| entry.path.clone())
        .collect()
}

/// Folders named after the video inside a subtitle folder.
pub(crate) fn nested_dirs(children: &[CompanionEntry], video_filename: &str) -> Vec<String> {
    let video = split_relative_path(video_filename).1.to_lowercase();
    let video_stem = stem(&video);
    children
        .iter()
        .filter(|entry| entry.is_dir)
        .filter(|entry| {
            let name = split_relative_path(&entry.path).1.to_lowercase();
            name == video_stem || name == video
        })
        .map(|entry| entry.path.clone())
        .collect()
}

#[cfg(test)]
mod choice_tests {
    use super::*;
    use crate::subtitles::normalize_language_preference;

    const SYSTEM: [&str; 2] = ["zh-Hans-SG", "en-SG"];

    fn preferences(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn file(name: &'static str, language: Option<&'static str>) -> Facts<'static> {
        Facts {
            language,
            same_name_without_language: language.is_none(),
            forced: false,
            default: false,
            styled: is_styled(name),
            sort_name: name,
        }
    }

    fn pick(
        files: &[Facts<'static>],
        embedded: Option<(Option<&str>, bool)>,
        wanted: &[&str],
    ) -> Option<&'static str> {
        let candidates = files.iter().enumerate().map(|(i, f)| (i, *f));
        let embedded = embedded.map(|(language, styled)| Embedded { language, styled });
        pick_automatic(candidates, embedded, &preferences(wanted)).map(|i| files[i].sort_name)
    }

    #[test]
    fn system_language_forms_keep_their_language_and_script() {
        for (given, wanted) in [
            ("zh-Hans-SG", "zh-hans"),
            ("zh-Hans-CN", "zh-hans"),
            ("zh-CN", "zh-hans"),
            ("zh_CN.UTF-8", "zh-hans"),
            ("zh-SG", "zh-hans"),
            ("zh-Hant-TW", "zh-hant"),
            ("zh-Hant-CN", "zh-hant"),
            ("zh-TW", "zh-hant"),
            ("zh-HK", "zh-hant"),
            ("zh", "zh"),
            ("chi", "zh"),
            ("zho", "zh"),
            ("jpn", "ja"),
            ("pt-BR", "pt"),
            ("en-SG", "en"),
            ("ca-ES", "ca"),
            ("id-ID", "id"),
            ("ind", "id"),
            ("hi-IN", "hi"),
            ("hin", "hi"),
        ] {
            assert_eq!(normalize_language_preference(given), wanted, "{given}");
        }
    }

    #[test]
    fn a_tagged_file_in_the_system_language_is_picked() {
        for name in ["movie.chs.ass", "movie.sc.ass"] {
            let files = [file(name, Some("zh-Hans"))];
            assert_eq!(pick(&files, None, &SYSTEM), Some(name));
        }
        let traditional = [file("movie.cht.ass", Some("zh-Hant"))];
        assert_eq!(pick(&traditional, None, &SYSTEM), None);
    }

    #[test]
    fn a_styled_file_is_preferred_to_plain_text_in_the_same_language() {
        let mut plain = file("movie.chs.srt", Some("zh-Hans"));
        plain.default = true;
        let styled = file("movie.chs.ssa", Some("zh-Hans"));
        let files = [plain, styled];
        assert_eq!(pick(&files, None, &SYSTEM), Some("movie.chs.ssa"));
        let wanted = preferences(&SYSTEM);
        assert!(sort_key(styled, &wanted) < sort_key(plain, &wanted));
    }

    #[test]
    fn a_more_exact_language_still_comes_before_styling() {
        let files = [
            file("movie.zh.ass", Some("zh")),
            file("movie.chs.srt", Some("zh-Hans")),
        ];
        assert_eq!(pick(&files, None, &SYSTEM), Some("movie.chs.srt"));
    }

    #[test]
    fn a_styled_embedded_track_keeps_its_place_over_plain_text() {
        let tagged = [file("movie.chs.srt", Some("zh-Hans"))];
        let same_name = [file("movie.srt", None)];
        for language in ["zh", "zh-hans"] {
            let embedded = Some((Some(language), true));
            assert_eq!(pick(&tagged, embedded, &SYSTEM), None, "{language}");
            assert_eq!(pick(&same_name, embedded, &SYSTEM), None, "{language}");
        }
    }

    #[test]
    fn an_external_file_wins_when_the_embedded_track_is_no_better() {
        let plain = [file("movie.chs.srt", Some("zh-Hans"))];
        let chosen = Some("movie.chs.srt");
        // Another language, a later one, no tag, and plain embedded text.
        assert_eq!(pick(&plain, Some((Some("fr"), true)), &SYSTEM), chosen);
        assert_eq!(pick(&plain, Some((Some("en"), true)), &SYSTEM), chosen);
        assert_eq!(pick(&plain, Some((None, true)), &SYSTEM), chosen);
        assert_eq!(pick(&plain, Some((Some("zh"), false)), &SYSTEM), chosen);
        let styled = [file("movie.chs.ass", Some("zh-Hans"))];
        let embedded = Some((Some("zh"), true));
        assert_eq!(pick(&styled, embedded, &SYSTEM), Some("movie.chs.ass"));
    }

    #[test]
    fn without_preferences_nothing_changes() {
        let files = [file("movie.ssa", None), file("movie.srt", None)];
        assert_eq!(pick(&files, None, &[]), Some("movie.srt"));
        let plain = [file("movie.srt", None)];
        assert_eq!(
            pick(&plain, Some((Some("zh"), true)), &[]),
            Some("movie.srt")
        );
    }
}
