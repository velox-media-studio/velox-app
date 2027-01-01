//! A library built without a metadata client: films and shows go in under the
//! names their files and folders give them. NFO files still come first.

use super::{make_review, ResolvedGroup};
use crate::plan::{
    display_folder_for, file_name_of, filename_stem, nfo_for_episode, nfo_has_title,
    nfo_movie_scrape, nfo_show_scrape, resolve_numbering, GroupFile, MatchGroup,
};
use velox_metadata::{
    folder_film_title, is_capture_folder, is_capture_stem, is_descriptive_title, is_dvd_stem,
    is_number_title, NfoRootKind, Numbering, TitleOrigin,
};
use velox_model::library::{ReviewReason, ReviewTarget, ShowFile};
use velox_storage::{GroupLinkWrite as GroupWrite, ShowByName};

pub(super) fn resolve_by_name(group: &MatchGroup, now: i64) -> ResolvedGroup {
    let pending: Vec<&GroupFile> = group.files.iter().filter(|item| item.is_pending).collect();
    let Some(first) = pending.first() else {
        return ResolvedGroup::default();
    };
    let from_nfo = nfo_has_title(group.nfo.as_ref());
    // Phone albums and home videos are not films, whatever they are called.
    if !from_nfo && !first.show_rule && is_capture_folder(&first.file.folder) {
        return unrecognized(group, now);
    }
    if is_show(group, &pending) {
        let title = if from_nfo {
            Some((group.display_title.clone(), group.year))
        } else {
            name_title(group, first)
        };
        match title {
            Some((title, year)) => link_show(group, &pending, title, year, now),
            None => unrecognized(group, now),
        }
    } else {
        let title = if from_nfo {
            Some((group.display_title.clone(), group.year))
        } else {
            name_title(group, first).or_else(|| folder_title(group, first))
        };
        match title {
            Some((title, year)) => link_movie(group, &pending, title, year),
            None => unrecognized(group, now),
        }
    }
}

fn stem_of(item: &GroupFile) -> &str {
    filename_stem(file_name_of(&item.file.locator))
}

/// Whether the file's title is only the name of the file itself.
fn titled_by_file(item: &GroupFile) -> bool {
    item.parsed
        .titles
        .first()
        .is_some_and(|title| title.origin == TitleOrigin::File)
}

fn is_numbered(numbering: &Numbering) -> bool {
    match numbering {
        Numbering::Season { episodes, .. } | Numbering::Running { episodes } => {
            !episodes.is_empty()
        }
        Numbering::Special { .. } | Numbering::Date { .. } | Numbering::MonthDay { .. } => true,
        Numbering::None => false,
    }
}

/// `7 Paper Boats (2019)` reads as episode 7 of something whose title still
/// ends in the year; it is a film that starts with a number.
fn numbered_film(item: &GroupFile) -> bool {
    matches!(item.parsed.numbering, Numbering::Running { .. })
        && titled_by_file(item)
        && film_with_leading_number(item).is_some()
}

fn film_with_leading_number(item: &GroupFile) -> Option<(String, u16)> {
    let title = item.parsed.titles.first()?.text.trim();
    if !title.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let rest = title
        .strip_suffix(')')
        .or_else(|| title.strip_suffix('）'))?;
    let (name, year) = rest.rsplit_once(['(', '（'])?;
    let year: u16 = year.parse().ok()?;
    let name = name.trim();
    (Some(year) == item.parsed.year && !name.is_empty()).then(|| (name.to_string(), year))
}

fn is_show(group: &MatchGroup, pending: &[&GroupFile]) -> bool {
    let no_episode_nfo = group.episode_nfos.is_empty();
    // A DVD's `VTS_01_1` reads as episode 1, but it is one film's disc.
    let disc = pending.iter().all(|item| is_dvd_stem(stem_of(item)));
    if no_episode_nfo
        && !pending.iter().any(|item| item.show_rule)
        && (disc || pending.iter().all(|item| numbered_film(item)))
    {
        return false;
    }
    match group.target {
        ReviewTarget::Movie => false,
        ReviewTarget::Show => true,
        ReviewTarget::Unknown => {
            matches!(
                group.nfo.as_ref().and_then(|nfo| nfo.kind),
                Some(NfoRootKind::Show | NfoRootKind::Episode)
            ) || pending
                .iter()
                .any(|item| is_numbered(&item.parsed.numbering))
        }
    }
}

