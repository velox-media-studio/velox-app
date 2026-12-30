use serde_json::{json, Value};
use std::collections::HashMap;
use velox_model::library::FileMatchState;
use velox_storage::VeloxDatabase;

/// Writes one JSON object per library file for a source. See the
/// `scan_folder --json <file>` CLI for the user-facing entry point.
pub fn write_file_report_json(
    db: &VeloxDatabase,
    source_id: u64,
    path: &std::path::Path,
) -> Result<(), String> {
    let files = db
        .list_library_files_for_source(source_id)
        .map_err(|error| error.to_string())?;
    let mut files = files;
    files.sort_by(|a, b| a.locator.cmp(&b.locator));
    let file_ids: Vec<u64> = files.iter().map(|file| file.id).collect();
    let links = db
        .list_file_links(&file_ids)
        .map_err(|error| error.to_string())?;
    let link_map: HashMap<u64, _> = links.into_iter().map(|link| (link.file_id, link)).collect();
    let mut groups = db
        .list_review_groups(Some(source_id), true)
        .map_err(|error| error.to_string())?;
    groups.sort_by_key(|group| group.id);
    let mut group_map: HashMap<u64, (usize, usize)> = HashMap::new();
    for (index, group) in groups.iter().enumerate() {
        for file_id in &group.file_ids {
            group_map.insert(*file_id, (index, 1 + index));
        }
    }
    let mut movie_cache: HashMap<u64, Option<(Option<u64>, String)>> = HashMap::new();
    let mut show_cache: HashMap<u64, Option<(Option<u64>, String)>> = HashMap::new();
    let mut items = Vec::new();
    for file in &files {
        let link = link_map.get(&file.id);
        let status = match file.match_state {
            FileMatchState::Auto => "auto",
            FileMatchState::Manual => "manual",
            FileMatchState::Pending => "pending",
            FileMatchState::Ignored => "ignored",
        };
        let mut tmdb_id = None;
        let mut title = None;
        let mut media_type = None;
        let mut season = None;
        let mut episode = None;
        let mut episodes_json = Vec::new();
        let mut part = None;
        if let Some(link) = link {
            if let Some(movie_id) = link.movie_id {
                let entry = movie_cache.entry(movie_id).or_insert_with(|| {
                    db.get_movie(movie_id)
                        .ok()
                        .flatten()
                        .map(|movie| (movie.tmdb_id, movie.title))
                });
                if let Some((id, name)) = entry {
                    tmdb_id = *id;
                    title = Some(name.clone());
                    media_type = Some("movie");
                }
                part = db.get_movie_file_part(file.id).ok().flatten();
            } else if !link.episodes.is_empty() {
                media_type = Some("show");
                let show_id = link.episodes[0].show_id;
                let entry = show_cache.entry(show_id).or_insert_with(|| {
                    db.get_show(show_id)
                        .ok()
                        .flatten()
                        .map(|show| (show.tmdb_id, show.title))
                });
                if let Some((id, name)) = entry {
                    tmdb_id = *id;
                    title = Some(name.clone());
                }
                for (index, ep) in link.episodes.iter().enumerate() {
                    if index == 0 {
                        season = Some(ep.season_number);
                        episode = Some(ep.episode_number);
                    }
                    episodes_json.push(json!({
                        "season": ep.season_number,
                        "episode": ep.episode_number,
                    }));
                }
            }
        }
        let group_info = group_map.get(&file.id);
        let group = group_info.map(|(index, _)| &groups[*index]);
        let mut candidate_tmdb_ids: Vec<u64> = group
            .map(|group| group.candidates.iter().map(|c| c.tmdb_id).collect())
            .unwrap_or_default();
        candidate_tmdb_ids.sort_unstable();
        items.push(json!({
            "path": file.locator,
            "status": status,
            "media_type": media_type,
            "tmdb_id": tmdb_id,
            "title": title,
            "season": season,
            "episode": episode,
            "episodes": episodes_json,
            "part": part,
            "review_reason": group.map(|g| g.reason.as_str()),
            "candidate_tmdb_ids": candidate_tmdb_ids,
            "known_show_tmdb_id": group.and_then(|g| g.known_show_tmdb_id),
            "group_index": group_info.map(|(_, ordinal)| *ordinal),
        }));
    }
    let text = serde_json::to_string_pretty(&json!({
        "source_id": source_id,
        "files": items,
    }))
    .map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| error.to_string())
}

/// Convenience helper for callers that want the report as a JSON value.
pub fn file_report_value(db: &VeloxDatabase, source_id: u64) -> Result<Value, String> {
    let path = std::env::temp_dir().join(format!(
        "velox_report_{}_{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    write_file_report_json(db, source_id, &path)?;
    let raw = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(&path);
    serde_json::from_str(&raw).map_err(|error| error.to_string())
}
