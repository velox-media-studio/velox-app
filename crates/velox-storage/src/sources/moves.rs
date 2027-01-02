use super::*;

#[derive(Clone)]
pub(super) struct MoveFileRow {
    id: u64,
    locator: String,
    size_bytes: u64,
    modified: Option<i64>,
    missing: bool,
}

pub(super) fn load_move_rows(
    conn: &Connection,
    sql: &str,
    source_id: i64,
    scan_id: u64,
) -> Result<Vec<MoveFileRow>, StorageError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params![source_id, scan_id as i64], |row| {
        Ok(MoveFileRow {
            id: row.get::<_, i64>(0)? as u64,
            locator: row.get(1)?,
            size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
            modified: row.get(3)?,
            missing: row.get::<_, i64>(4)? != 0,
        })
    })?;
    let mut list = Vec::new();
    for row in rows {
        list.push(row?);
    }
    Ok(list)
}

pub(super) fn load_move_rows_by_ids(
    conn: &Connection,
    source_id: i64,
    scan_id: u64,
    ids: &[u64],
) -> Result<Vec<MoveFileRow>, StorageError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() > 4096 {
        let wanted: HashSet<u64> = ids.iter().copied().collect();
        let all = load_move_rows(
            conn,
            "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec,
                    f.missing_since_epoch_sec IS NOT NULL
             FROM files f
             WHERE f.source_id = ?1
               AND f.seen_in_scan != 0
               AND NOT EXISTS (
                   SELECT 1 FROM scan_seen_files s
                   WHERE s.scan_id = ?2 AND s.file_id = f.id
               )
             ORDER BY f.id ASC",
            source_id,
            scan_id,
        )?;
        return Ok(all
            .into_iter()
            .filter(|row| wanted.contains(&row.id))
            .collect());
    }
    let mut stmt = conn.prepare_cached(
        "SELECT f.id, f.locator, f.size_bytes, f.modified_at_epoch_sec,
                f.missing_since_epoch_sec IS NOT NULL
         FROM files f
         WHERE f.id = ?1
           AND f.source_id = ?2
           AND f.seen_in_scan != 0
           AND NOT EXISTS (
               SELECT 1 FROM scan_seen_files s
               WHERE s.scan_id = ?3 AND s.file_id = f.id
           )",
    )?;
    let mut list = Vec::with_capacity(ids.len());
    for &id in ids {
        if let Some(row) = stmt
            .query_row(params![id as i64, source_id, scan_id as i64], |row| {
                Ok(MoveFileRow {
                    id: row.get::<_, i64>(0)? as u64,
                    locator: row.get(1)?,
                    size_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                    modified: row.get(3)?,
                    missing: row.get::<_, i64>(4)? != 0,
                })
            })
            .optional()?
        {
            list.push(row);
        }
    }
    list.sort_by_key(|row| row.id);
    Ok(list)
}

struct Dsu {
    parent: Vec<usize>,
    next: Vec<usize>,
}

impl Dsu {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            next: (0..len).collect(),
        }
    }
    fn find(&mut self, value: usize) -> usize {
        let mut root = value;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut current = value;
        while self.parent[current] != current {
            let parent = self.parent[current];
            self.parent[current] = root;
            current = parent;
        }
        root
    }
    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
    fn next_unmerged(&mut self, value: usize) -> usize {
        if self.next[value] == value {
            value
        } else {
            let root = self.next_unmerged(self.next[value]);
            self.next[value] = root;
            root
        }
    }
}

fn file_name_of(locator: &str) -> &str {
    crate::util::file_name_of_locator(locator)
}

