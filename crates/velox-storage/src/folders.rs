use crate::links::recompute_added_for_file;
use crate::util::{bump_revision, folder_of_locator, normalize_folder_path};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use velox_model::library::{FolderKind, LibraryFolderRule, PinnedFolder};

fn rule_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<LibraryFolderRule> {
    let kind_raw: String = row.get(2)?;
    let kind = FolderKind::from_db_str(&kind_raw)
        .ok_or_else(|| crate::util::invalid_column(2, format!("unknown folder kind {kind_raw}")))?;
    Ok(LibraryFolderRule {
        path: row.get(0)?,
        included: row.get::<_, i64>(1)? != 0,
        kind,
    })
}

fn load_rules(conn: &Connection, source_id: u64) -> Result<Vec<LibraryFolderRule>, StorageError> {
    let mut stmt = conn.prepare(
        "SELECT path, included, kind FROM library_folders
         WHERE source_id = ?1 ORDER BY path ASC",
    )?;
    let rows = stmt.query_map(params![source_id as i64], rule_from_row)?;
    let mut rules = Vec::new();
    for row in rows {
        rules.push(row?);
    }
    Ok(rules)
}

pub(crate) fn effective_rule_from_list(
    rules: &[LibraryFolderRule],
    folder: &str,
) -> LibraryFolderRule {
    let mut best: Option<&LibraryFolderRule> = None;
    for rule in rules {
        let matches = if rule.path.is_empty() {
            true
        } else {
            folder == rule.path
                || folder
                    .strip_prefix(&rule.path)
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        if matches && best.is_none_or(|current| rule.path.len() > current.path.len()) {
            best = Some(rule);
        }
    }
    best.cloned().unwrap_or(LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    })
}

pub(crate) fn effective_rule_for_path(
    rules: &[LibraryFolderRule],
    path: &str,
) -> LibraryFolderRule {
    effective_rule_from_list(rules, path)
}

pub(crate) fn load_source_rules(
    conn: &Connection,
    source_id: u64,
) -> Result<Vec<LibraryFolderRule>, StorageError> {
    load_rules(conn, source_id)
}

fn normalize_rules(rules: &[LibraryFolderRule]) -> Result<Vec<LibraryFolderRule>, StorageError> {
    let mut normalized: Vec<LibraryFolderRule> = Vec::new();
    for rule in rules {
        let path = normalize_folder_path(&rule.path)?;
        let normalized_rule = LibraryFolderRule {
            path,
            included: rule.included,
            kind: rule.kind,
        };
        if let Some(existing) = normalized
            .iter_mut()
            .find(|item| item.path == normalized_rule.path)
        {
            *existing = normalized_rule;
        } else {
            normalized.push(normalized_rule);
        }
    }
    normalized.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(normalized)
}

fn require_active_source(conn: &Connection, source_id: u64) -> Result<(), StorageError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM sources
             WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
            params![source_id as i64],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StorageError::NotFound {
            entity: "source",
            id: source_id,
        });
    }
    Ok(())
}

fn reset_matches_for_kind_change(
    conn: &Connection,
    source_id: u64,
    old_rules: &[LibraryFolderRule],
    new_rules: &[LibraryFolderRule],
) -> Result<bool, StorageError> {
    if old_rules == new_rules {
        return Ok(false);
    }
    let files: Vec<(u64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, locator FROM files
             WHERE source_id = ?1 AND match_state IN ('auto', 'ignored')",
        )?;
        let rows = stmt.query_map(params![source_id as i64], |row| {
            Ok((row.get::<_, i64>(0)? as u64, row.get::<_, String>(1)?))
        })?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        list
    };
    let mut changed = false;
    for (file_id, locator) in files {
        let folder = folder_of_locator(&locator);
        let old_kind = effective_rule_for_path(old_rules, folder).kind;
        let new_kind = effective_rule_for_path(new_rules, folder).kind;
        if old_kind != new_kind {
            changed |= crate::links::reset_auto_match_for_file(conn, file_id)?;
        }
    }
    Ok(changed)
}

fn recompute_source_membership(
    conn: &Connection,
    source_id: u64,
    rules: &[LibraryFolderRule],
) -> Result<bool, StorageError> {
    let files: Vec<(u64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, locator, in_library FROM files WHERE source_id = ?1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![source_id as i64], |row| {
            Ok((row.get::<_, i64>(0)? as u64, row.get(1)?, row.get(2)?))
        })?;
        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        list
    };
    let mut changed_files = Vec::new();
    {
        let mut stmt =
            conn.prepare("UPDATE files SET in_library = ?1 WHERE id = ?2 AND in_library != ?1")?;
        for (file_id, locator, old_in_library) in files {
            let rule = effective_rule_for_path(rules, folder_of_locator(&locator));
            let included = rule.included as i64;
            if included != old_in_library {
                let changed = stmt.execute(params![included, file_id as i64])?;
                if changed > 0 {
                    changed_files.push(file_id);
                }
            }
        }
    }
    for file_id in &changed_files {
        recompute_added_for_file(conn, *file_id)?;
    }
    Ok(!changed_files.is_empty())
}

