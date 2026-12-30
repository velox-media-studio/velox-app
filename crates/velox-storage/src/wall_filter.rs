//! SQL for the filters of the library wall: category, long unwatched and HDR.

use rusqlite::types::Value;
use velox_model::library::{LibraryCategory, LibraryFilter, MediaType};

/// Condition on the file alias `lf` for any HDR format.
pub(crate) const ANY_HDR_FILE: &str =
    "lf.hdr_format IN ('hdr10', 'hdr10_plus', 'hlg', 'dolby_vision')";

/// Whether the type and category filters leave no movie at all.
pub(crate) fn excludes_movies(filter: &LibraryFilter) -> bool {
    filter.media_type == Some(MediaType::Show) || filter.category == Some(LibraryCategory::Show)
}

/// Whether the type and category filters leave no show at all.
pub(crate) fn excludes_shows(filter: &LibraryFilter) -> bool {
    filter.media_type == Some(MediaType::Movie) || filter.category == Some(LibraryCategory::Movie)
}

/// Appends the conditions on the title itself. Parameters are positional, so
/// this goes after every condition whose parameters are already pushed.
///
/// `alias` is `m` for movies and `s` for shows.
pub(crate) fn push_title_conditions(
    filter: &LibraryFilter,
    is_show: bool,
    now_epoch_sec: i64,
    conditions: &mut Vec<String>,
    params: &mut Vec<Value>,
) {
    let alias = if is_show { "s" } else { "m" };
    let excluded = if is_show {
        excludes_shows(filter)
    } else {
        excludes_movies(filter)
    };
    if excluded {
        conditions.push("0".to_string());
    }
    if let Some(category) = filter.category {
        let animation = i64::from(category == LibraryCategory::Animation);
        conditions.push(format!("{alias}.is_animation = {animation}"));
    }
    if let Some(days) = filter.long_unwatched_days {
        // Added long enough ago and never opened: no file of it has any
        // playback state.
        let opened = if is_show {
            "SELECT 1 FROM episode_files ef
             CROSS JOIN play_states ps ON ps.file_id = ef.file_id
             WHERE ef.show_id = s.id"
        } else {
            "SELECT 1 FROM movie_files mf
             CROSS JOIN play_states ps ON ps.file_id = mf.file_id
             WHERE mf.movie_id = m.id"
        };
        conditions.push(format!(
            "{alias}.added_at_epoch_sec <= ? AND NOT EXISTS ({opened})"
        ));
        let age = i64::from(days).saturating_mul(86_400);
        params.push(Value::Integer(now_epoch_sec.saturating_sub(age)));
    }
}