fn resolve_size_group(
    old_base: &[MoveFileRow],
    old_indices: &[usize],
    new_base: &[MoveFileRow],
    new_indices: &[usize],
    used_new: &mut HashSet<usize>,
    out: &mut Vec<(usize, usize)>,
) -> Vec<usize> {
    let mut old_sorted = old_indices.to_vec();
    old_sorted.sort_by_key(|&index| (old_base[index].modified, old_base[index].id));
    let mut new_sorted = new_indices.to_vec();
    new_sorted.sort_by_key(|&index| (new_base[index].modified, new_base[index].id));
    let mut had_candidate = Vec::new();
    if old_sorted.is_empty() || new_sorted.is_empty() {
        return had_candidate;
    }
    let n_old = old_sorted.len();
    let n_new = new_sorted.len();
    let mut dsu = Dsu::new(n_old + n_new);
    let old_times: Vec<i64> = old_sorted
        .iter()
        .map(|&index| old_base[index].modified.unwrap_or_default())
        .collect();
    for (new_pos, &global_new) in new_sorted.iter().enumerate() {
        let time = new_base[global_new].modified.unwrap_or_default();
        let lo = old_times.partition_point(|value| *value < time - MOVE_TIME_TOLERANCE_SECS);
        let hi = old_times.partition_point(|value| *value <= time + MOVE_TIME_TOLERANCE_SECS);
        if lo < hi {
            had_candidate.push(global_new);
            dsu.union(n_old + new_pos, lo);
            let mut index = dsu.next_unmerged(lo);
            while index + 1 < hi {
                dsu.union(index, index + 1);
                dsu.next[index] = index + 1;
                index = dsu.next_unmerged(index);
            }
        }
    }
    let mut components: std::collections::HashMap<usize, (Vec<usize>, Vec<usize>)> =
        std::collections::HashMap::new();
    for (old_pos, &global_old) in old_sorted.iter().enumerate() {
        let root = dsu.find(old_pos);
        components.entry(root).or_default().0.push(global_old);
    }
    for (new_pos, &global_new) in new_sorted.iter().enumerate() {
        if used_new.contains(&global_new) {
            continue;
        }
        let root = dsu.find(n_old + new_pos);
        if let Some(component) = components.get_mut(&root) {
            component.1.push(global_new);
        }
    }
    for (_, (olds, news)) in components {
        if olds.is_empty() || news.is_empty() {
            continue;
        }
        if olds.len() == 1 && news.len() == 1 {
            if used_new.insert(news[0]) {
                out.push((olds[0], news[0]));
            }
            continue;
        }
        let mut old_name_counts: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        let mut new_name_counts: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        for &old_index in &olds {
            old_name_counts
                .entry(file_name_of(&old_base[old_index].locator))
                .or_default()
                .push(old_index);
        }
        for &new_index in &news {
            new_name_counts
                .entry(file_name_of(&new_base[new_index].locator))
                .or_default()
                .push(new_index);
        }
        for (name, old_list) in old_name_counts {
            if old_list.len() != 1 {
                continue;
            }
            let Some(new_list) = new_name_counts.get(name) else {
                continue;
            };
            if new_list.len() != 1 || used_new.contains(&new_list[0]) {
                continue;
            }
            used_new.insert(new_list[0]);
            out.push((old_list[0], new_list[0]));
        }
    }
    had_candidate
}

#[derive(Default)]
struct SizeMoveGroup {
    old_present: Vec<usize>,
    new_indices: Vec<usize>,
    old_missing: Vec<usize>,
}

