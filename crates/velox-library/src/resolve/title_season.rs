//! A trailing number in a show title that is really the season number.

use super::handlers::{candidate_identity_matches, candidate_seasons};
use crate::plan::MatchGroup;
use crate::tmdb::TmdbSession;
use velox_metadata::naming::ExternalIds;
use velox_metadata::{
    Candidate, MatchDecision, MatchKind, MatchQuery, MatchReason, Numbering, TmdbError,
};
use velox_model::library::ReviewTarget;

const CHINESE_DIGITS: [char; 8] = ['二', '三', '四', '五', '六', '七', '八', '九'];
const ROMAN: [&str; 8] = ["II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];

/// Splits a trailing 2–9, 二–九 or II–IX off a title.
fn split_season_suffix(title: &str) -> Option<(String, u32)> {
    let title = title.trim_end();
    let last = title.chars().next_back()?;
    let head = &title[..title.len() - last.len_utf8()];
    let digit = match last {
        '2'..='9' => last.to_digit(10),
        '２'..='９' => Some(last as u32 - '０' as u32),
        _ => CHINESE_DIGITS
            .iter()
            .position(|digit| *digit == last)
            .map(|index| index as u32 + 2),
    };
    let (base, season) = if let Some(season) = digit {
        let part_of_longer_number = head.chars().next_back().is_some_and(|ch| {
            ch.is_numeric() || CHINESE_DIGITS.contains(&ch) || "一十百千第.".contains(ch)
        });
        if part_of_longer_number {
            return None;
        }
        (head, season)
    } else {
        let start = title
            .rfind(|ch: char| !matches!(ch, 'I' | 'V' | 'X'))
            .map_or(0, |index| {
                index + title[index..].chars().next().map_or(0, char::len_utf8)
            });
        let season = ROMAN.iter().position(|roman| *roman == &title[start..])? as u32 + 2;
        let base = &title[..start];
        if base
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
        {
            return None;
        }
        (base, season)
    };
    let base = base.trim_end_matches([' ', '.', '-', '_', ':', '：', '·']);
    (!base.is_empty()).then(|| (base.to_string(), season))
}

fn exact_title(candidate: &Candidate) -> bool {
    candidate.reasons.iter().any(|reason| {
        matches!(
            reason,
            MatchReason::MatchedTitle
                | MatchReason::MatchedOriginalTitle
                | MatchReason::MatchedAlias
        )
    })
}

fn candidates_of(decision: &MatchDecision) -> &[Candidate] {
    match decision {
        MatchDecision::Accept(candidate) => std::slice::from_ref(candidate),
        MatchDecision::Ask(candidates) => candidates,
        MatchDecision::NoMatch => &[],
    }
}

/// When no show carries the whole title, looks for the title without its
/// trailing number and takes the number as the season. Returns the show and
/// season only for a single exact title that has that season.
pub(super) async fn match_title_season(
    group: &MatchGroup,
    decision: &MatchDecision,
    session: &TmdbSession,
) -> Result<Option<(u64, u32)>, TmdbError> {
    if group.target != ReviewTarget::Show
        || group.has_external_ids()
        || !group.parsed_seasons.is_empty()
        || candidates_of(decision).iter().any(exact_title)
    {
        return Ok(None);
    }
    let mut titles = Vec::new();
    let mut season = None;
    for title in &group.query_titles {
        let Some((base, number)) = split_season_suffix(title) else {
            continue;
        };
        if season.is_some_and(|other| other != number) {
            return Ok(None);
        }
        season = Some(number);
        titles.push(base);
    }
    let Some(season) = season else {
        return Ok(None);
    };
    let max_episode = group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .filter_map(|item| match &item.parsed.numbering {
            Numbering::Running { episodes } => episodes.iter().copied().max(),
            _ => None,
        })
        .max();
    let query = MatchQuery {
        kind: MatchKind::Show,
        titles,
        year: group.year,
        ids: ExternalIds::default(),
        seasons: vec![season],
        season_max_episodes: max_episode.map(|max| (season, max)).into_iter().collect(),
        max_running_number: None,
        runtime_ms: None,
    };
    let second = session.match_query(&query).await?;
    let mut found = Vec::new();
    for candidate in candidates_of(&second).iter().take(8) {
        let mut stripped = group.clone();
        stripped.query_titles = query.titles.clone();
        stripped.display_title = query.titles[0].clone();
        if !exact_title(candidate) || !candidate_identity_matches(&stripped, candidate) {
            continue;
        }
        let mut seasons = candidate_seasons(candidate, session).await?;
        if !has_season(&seasons, season) && session.refresh_show(candidate.tmdb_id).await.is_some()
        {
            seasons = candidate_seasons(candidate, session).await?;
        }
        if has_season(&seasons, season) {
            found.push(candidate.tmdb_id);
        }
    }
    Ok(match found.as_slice() {
        [tmdb_id] => Some((*tmdb_id, season)),
        _ => None,
    })
}

fn has_season(seasons: &[(u32, u32)], season: u32) -> bool {
    seasons
        .iter()
        .any(|(number, count)| *number == season && *count > 0)
}

#[cfg(test)]
mod tests {
    use super::split_season_suffix;

    #[test]
    fn season_suffixes() {
        for (title, base, season) in [
            ("某某2", "某某", 2),
            ("某某二", "某某", 2),
            ("某某 III", "某某", 3),
            ("Lantern Quay 4", "Lantern Quay", 4),
            ("Lantern Quay II", "Lantern Quay", 2),
        ] {
            assert_eq!(
                split_season_suffix(title),
                Some((base.to_string(), season)),
                "{title}"
            );
        }
        for title in [
            "某某",
            "某某1",
            "某某12",
            "某某十二",
            "HAWAII",
            "Block 51",
            "7",
        ] {
            assert_eq!(split_season_suffix(title), None, "{title}");
        }
    }
}