/// Replaces a source's rules and brings its files up to date. True when
/// anything changed.
pub(crate) fn replace_rules(
    conn: &Connection,
    source_id: u64,
    rules: &[LibraryFolderRule],
) -> Result<bool, StorageError> {
    let normalized = normalize_rules(rules)?;
    let old = load_rules(conn, source_id)?;
    let rules_changed = old != normalized;
    if rules_changed {
        conn.execute(
            "DELETE FROM library_folders WHERE source_id = ?1",
            params![source_id as i64],
        )?;
        let mut stmt = conn.prepare(
            "INSERT INTO library_folders (source_id, path, included, kind)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for rule in &normalized {
            stmt.execute(params![
                source_id as i64,
                rule.path,
                rule.included as i64,
                rule.kind.as_str(),
            ])?;
        }
    }
    let membership_changed = recompute_source_membership(conn, source_id, &normalized)?;
    let matches_reset = reset_matches_for_kind_change(conn, source_id, &old, &normalized)?;
    Ok(rules_changed || membership_changed || matches_reset)
}

impl VeloxDatabase {
    /// Lists folder inclusion rules for a source ordered by path.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_library_folders(
        &self,
        source_id: u64,
    ) -> Result<Vec<LibraryFolderRule>, StorageError> {
        let conn = self.read_conn()?;
        load_rules(&conn, source_id)
    }

    /// Replaces all folder rules for a source and updates library membership.
    ///
    /// Files keep their progress, links and manual matches even when a rule
    /// removes them from the media library.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_library_folders(
        &self,
        source_id: u64,
        rules: &[LibraryFolderRule],
    ) -> Result<(), StorageError> {
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_active_source(&tx, source_id)?;
        if replace_rules(&tx, source_id, rules)? {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Adds or updates one folder rule and updates affected files.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn set_folder_in_library(
        &self,
        source_id: u64,
        path: &str,
        included: bool,
        kind: FolderKind,
    ) -> Result<(), StorageError> {
        let path = normalize_folder_path(path)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_active_source(&tx, source_id)?;
        let mut rules = load_rules(&tx, source_id)?;
        let new_rule = LibraryFolderRule {
            path: path.clone(),
            included,
            kind,
        };
        let old_rules = rules.clone();
        rules.retain(|rule| {
            let more_specific = if path.is_empty() {
                !rule.path.is_empty()
            } else {
                rule.path
                    .strip_prefix(&path)
                    .is_some_and(|rest| rest.starts_with('/'))
            };
            !more_specific
        });
        if let Some(existing) = rules.iter_mut().find(|rule| rule.path == path) {
            *existing = new_rule;
        } else {
            rules.push(new_rule);
            rules.sort_by(|a, b| a.path.cmp(&b.path));
        }
        let rules_changed = old_rules != rules;
        if rules_changed {
            tx.execute(
                "DELETE FROM library_folders WHERE source_id = ?1",
                params![source_id as i64],
            )?;
            let mut stmt = tx.prepare(
                "INSERT INTO library_folders (source_id, path, included, kind)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for rule in &rules {
                stmt.execute(params![
                    source_id as i64,
                    rule.path,
                    rule.included as i64,
                    rule.kind.as_str(),
                ])?;
            }
        }
        let membership_changed = recompute_source_membership(&tx, source_id, &rules)?;
        let matches_reset = reset_matches_for_kind_change(&tx, source_id, &old_rules, &rules)?;
        if rules_changed || membership_changed || matches_reset {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Returns the rule that applies to a folder or file folder path.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn effective_folder_rule(
        &self,
        source_id: u64,
        path: &str,
    ) -> Result<LibraryFolderRule, StorageError> {
        let path = normalize_folder_path(path)?;
        let conn = self.read_conn()?;
        let rules = load_rules(&conn, source_id)?;
        Ok(effective_rule_for_path(&rules, &path))
    }

    /// Pins a folder for an active source.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn pin_folder(&self, source_id: u64, path: &str) -> Result<(), StorageError> {
        let path = normalize_folder_path(path)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_active_source(&tx, source_id)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM pinned_folders WHERE source_id = ?1 AND path = ?2",
                params![source_id as i64, path],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            let next_order: i64 = tx.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM pinned_folders",
                [],
                |row| row.get(0),
            )?;
            tx.execute(
                "INSERT INTO pinned_folders (source_id, path, sort_order)
                 VALUES (?1, ?2, ?3)",
                params![source_id as i64, path, next_order],
            )?;
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes a pinned folder. Returns false when it was not pinned.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn unpin_folder(&self, source_id: u64, path: &str) -> Result<bool, StorageError> {
        let path = normalize_folder_path(path)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "DELETE FROM pinned_folders WHERE source_id = ?1 AND path = ?2",
            params![source_id as i64, path],
        )?;
        if changed > 0 {
            bump_revision(&tx)?;
        }
        tx.commit()?;
        Ok(changed > 0)
    }

    /// Lists pinned folders of active sources ordered by pin order.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn list_pinned_folders(&self) -> Result<Vec<PinnedFolder>, StorageError> {
        let conn = self.read_conn()?;
        let mut stmt = conn.prepare(
            "SELECT p.source_id, p.path, p.sort_order
             FROM pinned_folders p
             JOIN sources s ON s.id = p.source_id
             WHERE s.removed_at_epoch_sec IS NULL
             ORDER BY p.sort_order ASC, p.source_id ASC, p.path ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PinnedFolder {
                source_id: row.get::<_, i64>(0)? as u64,
                path: row.get(1)?,
                sort_order: row.get(2)?,
            })
        })?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }
}