pub(super) fn pair_move_candidates(
    old_rows: &[MoveFileRow],
    new_rows: &[MoveFileRow],
) -> Vec<MoveCandidate> {
    let min_size = MIN_MOVED_FILE_BYTES;
    let mut by_size: std::collections::HashMap<u64, SizeMoveGroup> =
        std::collections::HashMap::new();
    for (index, old) in old_rows.iter().enumerate() {
        if old.size_bytes >= min_size && old.modified.is_some() {
            let entry = by_size.entry(old.size_bytes).or_default();
            if old.missing {
                entry.old_missing.push(index);
            } else {
                entry.old_present.push(index);
            }
        }
    }
    for (index, new) in new_rows.iter().enumerate() {
        if new.size_bytes >= min_size && new.modified.is_some() {
            by_size
                .entry(new.size_bytes)
                .or_default()
                .new_indices
                .push(index);
        }
    }
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut used_new = HashSet::new();
    for (_, group) in by_size {
        if group.new_indices.is_empty() {
            continue;
        }
        let had_present_candidates = resolve_size_group(
            old_rows,
            &group.old_present,
            new_rows,
            &group.new_indices,
            &mut used_new,
            &mut pairs,
        );
        let blocked_new: HashSet<usize> = had_present_candidates.into_iter().collect();
        let remaining_new: Vec<usize> = group
            .new_indices
            .into_iter()
            .filter(|index| !used_new.contains(index) && !blocked_new.contains(index))
            .collect();
        if !group.old_missing.is_empty() && !remaining_new.is_empty() {
            resolve_size_group(
                old_rows,
                &group.old_missing,
                new_rows,
                &remaining_new,
                &mut used_new,
                &mut pairs,
            );
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
        .into_iter()
        .map(|(old_index, new_index)| {
            let old = &old_rows[old_index];
            let new = &new_rows[new_index];
            MoveCandidate {
                old_file_id: old.id,
                old_locator: old.locator.clone(),
                old_size_bytes: old.size_bytes,
                old_modified_at_epoch_sec: old.modified,
                new_file_id: new.id,
                new_locator: new.locator.clone(),
                new_size_bytes: new.size_bytes,
                new_modified_at_epoch_sec: new.modified,
            }
        })
        .collect()
}

type MoveNewRow = (i64, String, i64, Option<i64>, Option<String>, i64);

pub(super) fn apply_confirmed_move(
    conn: &Connection,
    scan_id: u64,
    source_id: i64,
    rules: &[velox_model::library::LibraryFolderRule],
    mv: &ConfirmedMove,
    has_play_states: bool,
    has_links: bool,
) -> Result<bool, StorageError> {
    let old: Option<(i64, String, String, i64, i64)> = {
        let mut stmt = conn.prepare_cached(
            "SELECT f.source_id, f.locator, f.match_state, f.in_library,
                    EXISTS (
                        SELECT 1 FROM scan_seen_files s
                        WHERE s.scan_id = ?2 AND s.file_id = f.id
                    )
             FROM files f WHERE f.id = ?1",
        )?;
        stmt.query_row(params![mv.old_file_id as i64, scan_id as i64], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .optional()?
    };
    let Some((old_source, old_locator, old_match_state, old_in_library, old_seen_in_scan)) = old
    else {
        return Ok(false);
    };
    if old_source != source_id || old_seen_in_scan != 0 {
        return Ok(false);
    }
    let new: Option<MoveNewRow> = {
        let mut stmt = conn.prepare_cached(
            "SELECT f.source_id, f.locator, f.size_bytes, f.modified_at_epoch_sec,
                    f.etag, s.is_new
             FROM files f
             JOIN scan_seen_files s ON s.file_id = f.id AND s.scan_id = ?2
             WHERE f.id = ?1",
        )?;
        stmt.query_row(params![mv.new_file_id as i64, scan_id as i64], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .optional()?
    };
    let Some((new_source, new_locator, new_size, new_modified, new_etag, is_new)) = new else {
        return Ok(false);
    };
    if new_source != source_id || is_new == 0 {
        return Ok(false);
    }
    // Keep the more recently played state when both files have one.
    if has_play_states {
        // Keep the more recently played state when both files have one.
        let old_play: Option<(Option<i64>, i64)> = conn
            .query_row(
                "SELECT last_played_at_epoch_sec, updated_at_epoch_sec
                 FROM play_states WHERE file_id = ?1",
                params![mv.old_file_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let new_play: Option<(Option<i64>, i64)> = conn
            .query_row(
                "SELECT last_played_at_epoch_sec, updated_at_epoch_sec
                 FROM play_states WHERE file_id = ?1",
                params![mv.new_file_id as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some(new_rank) = new_play {
            let new_wins = match old_play {
                None => true,
                Some(old_rank) => {
                    (new_rank.0.unwrap_or(i64::MIN), new_rank.1)
                        > (old_rank.0.unwrap_or(i64::MIN), old_rank.1)
                }
            };
            // One file's state under another id: nothing the user did.
            crate::sync::muted(conn, || {
                if new_wins {
                    conn.execute(
                        "DELETE FROM play_states WHERE file_id = ?1",
                        params![mv.old_file_id as i64],
                    )?;
                    conn.execute(
                        "UPDATE play_states SET file_id = ?1 WHERE file_id = ?2",
                        params![mv.old_file_id as i64, mv.new_file_id as i64],
                    )?;
                    crate::sync::move_queued_progress(conn, mv.new_file_id, mv.old_file_id)?;
                } else {
                    conn.execute(
                        "DELETE FROM play_states WHERE file_id = ?1",
                        params![mv.new_file_id as i64],
                    )?;
                }
                Ok(())
            })?;
        }
    }
    let folder = folder_of_locator(&new_locator);
    let included = effective_rule_for_path(rules, folder).included as i64;
    conn.prepare_cached("DELETE FROM files WHERE id = ?1")?
        .execute(params![mv.new_file_id as i64])?;
    conn.prepare_cached(
        "UPDATE files SET
            locator = ?1, folder = ?2,
            size_bytes = ?3, modified_at_epoch_sec = ?4, etag = ?5,
            missing_since_epoch_sec = NULL, seen_in_scan = 1,
            in_library = ?6
         WHERE id = ?7",
    )?
    .execute(params![
        new_locator,
        folder,
        new_size,
        new_modified,
        new_etag,
        included,
        mv.old_file_id as i64,
    ])?;
    if old_match_state == "auto" || old_match_state == "ignored" {
        crate::links::reset_auto_match_for_moved_file(conn, mv.old_file_id)?;
    }
    conn.prepare_cached(
        "INSERT OR REPLACE INTO scan_seen_files (scan_id, file_id, is_new)
         VALUES (?1, ?2, 0)",
    )?
    .execute(params![scan_id as i64, mv.old_file_id as i64])?;
    if has_links
        && (old_locator != new_locator
            || old_in_library != included
            || old_match_state == "auto"
            || old_match_state == "ignored")
    {
        crate::links::recompute_added_for_file(conn, mv.old_file_id)?;
    }
    Ok(true)
}
