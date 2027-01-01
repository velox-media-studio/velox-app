//! Copies of the rows one manual change can touch, and putting them back.

use crate::StorageError;
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use std::collections::BTreeSet;

/// What a change is about.
#[derive(Debug, Clone, Default)]
pub(super) struct Scope {
    pub files: BTreeSet<u64>,
    pub movies: BTreeSet<u64>,
    pub shows: BTreeSet<u64>,
    pub groups: BTreeSet<u64>,
}

const LINK_TABLES: [&str; 2] = ["movie_files", "episode_files"];

struct Rows {
    table: &'static str,
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
}

/// Opaque state needed to take back one change.
pub struct RematchUndo {
    scope: Scope,
    before: Vec<Rows>,
    files: Vec<Vec<Value>>,
    people: Rows,
    mark: String,
    /// The sync records the change wrote.
    pub(super) records: Vec<crate::sync::Written>,
}

impl std::fmt::Debug for RematchUndo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RematchUndo")
    }
}

fn list(ids: &BTreeSet<u64>) -> String {
    ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",")
}

/// Every table a change may write, with the rows of `scope` in it. Parents
/// come before children, which is the order they are inserted in.
fn selections(scope: &Scope) -> Vec<(&'static str, String)> {
    let files = list(&scope.files);
    let movies = list(&scope.movies);
    let shows = list(&scope.shows);
    let groups = list(&scope.groups);
    let owned = |kind: &str, id: &str| {
        format!(
            "({kind} = 'movie' AND {id} IN ({movies}))
             OR ({kind} = 'show' AND {id} IN ({shows}))
             OR ({kind} = 'season' AND {id} IN
                 (SELECT id FROM seasons WHERE show_id IN ({shows})))
             OR ({kind} = 'episode' AND {id} IN
                 (SELECT id FROM episodes WHERE show_id IN ({shows})))"
        )
    };
    let scopes = scope
        .movies
        .iter()
        .map(|id| format!("'movie:{id}'"))
        .chain(scope.shows.iter().map(|id| format!("'show:{id}'")))
        .collect::<Vec<_>>()
        .join(",");
    vec![
        ("movies", format!("id IN ({movies})")),
        ("movie_genres", format!("movie_id IN ({movies})")),
        ("shows", format!("id IN ({shows})")),
        ("show_genres", format!("show_id IN ({shows})")),
        ("seasons", format!("show_id IN ({shows})")),
        ("episodes", format!("show_id IN ({shows})")),
        (
            "movie_files",
            format!("movie_id IN ({movies}) OR file_id IN ({files})"),
        ),
        (
            "episode_files",
            format!("show_id IN ({shows}) OR file_id IN ({files})"),
        ),
        ("credits", owned("media_type", "media_id")),
        ("images", owned("owner_type", "owner_id")),
        ("track_choices", format!("scope_id IN ({scopes})")),
        ("review_groups", format!("id IN ({groups})")),
        ("review_candidates", format!("group_id IN ({groups})")),
        ("review_group_files", format!("group_id IN ({groups})")),
    ]
}

fn read(conn: &Connection, sql: &str) -> Result<(Vec<String>, Vec<Vec<Value>>), StorageError> {
    let mut stmt = conn.prepare(sql)?;
    let columns: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    let width = columns.len();
    let rows = stmt
        .query_map([], |row| (0..width).map(|i| row.get(i)).collect())?
        .collect::<Result<Vec<Vec<Value>>, _>>()?;
    Ok((columns, rows))
}

fn ids(conn: &Connection, sql: &str) -> Result<Vec<u64>, StorageError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
    Ok(rows
        .map(|row| row.map(|id| id as u64))
        .collect::<Result<_, _>>()?)
}

/// Adds the titles and review groups the scope's files belong to right now.
pub(super) fn widen(conn: &Connection, scope: &mut Scope) -> Result<(), StorageError> {
    let files = list(&scope.files);
    scope.movies.extend(ids(
        conn,
        &format!("SELECT movie_id FROM movie_files WHERE file_id IN ({files})"),
    )?);
    scope.shows.extend(ids(
        conn,
        &format!("SELECT show_id FROM episode_files WHERE file_id IN ({files})"),
    )?);
    scope.groups.extend(ids(
        conn,
        &format!("SELECT group_id FROM review_group_files WHERE file_id IN ({files})"),
    )?);
    Ok(())
}

