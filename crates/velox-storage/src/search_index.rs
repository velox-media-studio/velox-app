//! What search reads: folded keys of titles, names and file names.
//!
//! Triggers queue changed rows in `search_dirty`; [`flush_search_keys`] turns
//! them into keys when the write connection is released. Keys are bounded by
//! [`SEP`], so one `instr` finds a match, a prefix or an exact value.

use crate::sort::{natural_sort_key, sort_fields};
use crate::util::{file_name_of_locator, folder_of_locator, normalize_folder_path, search_fold};
use crate::{StorageError, VeloxDatabase};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use velox_model::library::BrowsedEntry;

/// Separates the values inside one search key.
pub(crate) const SEP: char = '\u{1f}';

const MOVIES: i64 = 1;
const SHOWS: i64 = 2;
const EPISODES: i64 = 3;
const PEOPLE: i64 = 4;
const FILES: i64 = 5;

/// `SEP a SEP b SEP`, leaving empty values out; empty when there is none.
fn join_key(values: impl IntoIterator<Item = String>) -> String {
    let mut key = String::new();
    for value in values.into_iter().filter(|value| !value.is_empty()) {
        if key.is_empty() {
            key.push(SEP);
        }
        key.push_str(&value);
        key.push(SEP);
    }
    key
}

/// Folded text and pinyin keys of a title and its original title.
fn title_keys(title: &str, original: &str) -> (String, String) {
    let text = join_key([search_fold(title), search_fold(original)]);
    let pinyin = join_key([title, original].into_iter().flat_map(|value| {
        let fields = sort_fields(value);
        [fields.pinyin_full, fields.pinyin_initials]
    }));
    (text, pinyin)
}

/// A file name without its extension.
pub(crate) fn file_stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, extension))
            if !stem.is_empty()
                && (1..=5).contains(&extension.len())
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
        {
            stem
        }
        _ => name,
    }
}

fn is_numeral(ch: char) -> bool {
    ch.is_ascii_digit() || "零〇一二两三四五六七八九十百".contains(ch)
}

/// True for episode titles that only say which episode it is, such as
/// "第 3 集" or "Episode 3". `folded` is the folded title.
pub(crate) fn is_placeholder_title(folded: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let numerals = |text: &str| !text.is_empty() && text.chars().all(is_numeral);
    if folded.is_empty() || digits(folded) {
        return true;
    }
    if let Some(rest) = ["episode", "ep", "e"]
        .iter()
        .find_map(|prefix| folded.strip_prefix(prefix))
    {
        return digits(rest);
    }
    if let Some((season, episode)) = folded.strip_prefix('s').and_then(|r| r.split_once('e')) {
        return digits(season) && digits(episode);
    }
    let Some(mut rest) = folded.strip_suffix(['集', '话', '話']) else {
        return false;
    };
    rest = rest.strip_prefix('第').unwrap_or(rest);
    if let Some((season, episode)) = rest.split_once('季') {
        let season = season.strip_prefix('第').unwrap_or(season);
        return numerals(season) && numerals(episode.strip_prefix('第').unwrap_or(episode));
    }
    numerals(rest)
}

fn episode_keys(title: &str, original: &str) -> (String, String) {
    let real = |value: &str| -> String {
        if is_placeholder_title(&search_fold(value)) {
            String::new()
        } else {
            value.to_string()
        }
    };
    title_keys(&real(title), &real(original))
}

/// Inserts folder and file entries, remembering the folders already ensured.
struct Entries<'c> {
    conn: &'c Connection,
    folders: HashSet<(i64, String)>,
}

impl<'c> Entries<'c> {
    fn new(conn: &'c Connection) -> Self {
        Self {
            conn,
            folders: HashSet::new(),
        }
    }

    fn insert(
        &self,
        source_id: i64,
        path: &str,
        is_dir: bool,
        size_bytes: i64,
        file_id: Option<i64>,
        browsed: bool,
    ) -> Result<(), StorageError> {
        let key = (
            source_id,
            folder_of_locator(path),
            file_name_of_locator(path),
        );
        self.insert_at(key, is_dir, size_bytes, file_id, browsed)
    }

    /// Inserts under `(source, folder, name)`.
    fn insert_at(
        &self,
        (source_id, folder, name): (i64, &str, &str),
        is_dir: bool,
        size_bytes: i64,
        file_id: Option<i64>,
        browsed: bool,
    ) -> Result<(), StorageError> {
        let shown = if is_dir { name } else { file_stem(name) };
        let (text, pinyin) = title_keys(shown, "");
        let depth = if folder.is_empty() {
            0
        } else {
            folder.matches('/').count() as i64 + 1
        };
        self.conn
            .prepare_cached(
                "INSERT INTO search_entries (
                    source_id, folder, name, is_dir, size_bytes, file_id, browsed,
                    depth, sort_key, search_text, search_pinyin
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (source_id, folder, name, is_dir) DO UPDATE SET
                    size_bytes = excluded.size_bytes,
                    file_id = COALESCE(excluded.file_id, file_id),
                    browsed = MAX(browsed, excluded.browsed)",
            )?
            .execute(params![
                source_id,
                folder,
                name,
                is_dir,
                size_bytes,
                file_id,
                browsed,
                depth,
                natural_sort_key(name),
                text,
                pinyin
            ])?;
        Ok(())
    }