/// The title the names give, when it says which film or show this is.
fn name_title(group: &MatchGroup, first: &GroupFile) -> Option<(String, Option<u16>)> {
    if numbered_film(first) {
        return film_with_leading_number(first).map(|(title, year)| (title, Some(year)));
    }
    let stem = stem_of(first);
    if first.parsed.titles.is_empty()
        || (titled_by_file(first) && (is_dvd_stem(stem) || is_capture_stem(stem)))
    {
        return None;
    }
    let title = group.display_title.trim();
    // A bare number is a title only with a year or a season beside it.
    let numbered_season = matches!(
        first.parsed.numbering,
        Numbering::Season {
            explicit_season: true,
            ..
        }
    );
    if !is_descriptive_title(title)
        || (is_number_title(title) && group.year.is_none() && !numbered_season)
    {
        return None;
    }
    Some((title.to_string(), group.year))
}

/// For the one feature in a film's own folder whose file name says nothing.
fn folder_title(group: &MatchGroup, first: &GroupFile) -> Option<(String, Option<u16>)> {
    if !group.sole_feature || is_capture_stem(stem_of(first)) {
        return None;
    }
    folder_film_title(&display_folder_for(&first.file.folder, &first.parsed))
}

fn unrecognized(group: &MatchGroup, now: i64) -> ResolvedGroup {
    ResolvedGroup {
        write: None,
        review: Some(make_review(
            group,
            ReviewReason::NotFound,
            Vec::new(),
            None,
            None,
            now,
            None,
        )),
        disconnect_auto_files: group.pending_ids(),
    }
}

fn link_movie(
    group: &MatchGroup,
    pending: &[&GroupFile],
    title: String,
    year: Option<u16>,
) -> ResolvedGroup {
    let nfo = group.nfo.clone().unwrap_or_default();
    let mut scrape = nfo_movie_scrape(&nfo, &group.ids);
    if scrape.title.trim().is_empty() {
        scrape.title = title;
    }
    scrape.year = scrape.year.or(year);
    ResolvedGroup {
        write: Some(GroupWrite::LinkMovie {
            files: pending
                .iter()
                .map(|item| (item.file.id, item.parsed.part))
                .collect(),
            scrape,
            needs_completion: true,
        }),
        review: None,
        disconnect_auto_files: Vec::new(),
    }
}

/// A bare running number goes in the first season under the same number;
/// a numbered special goes in season 0. Dates have no place yet.
fn link_show(
    group: &MatchGroup,
    pending: &[&GroupFile],
    title: String,
    year: Option<u16>,
    now: i64,
) -> ResolvedGroup {
    let nfo = group.nfo.clone().unwrap_or_default();
    let mut scrape = nfo_show_scrape(&nfo, &group.ids);
    if scrape.title.trim().is_empty() {
        scrape.title = title;
    }
    let nfo_year = scrape.year;
    scrape.year = nfo_year.or(year);
    let mut files = Vec::new();
    let mut episode_scrapes = Vec::new();
    let mut rejected = Vec::new();
    for item in pending {
        let nfos = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (season, episodes) = match resolve_numbering(item, nfos) {
            Some(Numbering::Season {
                season, episodes, ..
            }) if !episodes.is_empty() => (season, episodes),
            Some(Numbering::Running { episodes }) if !episodes.is_empty() => (1, episodes),
            Some(Numbering::Special {
                number: Some(number),
                ..
            }) => (0, vec![number]),
            _ => {
                rejected.push(item.file.id);
                continue;
            }
        };
        for episode in &episodes {
            if let Some(nfo) = nfo_for_episode(nfos, *episode) {
                episode_scrapes.push((season, nfo.to_episode_scrape(*episode)));
            }
        }
        files.push(ShowFile {
            file_id: item.file.id,
            season_number: season,
            episode_numbers: episodes,
        });
    }
    let review = (!rejected.is_empty()).then(|| {
        let mut review = make_review(
            group,
            ReviewReason::EpisodeUnknown,
            Vec::new(),
            group.ids.tmdb,
            Some(scrape.title.clone()),
            now,
            None,
        );
        review.file_ids = rejected.clone();
        review
    });
    // In `Title S02 2021` the year is the season's, not the show's.
    let later_season = files
        .iter()
        .map(|file| file.season_number)
        .filter(|season| *season > 0)
        .min()
        .is_some_and(|season| season >= 2);
    let mut season_year = None;
    if later_season && nfo_year.is_none() {
        season_year = scrape.year.take();
    }
    let write = (!files.is_empty()).then_some(GroupWrite::LinkShow {
        files,
        scrape,
        needs_completion: true,
        season_writes: Vec::new(),
        episode_scrapes,
        by_name: Some(ShowByName { season_year }),
    });
    ResolvedGroup {
        write,
        review,
        disconnect_auto_files: rejected,
    }
}
