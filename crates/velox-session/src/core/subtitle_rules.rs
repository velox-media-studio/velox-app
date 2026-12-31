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
    pub sort_name: &'a str,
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

/// Sort key: preferred languages first, then forced and default tags, then name.
pub(crate) fn sort_key(
    facts: Facts<'_>,
    preferences: &[String],
) -> (u8, usize, u8, u8, u8, u8, String) {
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
        (!facts.default) as u8,
        facts.sort_name.to_string(),
    )
}

/// Picks the subtitle to select automatically, or `None` to keep what the
/// player chose. `embedded_language` belongs to the selected embedded track.
pub(crate) fn pick_automatic<'a>(
    candidates: impl IntoIterator<Item = (usize, Facts<'a>)>,
    embedded_language: Option<&str>,
    preferences: &[String],
) -> Option<usize> {
    let embedded_rank = if preferences.is_empty() {
        None
    } else {
        language_rank(embedded_language, false, preferences)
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
            if embedded_rank.is_some_and(|embedded| rank > embedded) {
                return None;
            }
            Some(((rank, !facts.default, facts.sort_name.to_string()), index))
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