    /// Makes sure every folder from `folder` up to the root has an entry.
    fn ensure_folders(
        &mut self,
        source_id: i64,
        folder: &str,
        browsed: bool,
    ) -> Result<(), StorageError> {
        let mut path = folder;
        while !path.is_empty() && self.folders.insert((source_id, path.to_string())) {
            self.insert(source_id, path, true, 0, None, browsed)?;
            path = folder_of_locator(path);
        }
        Ok(())
    }
}

type TitleRow = (i64, String, Option<String>);

fn dirty_titles(conn: &Connection, table: &str, kind: i64) -> Result<Vec<TitleRow>, StorageError> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT t.id, t.title, t.original_title FROM search_dirty d
         CROSS JOIN {table} t ON t.id = d.id WHERE d.kind = ?1"
    ))?;
    let rows = stmt.query_map([kind], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Computes the keys of every queued row. Cheap when nothing is queued.
pub(crate) fn flush_search_keys(conn: &Connection) -> Result<(), StorageError> {
    let pending: bool = conn
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM search_dirty)")?
        .query_row([], |row| row.get(0))?;
    if !pending {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for (table, kind) in [("movies", MOVIES), ("shows", SHOWS), ("episodes", EPISODES)] {
        let rows = dirty_titles(&tx, table, kind)?;
        let mut update = tx.prepare_cached(&format!(
            "UPDATE {table} SET search_text = ?2, search_pinyin = ?3 WHERE id = ?1"
        ))?;
        for (id, title, original) in rows {
            let original = original.unwrap_or_default();
            let (text, pinyin) = if kind == EPISODES {
                episode_keys(&title, &original)
            } else {
                title_keys(&title, &original)
            };
            update.execute(params![id, text, pinyin])?;
        }
    }
    {
        let mut stmt = tx.prepare_cached(
            "SELECT p.id, p.name FROM search_dirty d
             CROSS JOIN people p ON p.id = d.id WHERE d.kind = ?1",
        )?;
        let rows: Vec<(i64, String)> = stmt
            .query_map([PEOPLE], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut update = tx.prepare_cached("UPDATE people SET search_text = ?2 WHERE id = ?1")?;
        for (id, name) in rows {
            update.execute(params![id, join_key([search_fold(&name)])])?;
        }
    }
    {
        let mut stmt = tx.prepare_cached(
            // A media server's paths are made of ids: its files are indexed
            // under the whole path, which keeps equal names apart, and show
            // and match their display name alone. Its folders are left out.
            "SELECT f.id, f.source_id, f.locator, f.size_bytes, f.display_name,
                    s.kind IN ('jellyfin', 'emby')
             FROM search_dirty d
             CROSS JOIN files f ON f.id = d.id
             CROSS JOIN sources s ON s.id = f.source_id WHERE d.kind = ?1",
        )?;
        let rows: Vec<(i64, i64, String, i64, String, bool)> = stmt
            .query_map([FILES], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut entries = Entries::new(&tx);
        for (id, source_id, locator, size, display_name, server) in rows {
            if server {
                if !display_name.is_empty() {
                    entries.insert_at(
                        (source_id, &locator, &display_name),
                        false,
                        size,
                        Some(id),
                        false,
                    )?;
                }
                continue;
            }
            entries.insert(source_id, &locator, false, size, Some(id), false)?;
            entries.ensure_folders(source_id, folder_of_locator(&locator), false)?;
        }
    }
    tx.execute("DELETE FROM search_dirty", [])?;
    tx.commit()?;
    Ok(())
}

/// A listed child of a folder, as stored.
struct Known {
    size_bytes: i64,
    file_id: Option<i64>,
    browsed: bool,
}

fn known_children(
    conn: &Connection,
    source_id: i64,
    folder: &str,
) -> Result<HashMap<(String, bool), Known>, StorageError> {
    let mut stmt = conn.prepare_cached(
        "SELECT name, is_dir, size_bytes, file_id, browsed FROM search_entries
         WHERE source_id = ?1 AND folder = ?2",
    )?;
    let rows = stmt.query_map(params![source_id, folder], |row| {
        Ok((
            (row.get(0)?, row.get(1)?),
            Known {
                size_bytes: row.get(2)?,
                file_id: row.get(3)?,
                browsed: row.get(4)?,
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Drops what browsing alone knew about `folder` and everything under it.
fn forget_under(conn: &Connection, source_id: i64, folder: &str) -> Result<(), StorageError> {
    // '0' is the character after '/'.
    let (low, high) = (format!("{folder}/"), format!("{folder}0"));
    let under = "source_id = ?1 AND (?2 = '' OR folder = ?2 OR (folder >= ?3 AND folder < ?4))";
    conn.execute(
        &format!("DELETE FROM search_entries WHERE {under} AND file_id IS NULL AND is_dir = 0"),
        params![source_id, folder, low, high],
    )?;
    conn.execute(
        &format!("UPDATE search_entries SET browsed = 0 WHERE {under} AND browsed != 0"),
        params![source_id, folder, low, high],
    )?;
    Ok(())
}

impl VeloxDatabase {
    /// Remembers the folders and video files a browse listing showed, so
    /// search finds them without a scan. `complete` says the listing is the
    /// whole folder, so anything else remembered there is gone.
    ///
    /// Does not change the library revision, and writes nothing when the
    /// listing is already known.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn record_browsed_folder(
        &self,
        source_id: u64,
        folder: &str,
        entries: &[BrowsedEntry],
        complete: bool,
    ) -> Result<(), StorageError> {
        let folder = normalize_folder_path(folder)?;
        let source_id = source_id as i64;
        let listed: HashSet<(&str, bool)> = entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.is_dir))
            .collect();
        let changes = |conn: &Connection| -> Result<_, StorageError> {
            let known = known_children(conn, source_id, &folder)?;
            let new: Vec<&BrowsedEntry> = entries
                .iter()
                .filter(|entry| !entry.name.is_empty() && !entry.name.contains('/'))
                .filter(
                    |entry| match known.get(&(entry.name.clone(), entry.is_dir)) {
                        Some(old) => {
                            !old.browsed
                                || (old.file_id.is_none()
                                    && old.size_bytes != entry.size_bytes as i64)
                        }
                        None => true,
                    },
                )
                .collect();
            let gone: Vec<(String, bool)> = known
                .iter()
                .filter(|((name, is_dir), old)| {
                    complete && old.browsed && !listed.contains(&(name.as_str(), *is_dir))
                })
                .map(|(key, _)| key.clone())
                .collect();
            Ok((new, gone))
        };
        {
            let conn = self.read_conn()?;
            let (new, gone) = changes(&conn)?;
            if new.is_empty() && gone.is_empty() {
                return Ok(());
            }
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        let active: Option<i64> = tx
            .query_row(
                "SELECT id FROM sources WHERE id = ?1 AND removed_at_epoch_sec IS NULL",
                [source_id],
                |row| row.get(0),
            )
            .optional()?;
        if active.is_none() {
            return Ok(());
        }
        let (new, gone) = changes(&tx)?;
        let child = |name: &str| {
            if folder.is_empty() {
                name.to_string()
            } else {
                format!("{folder}/{name}")
            }
        };
        for (name, is_dir) in gone {
            if is_dir {
                forget_under(&tx, source_id, &child(&name))?;
            }
            tx.execute(
                "DELETE FROM search_entries
                 WHERE source_id = ?1 AND folder = ?2 AND name = ?3 AND is_dir = ?4
                   AND file_id IS NULL AND is_dir = 0",
                params![source_id, folder, name, is_dir],
            )?;
            tx.execute(
                "UPDATE search_entries SET browsed = 0
                 WHERE source_id = ?1 AND folder = ?2 AND name = ?3 AND is_dir = ?4",
                params![source_id, folder, name, is_dir],
            )?;
        }
        {
            let mut writer = Entries::new(&tx);
            writer.ensure_folders(source_id, &folder, true)?;
            for entry in new {
                writer.insert(
                    source_id,
                    &child(&entry.name),
                    entry.is_dir,
                    entry.size_bytes as i64,
                    None,
                    true,
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Forgets what browsing remembered at and under `folder` (the whole
    /// source when empty), for a folder that is gone or a source that now
    /// points elsewhere.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn forget_browsed(&self, source_id: u64, folder: &str) -> Result<(), StorageError> {
        let folder = normalize_folder_path(folder)?;
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        forget_under(&tx, source_id as i64, &folder)?;
        if !folder.is_empty() {
            tx.execute(
                "UPDATE search_entries SET browsed = 0
                 WHERE source_id = ?1 AND folder = ?2 AND name = ?3 AND is_dir = 1",
                params![
                    source_id as i64,
                    folder_of_locator(&folder),
                    file_name_of_locator(&folder)
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_that_only_number_the_episode_are_placeholders() {
        for title in [
            "",
            "3",
            "第 3 集",
            "第三集",
            "第12話",
            "Episode 3",
            "EP03",
            "E3",
            "S01E03",
            "第1季第3集",
            "第二季 第三集",
        ] {
            assert!(is_placeholder_title(&search_fold(title)), "{title}");
        }
        for title in [
            "第三个人",
            "雾中来客",
            "Episode of Fog",
            "第一次集合",
            "Eden",
        ] {
            assert!(!is_placeholder_title(&search_fold(title)), "{title}");
        }
    }

    #[test]
    fn only_a_short_alphanumeric_suffix_is_an_extension() {
        assert_eq!(file_stem("雾港.花絮.mkv"), "雾港.花絮");
        assert_eq!(file_stem("clip.webm"), "clip");
        assert_eq!(file_stem(".hidden"), ".hidden");
        assert_eq!(file_stem("Mr. Fog and friends"), "Mr. Fog and friends");
    }
}
