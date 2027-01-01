//! Shared SQL visibility expressions backed by the library views.
//!
//! `present_files` contains files that are not missing and whose source has
//! not been removed. `library_files` narrows that to files that belong to the
//! media library. Every read path uses these views instead of repeating the
//! conditions.

pub(crate) const MOVIE_VISIBLE_M: &str = "EXISTS (
    SELECT 1 FROM movie_files mf
    JOIN library_files lf ON lf.id = mf.file_id
    WHERE mf.movie_id = m.id
)";

pub(crate) const SHOW_VISIBLE_S: &str = "EXISTS (
    SELECT 1 FROM episodes e
    JOIN episode_files ef ON ef.episode_id = e.id
    JOIN library_files lf ON lf.id = ef.file_id
    WHERE e.show_id = s.id
)";

pub(crate) const EPISODE_VISIBLE_E: &str = "EXISTS (
    SELECT 1 FROM episode_files ef
    JOIN library_files lf ON lf.id = ef.file_id
    WHERE ef.episode_id = e.id
)";

use velox_model::library::WATCHED_PERCENT;

/// SQL fragment defining `show_state AS MATERIALIZED (show_id, watched,
/// last_played_at_epoch_sec)` for shows that have any playback state.
pub(crate) fn show_state_cte(show_filter: Option<u64>) -> String {
    show_state_cte_with_filter(show_filter.map(|id| format!("ef.show_id = {id}")))
}

pub(crate) fn show_state_cte_for_ids(ids: &[u64]) -> String {
    let filter = if ids.is_empty() {
        "0".to_string()
    } else {
        let list = ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        format!("ef.show_id IN ({list})")
    };
    show_state_cte_with_filter(Some(filter))
}

fn show_state_cte_with_filter(filter: Option<String>) -> String {
    // `CROSS JOIN` fixes which table is the outer loop. For a few shows, their
    // files are walked and each play state is found by its key. The other way
    // round, SQLite may look `episode_files` up by show for every play state,
    // which reads all files of those shows once per play state.
    let played = match filter {
        Some(condition) => format!(
            "FROM episode_files ef
        CROSS JOIN play_states ps ON ps.file_id = ef.file_id
        WHERE {condition}"
        ),
        None => "FROM play_states ps
        CROSS JOIN episode_files ef ON ef.file_id = ps.file_id"
            .to_string(),
    };
    format!(
        r#"show_state AS MATERIALIZED (
    WITH played_episodes AS MATERIALIZED (
        SELECT
            ef.show_id AS show_id,
            ef.episode_id AS episode_id,
            MAX(CASE
                WHEN ps.watched != 0
                  OR (ps.duration_ms > 0
                      AND ps.position_ms * 100 >= ps.duration_ms * {WATCHED_PERCENT})
                THEN 1 ELSE 0
            END) AS watched,
            MAX(ps.last_played_at_epoch_sec) AS last_played
        {played}
        GROUP BY ef.show_id, ef.episode_id
    ),
    played_shows AS MATERIALIZED (
        SELECT show_id, MAX(last_played) AS last_played
        FROM played_episodes
        GROUP BY show_id
    ),
    visible_episodes AS MATERIALIZED (
        SELECT
            ef.show_id AS show_id,
            ef.episode_id AS episode_id,
            ef.season_number AS season_number
        FROM played_shows ps
        CROSS JOIN episode_files ef ON ef.show_id = ps.show_id
        CROSS JOIN library_files lf ON lf.id = ef.file_id
        GROUP BY ef.show_id, ef.episode_id, ef.season_number
    ),
    stats AS (
        SELECT
            ve.show_id AS show_id,
            SUM(CASE WHEN ve.season_number != 0 THEN 1 ELSE 0 END) AS reg_total,
            SUM(CASE WHEN ve.season_number != 0 AND COALESCE(pe.watched, 0) != 0
                     THEN 1 ELSE 0 END) AS reg_watched,
            COUNT(*) AS total,
            SUM(CASE WHEN COALESCE(pe.watched, 0) != 0 THEN 1 ELSE 0 END) AS watched_total
        FROM visible_episodes ve
        LEFT JOIN played_episodes pe
          ON pe.show_id = ve.show_id AND pe.episode_id = ve.episode_id
        GROUP BY ve.show_id
    )
    SELECT
        ps.show_id AS show_id,
        CASE
            WHEN COALESCE(st.reg_total, 0) > 0 THEN
                CASE WHEN st.reg_watched = st.reg_total THEN 1 ELSE 0 END
            WHEN COALESCE(st.total, 0) > 0 THEN
                CASE WHEN st.watched_total = st.total THEN 1 ELSE 0 END
            ELSE 0
        END AS watched,
        ps.last_played AS last_played_at_epoch_sec
    FROM played_shows ps
    LEFT JOIN stats st ON st.show_id = ps.show_id
)"#
    )
}
