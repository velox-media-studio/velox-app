//! Tables and triggers of sync. The triggers only queue what changed, so any
//! connection can write; records are built when they are asked for.

/// Milliseconds since 1970. Tests set the clock.
pub(crate) const NOW_MS: &str = "COALESCE((SELECT test_clock_ms FROM sync_config), \
     CAST(unixepoch('subsec') * 1000 AS INTEGER))";

/// Holds while a change is the user's: not a record being written back, and
/// not a row the app moves or drops by itself.
const OWN: &str = "NOT EXISTS (SELECT 1 FROM sync_mute)";

pub(crate) const KIND_SOURCE: i64 = 1;
pub(crate) const KIND_PROGRESS: i64 = 2;
pub(crate) const KIND_TRACKS: i64 = 3;
pub(crate) const KIND_SETTING: i64 = 4;

const TABLES: &str = r#"
CREATE TABLE IF NOT EXISTS sync_config (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    device_id TEXT NOT NULL,
    device_name TEXT NOT NULL DEFAULT '',
    device_model TEXT NOT NULL DEFAULT '',
    joined INTEGER NOT NULL DEFAULT 0,
    -- Rows that predate the queue have been put in it.
    swept INTEGER NOT NULL DEFAULT 0,
    -- Files up to this id have been looked up in the records. A scan adds
    -- thousands, so they are found by id and not by a trigger.
    files_seen INTEGER NOT NULL DEFAULT 0,
    -- Something was sent or applied since this device's record last went out.
    device_due INTEGER NOT NULL DEFAULT 0,
    sync_sources INTEGER NOT NULL DEFAULT 1,
    sync_progress INTEGER NOT NULL DEFAULT 1,
    sync_settings INTEGER NOT NULL DEFAULT 1,
    test_clock_ms INTEGER
);
INSERT OR IGNORE INTO sync_config (id, device_id) VALUES (0, lower(hex(randomblob(16))));
CREATE TABLE IF NOT EXISTS sync_mute (id INTEGER PRIMARY KEY CHECK (id = 0));
-- What changed and when. `fresh` is set for a change the user made now.
CREATE TABLE IF NOT EXISTS sync_dirty (
    kind INTEGER NOT NULL,
    key TEXT NOT NULL,
    changed_ms INTEGER NOT NULL,
    fresh INTEGER NOT NULL,
    PRIMARY KEY (kind, key)
) WITHOUT ROWID;
-- One row per record, as the store has it or should have it.
CREATE TABLE IF NOT EXISTS sync_records (
    name TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    modified_ms INTEGER NOT NULL,
    device_id TEXT NOT NULL,
    deleted INTEGER NOT NULL,
    server_tag BLOB,
    server_ms INTEGER,
    queued INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 1,
    movie_tmdb INTEGER,
    part INTEGER,
    show_tmdb INTEGER,
    season INTEGER,
    episode INTEGER,
    source_uuid TEXT,
    path TEXT
);
CREATE INDEX IF NOT EXISTS idx_sync_records_queued ON sync_records(queued) WHERE queued = 1;
CREATE INDEX IF NOT EXISTS idx_sync_records_kind ON sync_records(kind);
CREATE INDEX IF NOT EXISTS idx_sync_records_followed
    ON sync_records(kind) WHERE kind IN ('progress', 'tracks');
CREATE INDEX IF NOT EXISTS idx_sync_records_movie ON sync_records(movie_tmdb, part);
CREATE INDEX IF NOT EXISTS idx_sync_records_episode
    ON sync_records(show_tmdb, season, episode);