/// The decisions in the scope. A later change to any of them makes the undo
/// out of date; details that background work fills in do not.
fn mark(conn: &Connection, scope: &Scope) -> Result<String, StorageError> {
    let files = list(&scope.files);
    let movies = list(&scope.movies);
    let shows = list(&scope.shows);
    let queries = [
        format!(
            "SELECT id, match_state, match_changed_at_ms FROM files
             WHERE id IN ({files}) ORDER BY id"
        ),
        format!(
            "SELECT file_id, movie_id FROM movie_files
             WHERE movie_id IN ({movies}) OR file_id IN ({files}) ORDER BY file_id"
        ),
        format!(
            "SELECT file_id, episode_id FROM episode_files
             WHERE show_id IN ({shows}) OR file_id IN ({files}) ORDER BY file_id, episode_id"
        ),
        format!("SELECT id, tmdb_id, match_status FROM movies WHERE id IN ({movies}) ORDER BY id"),
        format!("SELECT id, tmdb_id, match_status FROM shows WHERE id IN ({shows}) ORDER BY id"),
        format!(
            "SELECT f.file_id, g.muted FROM review_group_files f
             JOIN review_groups g ON g.id = f.group_id
             WHERE f.file_id IN ({files}) ORDER BY f.file_id"
        ),
    ];
    let mut out = String::new();
    for sql in queries {
        out.push_str(&format!("{:?};", read(conn, &sql)?.1));
    }
    Ok(out)
}

fn credited(scope: &Scope, column: &str) -> String {
    let condition = selections(scope)
        .into_iter()
        .find(|(table, _)| *table == "credits")
        .map_or_else(|| "0".into(), |(_, condition)| condition);
    format!("SELECT {column} FROM credits WHERE {condition}")
}

pub(super) struct Before {
    scope: Scope,
    rows: Vec<Rows>,
    files: Vec<Vec<Value>>,
    people: Rows,
}

pub(super) fn capture(conn: &Connection, scope: Scope) -> Result<Before, StorageError> {
    let mut rows = Vec::new();
    for (table, condition) in selections(&scope) {
        let (columns, found) = read(conn, &format!("SELECT * FROM {table} WHERE {condition}"))?;
        rows.push(Rows {
            table,
            columns,
            rows: found,
        });
    }
    let files = read(
        conn,
        &format!(
            "SELECT id, match_state, linked, match_changed_at_ms FROM files WHERE id IN ({})",
            list(&scope.files)
        ),
    )?
    .1;
    // Replacing credits drops people nobody else refers to, so they are
    // part of what has to come back.
    let (columns, found) = read(
        conn,
        &format!(
            "SELECT * FROM people WHERE id IN ({})",
            credited(&scope, "person_id")
        ),
    )?;
    let people = Rows {
        table: "people",
        columns,
        rows: found,
    };
    Ok(Before {
        scope,
        rows,
        files,
        people,
    })
}

impl Before {
    /// Called once the change has been made.
    pub(super) fn finish(self, conn: &Connection) -> Result<RematchUndo, StorageError> {
        let mark = mark(conn, &self.scope)?;
        Ok(RematchUndo {
            scope: self.scope,
            before: self.rows,
            files: self.files,
            people: self.people,
            mark,
            records: Vec::new(),
        })
    }
}

/// Puts the rows back. Returns false, changing nothing, if the same files or
/// titles were changed since.
pub(super) fn restore(conn: &Connection, undo: &RematchUndo) -> Result<bool, StorageError> {
    if mark(conn, &undo.scope)? != undo.mark {
        return Ok(false);
    }
    // The rows come back as they were, times included: nothing here is a
    // choice the user makes or drops now.
    crate::sync::muted(conn, || put_back(conn, undo))?;
    crate::sync::take_back(conn, &undo.records)?;
    Ok(true)
}