CREATE INDEX IF NOT EXISTS idx_sync_records_file ON sync_records(path) WHERE path IS NOT NULL;
-- Playback settings the app syncs, apart from those of this device alone.
CREATE TABLE IF NOT EXISTS sync_settings (name TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sync_devices (
    device_id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    model TEXT NOT NULL,
    last_sync_ms INTEGER NOT NULL
);
-- Files that appeared or gained a match while records may be waiting for them.
CREATE TABLE IF NOT EXISTS sync_arrived (file_id INTEGER PRIMARY KEY);
"#;

/// Statements that queue a change the user made now.
fn queue(kind: i64, key: &str) -> String {
    format!(
        "UPDATE sync_dirty SET changed_ms = {NOW_MS}, fresh = 1
         WHERE kind = {kind} AND key = CAST({key} AS TEXT);
         INSERT INTO sync_dirty (kind, key, changed_ms, fresh)
         SELECT {kind}, CAST({key} AS TEXT), {NOW_MS}, 1
         WHERE NOT EXISTS (
             SELECT 1 FROM sync_dirty WHERE kind = {kind} AND key = CAST({key} AS TEXT));"
    )
}

/// A statement that queues the progress of a file under the key it has now,
/// with the time the progress already had.
fn requeue_progress(files: &str) -> String {
    format!(
        "INSERT INTO sync_dirty (kind, key, changed_ms, fresh)
         SELECT {KIND_PROGRESS}, CAST(ps.file_id AS TEXT),
                CASE WHEN ps.changed_ms > 0 THEN ps.changed_ms
                     ELSE ps.updated_at_epoch_sec * 1000 END, 0
         FROM play_states ps
         WHERE ps.file_id IN ({files})
           AND NOT EXISTS (SELECT 1 FROM sync_dirty d
                           WHERE d.kind = {KIND_PROGRESS}
                             AND d.key = CAST(ps.file_id AS TEXT));"
    )
}

fn requeue_tracks(scope: &str) -> String {
    format!(
        "INSERT INTO sync_dirty (kind, key, changed_ms, fresh)
         SELECT {KIND_TRACKS}, t.scope_id || char(31) || t.slot, t.changed_ms, 0
         FROM track_choices t
         WHERE t.scope_id = {scope}
           AND NOT EXISTS (SELECT 1 FROM sync_dirty d
                           WHERE d.kind = {KIND_TRACKS}
                             AND d.key = t.scope_id || char(31) || t.slot);"
    )
}

/// A statement that notes files records may be waiting for. It costs one
/// lookup while there are no such records.
fn arrived(files: &str) -> String {
    format!(
        "INSERT INTO sync_arrived (file_id)
         SELECT id FROM files
         WHERE EXISTS (SELECT 1 FROM sync_records WHERE kind IN ('progress', 'tracks'))
           AND id IN ({files})
           AND NOT EXISTS (SELECT 1 FROM sync_arrived a WHERE a.file_id = files.id);"
    )
}

fn trigger(name: &str, event: &str, when: &str, body: &str) -> String {
    let when = if when.is_empty() {
        String::new()
    } else {
        format!("WHEN {when}\n")
    };
    format!(
        "CREATE TRIGGER IF NOT EXISTS trg_sync_{name}\nAFTER {event}\n{when}BEGIN\n{body}\nEND;\n"
    )
}

pub(crate) fn sql() -> String {
    let mut sql = TABLES.to_string();
    let mut add = |name: &str, event: &str, when: &str, body: String| {
        sql.push_str(&trigger(name, event, when, &body));
    };

    add(
        "sources_insert",
        "INSERT ON sources",
        OWN,
        queue(KIND_SOURCE, "NEW.id"),
    );
    add(
        "sources_update",
        "UPDATE OF kind, name, address, options, sort_order, removed_at_epoch_sec, \
         credential_ref ON sources",
        OWN,
        queue(KIND_SOURCE, "NEW.id"),
    );
    for table in ["library_folders", "pinned_folders"] {
        add(
            &format!("{table}_insert"),
            &format!("INSERT ON {table}"),
            OWN,
            queue(KIND_SOURCE, "NEW.source_id"),
        );
        add(
            &format!("{table}_update"),
            &format!("UPDATE ON {table}"),
            OWN,
            queue(KIND_SOURCE, "NEW.source_id"),
        );
        // Rows that go with their source are not a change of it.
        add(
            &format!("{table}_delete"),
            &format!("DELETE ON {table}"),
            &format!("{OWN} AND EXISTS (SELECT 1 FROM sources WHERE id = OLD.source_id)"),
            queue(KIND_SOURCE, "OLD.source_id"),
        );
    }

    // Played or marked here: this device is where it came from.
    let stamp = format!(
        "UPDATE play_states SET from_device = NULL, changed_ms = {NOW_MS}
         WHERE file_id = NEW.file_id;\n{}",
        queue(KIND_PROGRESS, "NEW.file_id")
    );
    add(
        "play_states_insert",
        "INSERT ON play_states",
        OWN,
        stamp.clone(),
    );
    add(
        "play_states_update",
        "UPDATE OF position_ms, duration_ms, watched, last_played_at_epoch_sec, \
         updated_at_epoch_sec ON play_states",
        OWN,
        stamp,
    );
    // A row that goes with its file was not removed by the user.
    add(
        "play_states_delete",
        "DELETE ON play_states",
        &format!("{OWN} AND EXISTS (SELECT 1 FROM files WHERE id = OLD.file_id)"),
        queue(KIND_PROGRESS, "OLD.file_id"),
    );

    let stamp = format!(
        "UPDATE track_choices SET changed_ms = {NOW_MS}
         WHERE scope_id = NEW.scope_id AND slot = NEW.slot;\n{}",
        queue(KIND_TRACKS, "NEW.scope_id || char(31) || NEW.slot")
    );
    add(
        "track_choices_insert",
        "INSERT ON track_choices",
        OWN,
        stamp.clone(),
    );
    add(
        "track_choices_update",
        "UPDATE OF choice ON track_choices",
        OWN,
        stamp,
    );
    add(
        "track_choices_delete",
        "DELETE ON track_choices",
        &format!(
            "{OWN} AND (OLD.source_id IS NULL
             OR EXISTS (SELECT 1 FROM sources WHERE id = OLD.source_id))"
        ),
        queue(KIND_TRACKS, "OLD.scope_id || char(31) || OLD.slot"),
    );

    add(
        "settings_insert",
        "INSERT ON sync_settings",
        OWN,
        queue(KIND_SETTING, "NEW.name"),
    );
    add(
        "settings_update",
        "UPDATE ON sync_settings",
        OWN,
        queue(KIND_SETTING, "NEW.name"),
    );
    add(
        "settings_delete",
        "DELETE ON sync_settings",
        OWN,
        queue(KIND_SETTING, "OLD.name"),
    );

    // A new or changed match gives progress and choices another key.
    for table in ["movie_files", "episode_files"] {
        add(
            &format!("{table}_match"),
            &format!("INSERT ON {table}"),
            "",
            format!(
                "{}\n{}",
                requeue_progress("NEW.file_id"),
                arrived("NEW.file_id")
            ),
        );
    }
    let movie_files = "SELECT file_id FROM movie_files WHERE movie_id = NEW.id";
    add(
        "movies_tmdb",
        "UPDATE OF tmdb_id ON movies",
        "NEW.tmdb_id IS NOT NULL",
        format!(
            "{}\n{}\n{}",
            requeue_progress(movie_files),
            requeue_tracks("'movie:' || NEW.id"),
            arrived(movie_files)
        ),
    );
    let show_files = "SELECT file_id FROM episode_files WHERE show_id = NEW.id";
    add(
        "shows_tmdb",
        "UPDATE OF tmdb_id ON shows",
        "NEW.tmdb_id IS NOT NULL",
        format!(
            "{}\n{}\n{}",
            requeue_progress(show_files),
            requeue_tracks("'show:' || NEW.id"),
            arrived(show_files)
        ),
    );
    add(
        "files_move",
        "UPDATE OF locator ON files",
        "NEW.locator != OLD.locator",
        format!("{}\n{}", requeue_progress("NEW.id"), arrived("NEW.id")),
    );
    add(
        "sources_uuid",
        "UPDATE OF uuid ON sources",
        "",
        arrived("SELECT id FROM files WHERE source_id = NEW.id"),
    );
    sql
}