fn put_back(conn: &Connection, undo: &RematchUndo) -> Result<(), StorageError> {
    let credited_now = ids(conn, &credited(&undo.scope, "person_id"))?;
    // Children first; images and credits before the seasons and episodes
    // their conditions look through.
    let selections = selections(&undo.scope);
    let first = ["images", "credits"];
    let ordered = selections
        .iter()
        .filter(|(table, _)| first.contains(table))
        .chain(
            selections
                .iter()
                .rev()
                .filter(|(table, _)| !first.contains(table)),
        );
    let condition_of = |name: &str| {
        selections
            .iter()
            .find(|(table, _)| *table == name)
            .map_or("0", |(_, condition)| condition.as_str())
    };
    crate::links::clear_links_for_restore_in_tx(
        conn,
        condition_of("movie_files"),
        condition_of("episode_files"),
    )?;
    for (table, condition) in ordered.filter(|(table, _)| !LINK_TABLES.contains(table)) {
        conn.execute(&format!("DELETE FROM {table} WHERE {condition}"), [])?;
    }
    for id in credited_now {
        conn.execute(
            "DELETE FROM people WHERE id = ?1
               AND NOT EXISTS (SELECT 1 FROM credits WHERE person_id = ?1)",
            [id as i64],
        )?;
    }
    let moved = restore_people(conn, &undo.people)?;
    for rows in &undo.before {
        // Review files go in last: linking a file or changing its state
        // removes them.
        if rows.table == "credits" {
            insert(conn, &remapped(rows, &moved))?;
        } else if LINK_TABLES.contains(&rows.table) {
            for row in &rows.rows {
                let movie = rows.table == "movie_files";
                crate::links::restore_link_row_in_tx(conn, movie, &rows.columns, row)?;
            }
        } else if rows.table != "review_group_files" {
            insert(conn, rows)?;
        }
    }
    for file in &undo.files {
        crate::links::restore_file_state_in_tx(conn, &file[0], &file[1], &file[2], &file[3])?;
    }
    for rows in &undo.before {
        if rows.table == "review_group_files" {
            insert(conn, rows)?;
        }
    }
    Ok(())
}

/// Puts back the people who are gone. Returns new ids for those whose old id
/// now belongs to someone else.
fn restore_people(conn: &Connection, people: &Rows) -> Result<Vec<(Value, Value)>, StorageError> {
    let name = people.columns.iter().position(|column| column == "name");
    let mut moved = Vec::new();
    let (Some(name), Some(id)) = (name, people.columns.iter().position(|c| c == "id")) else {
        return Ok(moved);
    };
    for row in &people.rows {
        let holder: Option<String> = conn
            .query_row("SELECT name FROM people WHERE id = ?1", [&row[id]], |r| {
                r.get(0)
            })
            .optional()?;
        let mut one = Rows {
            table: people.table,
            columns: people.columns.clone(),
            rows: vec![row.clone()],
        };
        match holder {
            None => insert(conn, &one)?,
            Some(holder) if Value::Text(holder.clone()) == row[name] => {}
            Some(_) => {
                one.columns.remove(id);
                one.rows[0].remove(id);
                insert(conn, &one)?;
                moved.push((row[id].clone(), Value::Integer(conn.last_insert_rowid())));
            }
        }
    }
    Ok(moved)
}

fn remapped(credits: &Rows, moved: &[(Value, Value)]) -> Rows {
    let person = credits.columns.iter().position(|c| c == "person_id");
    let mut rows = credits.rows.clone();
    if let Some(person) = person {
        for row in &mut rows {
            if let Some((_, new)) = moved.iter().find(|(old, _)| *old == row[person]) {
                row[person] = new.clone();
            }
        }
    }
    Rows {
        table: credits.table,
        columns: credits.columns.clone(),
        rows,
    }
}

fn insert(conn: &Connection, rows: &Rows) -> Result<(), StorageError> {
    if rows.rows.is_empty() {
        return Ok(());
    }
    let marks = vec!["?"; rows.columns.len()].join(", ");
    let mut stmt = conn.prepare(&format!(
        "INSERT INTO {} ({}) VALUES ({marks})",
        rows.table,
        rows.columns.join(", ")
    ))?;
    for row in &rows.rows {
        stmt.execute(params_from_iter(row))?;
    }
    Ok(())
}
