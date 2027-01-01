use crate::sync;
use crate::StorageError;
use rusqlite::Connection;
use velox_model::library::{IN_PROGRESS_MIN_POSITION_MS, WATCHED_PERCENT};

pub(crate) const CURRENT_SCHEMA_VERSION: i64 = 2;

/// The fingerprint of version 1 as released, kept in `PRAGMA application_id`.
///
/// A database that carries it holds a user's library: it is never replaced, and
/// every schema change needs a new version and an upgrade step. A version 1
/// database with any other value was made by a build from before the release;
/// see `set_aside`.
///
/// Never change the value, nor anything version 1 is built from.
pub(crate) const RELEASED_V1_FINGERPRINT: i32 = 1120885151;

/// The fingerprint of version 2, which is not released: while it may change, a
/// database built from other statements is carried into a new one.
pub(crate) const UNRELEASED_V2_FINGERPRINT: i32 = -597_614_663;

const MIGRATION_V2: &str = r#"
-- `Title (Year).mkv` for a media server file, whose path is made of ids.
ALTER TABLE files ADD COLUMN display_name TEXT NOT NULL DEFAULT '';
-- The name, without folders, of a media server's file on its own disk, which
-- tells when a folder source holds the same file.
ALTER TABLE files ADD COLUMN server_file_name TEXT NOT NULL DEFAULT '';
CREATE INDEX idx_files_size ON files(size_bytes);
CREATE INDEX idx_movies_original_year ON movies(original_search, year);

-- What each server item became in the library, with the values the entry had
-- before this server wrote to it and the values it wrote, both JSON.
CREATE TABLE server_items (
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    item_id TEXT NOT NULL,
    owner_type TEXT NOT NULL,
    owner_id INTEGER NOT NULL,
    prior TEXT NOT NULL DEFAULT '{}',
    written TEXT NOT NULL DEFAULT '{}',
    PRIMARY KEY (source_id, item_id, owner_type, owner_id)
);
CREATE INDEX idx_server_items_owner ON server_items(owner_type, owner_id);

-- The playback state last seen on the server.
CREATE TABLE server_play_states (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    position_ms INTEGER NOT NULL DEFAULT 0,
    watched INTEGER NOT NULL DEFAULT 0,
    last_played_at_epoch_sec INTEGER,
    -- Changes made here that the server has not been told about, counted so
    -- that one made while sending is kept.
    dirty INTEGER NOT NULL DEFAULT 0,
    -- When the last of them was made.
    changed_at_epoch_sec INTEGER NOT NULL DEFAULT 0,
    -- Whether the columns above came from the server.
    seen INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_server_play_states_unsent ON server_play_states (file_id)
    WHERE dirty > 0;

-- Every way of changing the playback state of a server file marks it. Writes
-- that come from the server take the mark back in the same transaction.
CREATE TRIGGER trg_play_states_server_insert
AFTER INSERT ON play_states
WHEN EXISTS (SELECT 1 FROM files f JOIN sources s ON s.id = f.source_id
             WHERE f.id = NEW.file_id AND s.kind IN ('jellyfin', 'emby'))
BEGIN
    INSERT INTO server_play_states (file_id, dirty, changed_at_epoch_sec)
    VALUES (NEW.file_id, 1, NEW.updated_at_epoch_sec)
    ON CONFLICT (file_id) DO UPDATE SET
        dirty = dirty + 1, changed_at_epoch_sec = excluded.changed_at_epoch_sec;
END;

CREATE TRIGGER trg_play_states_server_update
AFTER UPDATE OF position_ms, watched, last_played_at_epoch_sec ON play_states
WHEN EXISTS (SELECT 1 FROM files f JOIN sources s ON s.id = f.source_id
             WHERE f.id = NEW.file_id AND s.kind IN ('jellyfin', 'emby'))
BEGIN
    INSERT INTO server_play_states (file_id, dirty, changed_at_epoch_sec)
    VALUES (NEW.file_id, 1, NEW.updated_at_epoch_sec)
    ON CONFLICT (file_id) DO UPDATE SET
        dirty = dirty + 1, changed_at_epoch_sec = excluded.changed_at_epoch_sec;
END;

-- A file being removed is gone from `files` by now, so nothing is marked.
CREATE TRIGGER trg_play_states_server_delete
AFTER DELETE ON play_states
WHEN EXISTS (SELECT 1 FROM files f JOIN sources s ON s.id = f.source_id
             WHERE f.id = OLD.file_id AND s.kind IN ('jellyfin', 'emby'))
BEGIN
    INSERT INTO server_play_states (file_id, dirty, changed_at_epoch_sec)
    VALUES (OLD.file_id, 1, CAST(strftime('%s', 'now') AS INTEGER))
    ON CONFLICT (file_id) DO UPDATE SET
        dirty = dirty + 1, changed_at_epoch_sec = excluded.changed_at_epoch_sec;
END;

CREATE TRIGGER trg_movies_server_cleanup
AFTER DELETE ON movies
BEGIN
    DELETE FROM server_items WHERE owner_type = 'movie' AND owner_id = OLD.id;
END;

CREATE TRIGGER trg_shows_server_cleanup
AFTER DELETE ON shows
BEGIN
    DELETE FROM server_items WHERE owner_type = 'show' AND owner_id = OLD.id;
END;

CREATE TRIGGER trg_seasons_server_cleanup
AFTER DELETE ON seasons
BEGIN
    DELETE FROM server_items WHERE owner_type = 'season' AND owner_id = OLD.id;
END;

CREATE TRIGGER trg_episodes_server_cleanup
AFTER DELETE ON episodes
BEGIN
    DELETE FROM server_items WHERE owner_type = 'episode' AND owner_id = OLD.id;
END;

DROP TRIGGER trg_files_search_update;
CREATE TRIGGER trg_files_search_update
AFTER UPDATE OF locator, display_name ON files
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 5, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 5 AND id = NEW.id);
END;

CREATE TRIGGER trg_files_display_name_changed
AFTER UPDATE OF display_name ON files
WHEN NEW.display_name != OLD.display_name
BEGIN
    DELETE FROM search_entries WHERE file_id = OLD.id AND browsed = 0;
END;
"#;

const MIGRATION_V1_TEMPLATE: &str = r#"
DROP TABLE IF EXISTS playback_progress;

-- What the user chose, one row per selection. `choice` is JSON.
CREATE TABLE IF NOT EXISTS track_choices (
    scope_id TEXT NOT NULL,
    slot TEXT NOT NULL,
    choice TEXT NOT NULL,
    -- Set for folders, so that their choices go with the source.
    source_id INTEGER REFERENCES sources(id) ON DELETE CASCADE,
    -- When it was last chosen, on whichever device.
    changed_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scope_id, slot)
);
CREATE INDEX IF NOT EXISTS idx_track_choices_source ON track_choices(source_id);

-- Audio and subtitle delay of one file.
CREATE TABLE IF NOT EXISTS file_delays (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    audio_delay_ms INTEGER NOT NULL DEFAULT 0,
    subtitle_delay_ms INTEGER NOT NULL DEFAULT 0
);

-- The black bars in one file's picture: each side as a part, 0 to 1, of the
-- upright picture, and the source rectangle left after cutting them, all zero
-- when nothing is cut.
CREATE TABLE IF NOT EXISTS file_bars (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    bar_top REAL NOT NULL,
    bar_bottom REAL NOT NULL,
    bar_left REAL NOT NULL,
    bar_right REAL NOT NULL,
    crop_x INTEGER NOT NULL,
    crop_y INTEGER NOT NULL,
    crop_width INTEGER NOT NULL,
    crop_height INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at_epoch_sec INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS library_revision (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    revision INTEGER NOT NULL
);
INSERT OR IGNORE INTO library_revision (id, revision) VALUES (0, 0);

CREATE TABLE IF NOT EXISTS sources (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    address TEXT NOT NULL,
    options TEXT NOT NULL DEFAULT '',
    credential_ref TEXT,
    removed_at_epoch_sec INTEGER,
    sort_order INTEGER NOT NULL DEFAULT 0,
    available INTEGER NOT NULL DEFAULT 1,
    last_scan_at_epoch_sec INTEGER,
    last_scan_status TEXT,
    last_scan_message TEXT,
    created_at_epoch_sec INTEGER NOT NULL,
    last_connected_at_epoch_sec INTEGER,
    -- Set once, when a whole-source scan has first both listed every folder
    -- and finished recognizing what it found.
    first_full_scan_at_epoch_sec INTEGER,
    -- The same on every device that syncs this source.
    uuid TEXT NOT NULL DEFAULT (lower(hex(randomblob(16))))
);
CREATE INDEX IF NOT EXISTS idx_sources_sort ON sources(sort_order, id);
CREATE INDEX IF NOT EXISTS idx_sources_address ON sources(kind, address);
CREATE UNIQUE INDEX IF NOT EXISTS idx_sources_uuid ON sources(uuid);

CREATE TABLE IF NOT EXISTS scans (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    scope TEXT NOT NULL DEFAULT '',
    started_at_epoch_sec INTEGER NOT NULL,
    finished_at_epoch_sec INTEGER,
    status TEXT NOT NULL,
    files_seen INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_scans_source_status ON scans(source_id, status);

CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    locator TEXT NOT NULL,
    folder TEXT NOT NULL DEFAULT '',
    size_bytes INTEGER NOT NULL DEFAULT 0,
    modified_at_epoch_sec INTEGER,
    etag TEXT,
    duration_ms INTEGER,
    width INTEGER,
    height INTEGER,
    video_codec TEXT,
    hdr_format TEXT,
    audio_codec TEXT,
    audio_channels INTEGER,
    bit_rate_bps INTEGER,
    has_atmos INTEGER NOT NULL DEFAULT 0,
    frame_rate_milli INTEGER,
    has_hdr10_plus INTEGER NOT NULL DEFAULT 0,
    best_audio TEXT,
    best_audio_channels INTEGER,
    first_seen_at_epoch_sec INTEGER NOT NULL,
    missing_since_epoch_sec INTEGER,
    seen_in_scan INTEGER NOT NULL DEFAULT 0,
    -- 0: header not read yet, 1: read, 2: cannot be read until the file changes.
    probed INTEGER NOT NULL DEFAULT 0,
    -- Kept by triggers: the file belongs to a movie or an episode.
    linked INTEGER NOT NULL DEFAULT 0,
    match_state TEXT NOT NULL DEFAULT 'pending',
    in_library INTEGER NOT NULL DEFAULT 0,
    -- When the user last decided what this file is, or took that back.
    match_changed_at_ms INTEGER,
    UNIQUE(source_id, locator)
);
CREATE INDEX IF NOT EXISTS idx_files_folder ON files(source_id, folder, locator);
CREATE INDEX IF NOT EXISTS idx_files_missing ON files(missing_since_epoch_sec);
CREATE INDEX IF NOT EXISTS idx_files_match_state ON files(match_state, id);
CREATE INDEX IF NOT EXISTS idx_files_media_info
    ON files(source_id, linked DESC, first_seen_at_epoch_sec DESC, id DESC)
    WHERE probed = 0 AND in_library != 0 AND missing_since_epoch_sec IS NULL;

CREATE TABLE IF NOT EXISTS file_tracks (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    ordering INTEGER NOT NULL,
    stream_index INTEGER NOT NULL,
    language TEXT,
    title TEXT,
    codec TEXT,
    profile TEXT,
    channels INTEGER,
    is_default INTEGER NOT NULL DEFAULT 0,
    is_forced INTEGER NOT NULL DEFAULT 0,
    is_external INTEGER NOT NULL DEFAULT 0,
    external_path TEXT,
    PRIMARY KEY (file_id, kind, ordering, stream_index)
);
CREATE INDEX IF NOT EXISTS idx_file_tracks_file ON file_tracks(file_id, ordering);

CREATE TABLE IF NOT EXISTS library_folders (
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    included INTEGER NOT NULL,
    kind TEXT NOT NULL DEFAULT 'auto',
    PRIMARY KEY (source_id, path)
);

CREATE TABLE IF NOT EXISTS pinned_folders (
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (source_id, path)
);
CREATE INDEX IF NOT EXISTS idx_pinned_folders_sort ON pinned_folders(sort_order, source_id, path);

CREATE TABLE IF NOT EXISTS scan_seen_files (
    scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE,
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    is_new INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scan_id, file_id)
);
CREATE INDEX IF NOT EXISTS idx_scan_seen_file ON scan_seen_files(file_id);

CREATE TABLE IF NOT EXISTS folder_attachments (
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    modified_at_epoch_sec INTEGER,
    etag TEXT,
    PRIMARY KEY (source_id, folder, name)
);
CREATE INDEX IF NOT EXISTS idx_folder_attachments_folder
    ON folder_attachments(source_id, folder);

CREATE TABLE IF NOT EXISTS play_states (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    position_ms INTEGER NOT NULL DEFAULT 0,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    watched INTEGER NOT NULL DEFAULT 0,
    last_played_at_epoch_sec INTEGER,
    updated_at_epoch_sec INTEGER NOT NULL,
    -- The other device this came from; cleared when it changes here.
    from_device TEXT,
    changed_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_play_states_last_played
    ON play_states(last_played_at_epoch_sec, file_id);

CREATE TABLE IF NOT EXISTS movies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    original_title TEXT,
    sort_title TEXT NOT NULL,
    year INTEGER,
    overview TEXT,
    runtime_ms INTEGER,
    rating REAL,
    tmdb_id INTEGER,
    imdb_id TEXT,
    match_status TEXT NOT NULL DEFAULT 'unmatched',
    added_at_epoch_sec INTEGER NOT NULL,
    needs_completion INTEGER NOT NULL DEFAULT 0,
    completion_attempt_at_epoch_sec INTEGER,
    completion_attempts INTEGER NOT NULL DEFAULT 0,
    title_search TEXT NOT NULL DEFAULT '',
    original_search TEXT NOT NULL DEFAULT '',
    sort_key TEXT NOT NULL DEFAULT '',
    title_pinyin TEXT NOT NULL DEFAULT '',
    title_initials TEXT NOT NULL DEFAULT '',
    original_pinyin TEXT NOT NULL DEFAULT '',
    original_initials TEXT NOT NULL DEFAULT '',
    search_text TEXT NOT NULL DEFAULT '',
    search_pinyin TEXT NOT NULL DEFAULT '',
    is_animation INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_movies_tmdb ON movies(tmdb_id);
CREATE INDEX IF NOT EXISTS idx_movies_title_year_match ON movies(title_search, year);
CREATE INDEX IF NOT EXISTS idx_movies_imdb ON movies(imdb_id);
CREATE INDEX IF NOT EXISTS idx_movies_added ON movies(added_at_epoch_sec, id);
CREATE INDEX IF NOT EXISTS idx_movies_year ON movies(year, id);
CREATE INDEX IF NOT EXISTS idx_movies_rating ON movies(rating, id);

CREATE TABLE IF NOT EXISTS movie_genres (
    movie_id INTEGER NOT NULL REFERENCES movies(id) ON DELETE CASCADE,
    genre TEXT NOT NULL,
    PRIMARY KEY (movie_id, genre)
);

CREATE TABLE IF NOT EXISTS movie_files (
    file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    movie_id INTEGER NOT NULL REFERENCES movies(id) ON DELETE CASCADE,
    part INTEGER,
    added_at_epoch_sec INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_movie_files_movie ON movie_files(movie_id);

CREATE TABLE IF NOT EXISTS shows (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    original_title TEXT,
    sort_title TEXT NOT NULL,
    year INTEGER,
    overview TEXT,
    rating REAL,
    tmdb_id INTEGER,
    imdb_id TEXT,
    match_status TEXT NOT NULL DEFAULT 'unmatched',
    added_at_epoch_sec INTEGER NOT NULL,
    needs_completion INTEGER NOT NULL DEFAULT 0,
    completion_attempt_at_epoch_sec INTEGER,
    completion_attempts INTEGER NOT NULL DEFAULT 0,
    latest_episode_added_at_epoch_sec INTEGER NOT NULL DEFAULT 0,
    title_search TEXT NOT NULL DEFAULT '',
    original_search TEXT NOT NULL DEFAULT '',
    sort_key TEXT NOT NULL DEFAULT '',
    title_pinyin TEXT NOT NULL DEFAULT '',
    title_initials TEXT NOT NULL DEFAULT '',
    original_pinyin TEXT NOT NULL DEFAULT '',
    original_initials TEXT NOT NULL DEFAULT '',
    search_text TEXT NOT NULL DEFAULT '',
    search_pinyin TEXT NOT NULL DEFAULT '',
    is_animation INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_shows_tmdb ON shows(tmdb_id);
CREATE INDEX IF NOT EXISTS idx_shows_title_year_match ON shows(title_search, year);
CREATE INDEX IF NOT EXISTS idx_shows_imdb ON shows(imdb_id);
CREATE INDEX IF NOT EXISTS idx_shows_added ON shows(added_at_epoch_sec, id);
CREATE INDEX IF NOT EXISTS idx_shows_latest_episode_added
    ON shows(latest_episode_added_at_epoch_sec, id);
CREATE INDEX IF NOT EXISTS idx_shows_year ON shows(year, id);
CREATE INDEX IF NOT EXISTS idx_shows_rating ON shows(rating, id);

CREATE TABLE IF NOT EXISTS show_genres (
    show_id INTEGER NOT NULL REFERENCES shows(id) ON DELETE CASCADE,
    genre TEXT NOT NULL,
    PRIMARY KEY (show_id, genre)
);

CREATE TABLE IF NOT EXISTS seasons (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    show_id INTEGER NOT NULL REFERENCES shows(id) ON DELETE CASCADE,
    season_number INTEGER NOT NULL,
    title TEXT,
    overview TEXT,
    UNIQUE(show_id, season_number)
);
CREATE INDEX IF NOT EXISTS idx_seasons_show ON seasons(show_id, season_number);

CREATE TABLE IF NOT EXISTS episodes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    show_id INTEGER NOT NULL REFERENCES shows(id) ON DELETE CASCADE,
    season_id INTEGER NOT NULL REFERENCES seasons(id) ON DELETE CASCADE,
    season_number INTEGER NOT NULL,
    episode_number INTEGER NOT NULL,
    title TEXT NOT NULL,
    original_title TEXT,
    overview TEXT,
    runtime_ms INTEGER,
    rating REAL,
    tmdb_id INTEGER,
    match_status TEXT NOT NULL DEFAULT 'unmatched',
    added_at_epoch_sec INTEGER NOT NULL,
    first_file_added_at_epoch_sec INTEGER,
    search_text TEXT NOT NULL DEFAULT '',
    search_pinyin TEXT NOT NULL DEFAULT '',
    UNIQUE(show_id, season_number, episode_number)
);
CREATE INDEX IF NOT EXISTS idx_episodes_show ON episodes(show_id, season_number, episode_number);
CREATE INDEX IF NOT EXISTS idx_episodes_tmdb ON episodes(tmdb_id);
CREATE INDEX IF NOT EXISTS idx_episodes_search
    ON episodes(search_text, search_pinyin, show_id, season_number, episode_number, title);

CREATE TABLE IF NOT EXISTS episode_files (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    episode_id INTEGER NOT NULL REFERENCES episodes(id) ON DELETE CASCADE,
    show_id INTEGER,
    season_number INTEGER,
    PRIMARY KEY (file_id, episode_id)
);
CREATE INDEX IF NOT EXISTS idx_episode_files_episode
    ON episode_files(episode_id, file_id);
CREATE INDEX IF NOT EXISTS idx_episode_files_show_file
    ON episode_files(show_id, file_id);
CREATE INDEX IF NOT EXISTS idx_episode_files_show_cover
    ON episode_files(show_id, episode_id, season_number, file_id);

CREATE TRIGGER IF NOT EXISTS trg_episode_files_fill_show
AFTER INSERT ON episode_files
BEGIN
    UPDATE episode_files
    SET show_id = (SELECT show_id FROM episodes WHERE id = NEW.episode_id),
        season_number = (SELECT season_number FROM episodes WHERE id = NEW.episode_id)
    WHERE rowid = NEW.rowid;
END;

CREATE TRIGGER IF NOT EXISTS trg_episodes_sync_episode_files
AFTER UPDATE OF show_id, season_number ON episodes
BEGIN
    UPDATE episode_files
    SET show_id = NEW.show_id,
        season_number = NEW.season_number
    WHERE episode_id = NEW.id;
END;

CREATE TABLE IF NOT EXISTS people (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    name_search TEXT NOT NULL,
    search_text TEXT NOT NULL DEFAULT '',
    tmdb_id INTEGER,
    imdb_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_people_name_search ON people(name_search);
CREATE INDEX IF NOT EXISTS idx_people_tmdb ON people(tmdb_id);
CREATE INDEX IF NOT EXISTS idx_people_search ON people(search_text, name);
CREATE INDEX IF NOT EXISTS idx_people_imdb ON people(imdb_id);

CREATE TABLE IF NOT EXISTS credits (
    media_type TEXT NOT NULL,
    media_id INTEGER NOT NULL,
    person_id INTEGER NOT NULL REFERENCES people(id) ON DELETE CASCADE,
    role TEXT NOT NULL DEFAULT '',
    department TEXT NOT NULL DEFAULT '',
    character_name TEXT NOT NULL DEFAULT '',
    ordering INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (media_type, media_id, person_id, role, character_name)
);
CREATE INDEX IF NOT EXISTS idx_credits_media ON credits(media_type, media_id, ordering);
CREATE INDEX IF NOT EXISTS idx_credits_person ON credits(person_id, media_type, media_id);

CREATE TABLE IF NOT EXISTS images (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner_type TEXT NOT NULL,
    owner_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    remote_url TEXT,
    local_path TEXT,
    width INTEGER,
    height INTEGER,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    last_used_at_epoch_sec INTEGER NOT NULL,
    user_generated INTEGER NOT NULL DEFAULT 0,
    created_at_epoch_sec INTEGER NOT NULL,
    source_id INTEGER REFERENCES sources(id) ON DELETE CASCADE,
    source_path TEXT,
    source_size_bytes INTEGER,
    source_modified_at_epoch_sec INTEGER,
    source_etag TEXT,
    sidecar_rank INTEGER NOT NULL DEFAULT 0,
    covers_width INTEGER
);
CREATE INDEX IF NOT EXISTS idx_images_owner ON images(owner_type, owner_id, kind);
CREATE INDEX IF NOT EXISTS idx_images_remote ON images(remote_url);
CREATE INDEX IF NOT EXISTS idx_images_source ON images(source_id, source_path);
CREATE INDEX IF NOT EXISTS idx_images_local ON images(local_path);

CREATE TRIGGER IF NOT EXISTS trg_movie_files_link
AFTER INSERT ON movie_files
BEGIN
    UPDATE files SET linked = 1 WHERE id = NEW.file_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_movie_files_unlink
AFTER DELETE ON movie_files
BEGIN
    UPDATE files SET linked =
        EXISTS (SELECT 1 FROM movie_files WHERE file_id = OLD.file_id)
        OR EXISTS (SELECT 1 FROM episode_files WHERE file_id = OLD.file_id)
    WHERE id = OLD.file_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_episode_files_link
AFTER INSERT ON episode_files
BEGIN
    UPDATE files SET linked = 1 WHERE id = NEW.file_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_episode_files_unlink
AFTER DELETE ON episode_files
BEGIN
    UPDATE files SET linked =
        EXISTS (SELECT 1 FROM movie_files WHERE file_id = OLD.file_id)
        OR EXISTS (SELECT 1 FROM episode_files WHERE file_id = OLD.file_id)
    WHERE id = OLD.file_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_files_match_changed
AFTER UPDATE OF match_state ON files
WHEN NEW.match_state = 'manual' OR OLD.match_state = 'manual'
BEGIN
    UPDATE files
    SET match_changed_at_ms = CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)
    WHERE id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_files_delete_cleanup
AFTER DELETE ON files
BEGIN
    DELETE FROM images WHERE owner_type = 'file' AND owner_id = OLD.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_movies_delete_cleanup
AFTER DELETE ON movies
BEGIN
    DELETE FROM movie_genres WHERE movie_id = OLD.id;
    DELETE FROM credits WHERE media_type = 'movie' AND media_id = OLD.id;
    DELETE FROM images WHERE owner_type = 'movie' AND owner_id = OLD.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_shows_delete_cleanup
AFTER DELETE ON shows
BEGIN
    DELETE FROM show_genres WHERE show_id = OLD.id;
    DELETE FROM credits WHERE media_type = 'show' AND media_id = OLD.id;
    DELETE FROM images WHERE owner_type = 'show' AND owner_id = OLD.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_seasons_delete_cleanup
AFTER DELETE ON seasons
BEGIN
    DELETE FROM credits WHERE media_type = 'season' AND media_id = OLD.id;
    DELETE FROM images WHERE owner_type = 'season' AND owner_id = OLD.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_episodes_delete_cleanup
AFTER DELETE ON episodes
BEGIN
    DELETE FROM credits WHERE media_type = 'episode' AND media_id = OLD.id;
    DELETE FROM images WHERE owner_type = 'episode' AND owner_id = OLD.id;
END;

CREATE TABLE IF NOT EXISTS review_groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    folder TEXT NOT NULL DEFAULT '',
    target TEXT NOT NULL DEFAULT 'unknown',
    title TEXT NOT NULL DEFAULT '',
    year INTEGER,
    reason TEXT NOT NULL,
    muted INTEGER NOT NULL DEFAULT 0,
    known_show_tmdb_id INTEGER,
    query_key TEXT NOT NULL DEFAULT '',
    last_attempt_at_epoch_sec INTEGER NOT NULL,
    created_at_epoch_sec INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_review_groups_source ON review_groups(source_id, muted, id);
CREATE TABLE IF NOT EXISTS review_group_files (
    group_id INTEGER NOT NULL REFERENCES review_groups(id) ON DELETE CASCADE,
    file_id INTEGER NOT NULL UNIQUE REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY (group_id, file_id)
);
CREATE INDEX IF NOT EXISTS idx_review_group_files_file ON review_group_files(file_id);
CREATE TABLE IF NOT EXISTS review_candidates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id INTEGER NOT NULL REFERENCES review_groups(id) ON DELETE CASCADE,
    target TEXT NOT NULL,
    tmdb_id INTEGER NOT NULL,
    title TEXT NOT NULL,
    original_title TEXT,
    year INTEGER,
    overview TEXT,
    poster_path TEXT,
    seasons TEXT NOT NULL DEFAULT '[]',
    reasons TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS idx_review_candidates_group ON review_candidates(group_id, id);

CREATE TABLE IF NOT EXISTS tmdb_show_cache (
    tmdb_id INTEGER NOT NULL,
    language TEXT NOT NULL,
    fetched_at_epoch_sec INTEGER NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (tmdb_id, language)
);
CREATE TABLE IF NOT EXISTS tmdb_season_cache (
    tmdb_id INTEGER NOT NULL,
    season_number INTEGER NOT NULL,
    language TEXT NOT NULL,
    fetched_at_epoch_sec INTEGER NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (tmdb_id, season_number, language)
);

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_group_files
AFTER DELETE ON review_group_files
WHEN NOT EXISTS (SELECT 1 FROM review_group_files WHERE group_id = OLD.group_id)
BEGIN
    DELETE FROM review_groups WHERE id = OLD.group_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_movie_files
AFTER INSERT ON movie_files
BEGIN
    DELETE FROM review_group_files WHERE file_id = NEW.file_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_episode_files
AFTER INSERT ON episode_files
BEGIN
    DELETE FROM review_group_files WHERE file_id = NEW.file_id;
END;

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_files
AFTER DELETE ON files
BEGIN
    DELETE FROM review_group_files WHERE file_id = OLD.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_source_removed
AFTER UPDATE OF removed_at_epoch_sec ON sources
WHEN NEW.removed_at_epoch_sec IS NOT NULL
BEGIN
    DELETE FROM review_groups WHERE source_id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_file_missing
AFTER UPDATE OF missing_since_epoch_sec ON files
WHEN NEW.missing_since_epoch_sec IS NOT NULL
BEGIN
    DELETE FROM review_group_files WHERE file_id = NEW.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_review_cleanup_match_state
AFTER UPDATE OF match_state ON files
WHEN NEW.match_state IN ('auto', 'manual', 'ignored')
BEGIN
    DELETE FROM review_group_files WHERE file_id = NEW.id;
END;

-- Search. Names of folders and video files, seen by a scan, a playback or a
-- visit while browsing. Whether an entry still exists is checked when it is
-- about to be shown.
CREATE TABLE IF NOT EXISTS search_entries (
    id INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    folder TEXT NOT NULL,
    name TEXT NOT NULL,
    is_dir INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    file_id INTEGER,
    browsed INTEGER NOT NULL DEFAULT 0,
    depth INTEGER NOT NULL,
    sort_key TEXT NOT NULL,
    search_text TEXT NOT NULL,
    search_pinyin TEXT NOT NULL,
    UNIQUE(source_id, folder, name, is_dir)
);
CREATE INDEX IF NOT EXISTS idx_search_entries_file ON search_entries(file_id);
CREATE INDEX IF NOT EXISTS idx_files_hidden
    ON files(missing_since_epoch_sec, in_library, id)
    WHERE in_library = 0 OR missing_since_epoch_sec IS NOT NULL;

-- Rows whose search keys are out of date. The triggers only queue them, so any
-- connection can write; the keys are computed when the write connection is
-- released.
CREATE TABLE IF NOT EXISTS search_dirty (
    kind INTEGER NOT NULL,
    id INTEGER NOT NULL,
    PRIMARY KEY (kind, id)
) WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS trg_movies_search_insert
AFTER INSERT ON movies
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 1, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 1 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_movies_search_update
AFTER UPDATE OF title, original_title ON movies
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 1, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 1 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_shows_search_insert
AFTER INSERT ON shows
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 2, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 2 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_shows_search_update
AFTER UPDATE OF title, original_title ON shows
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 2, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 2 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_episodes_search_insert
AFTER INSERT ON episodes
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 3, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 3 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_episodes_search_update
AFTER UPDATE OF title, original_title ON episodes
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 3, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 3 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_people_search_insert
AFTER INSERT ON people
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 4, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 4 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_people_search_update
AFTER UPDATE OF name ON people
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 4, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 4 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_files_search_insert
AFTER INSERT ON files
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 5, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 5 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_files_search_update
AFTER UPDATE OF locator ON files
BEGIN
    INSERT INTO search_dirty (kind, id)
    SELECT 5, NEW.id
    WHERE NOT EXISTS (SELECT 1 FROM search_dirty WHERE kind = 5 AND id = NEW.id);
END;

CREATE TRIGGER IF NOT EXISTS trg_files_search_delete
AFTER DELETE ON files
BEGIN
    DELETE FROM search_entries WHERE file_id = OLD.id AND browsed = 0;
    UPDATE search_entries SET file_id = NULL WHERE file_id = OLD.id;
END;

CREATE TRIGGER IF NOT EXISTS trg_files_search_move
AFTER UPDATE OF locator ON files
WHEN NEW.locator != OLD.locator
BEGIN
    DELETE FROM search_entries WHERE file_id = OLD.id AND browsed = 0;
    UPDATE search_entries SET file_id = NULL WHERE file_id = OLD.id;
END;

CREATE VIEW IF NOT EXISTS present_files AS
SELECT f.*
FROM files f
JOIN sources s ON s.id = f.source_id
WHERE f.missing_since_epoch_sec IS NULL
  AND s.removed_at_epoch_sec IS NULL;

CREATE VIEW IF NOT EXISTS library_files AS
SELECT * FROM present_files WHERE in_library != 0;

CREATE VIEW IF NOT EXISTS movie_watched AS
SELECT
    mf.movie_id AS movie_id,
    MAX(CASE
        WHEN ps.watched != 0
          OR (ps.duration_ms > 0
              AND ps.position_ms * 100 >= ps.duration_ms * __WATCHED_PERCENT__)
        THEN 1 ELSE 0
    END) AS watched
FROM movie_files mf
JOIN play_states ps ON ps.file_id = mf.file_id
GROUP BY mf.movie_id;

CREATE VIEW IF NOT EXISTS movie_play AS
WITH movie_files_ranked AS MATERIALIZED (
    SELECT
        mf.movie_id AS movie_id,
        ps.file_id AS file_id,
        ps.position_ms AS position_ms,
        ps.duration_ms AS duration_ms,
        ps.last_played_at_epoch_sec AS last_played_at_epoch_sec,
        ps.updated_at_epoch_sec AS updated_at_epoch_sec,
        CASE
            WHEN ps.watched != 0
              OR (ps.duration_ms > 0
                  AND ps.position_ms * 100 >= ps.duration_ms * __WATCHED_PERCENT__)
            THEN 1 ELSE 0
        END AS file_watched,
        ROW_NUMBER() OVER (
            PARTITION BY mf.movie_id
            ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                     ps.last_played_at_epoch_sec DESC,
                     ps.updated_at_epoch_sec DESC,
                     ps.file_id DESC
        ) AS rn
    FROM play_states ps
    CROSS JOIN movie_files mf ON mf.file_id = ps.file_id
),
movie_totals AS MATERIALIZED (
    SELECT movie_id, MAX(file_watched) AS watched
    FROM movie_files_ranked
    GROUP BY movie_id
)
SELECT
    r.movie_id AS movie_id,
    r.file_id AS file_id,
    r.position_ms AS position_ms,
    r.duration_ms AS duration_ms,
    COALESCE(t.watched, 0) AS watched,
    r.last_played_at_epoch_sec AS last_played_at_epoch_sec,
    r.updated_at_epoch_sec AS updated_at_epoch_sec
FROM movie_files_ranked r
LEFT JOIN movie_totals t ON t.movie_id = r.movie_id
WHERE r.rn = 1;

CREATE VIEW IF NOT EXISTS episode_watched AS
SELECT
    ef.episode_id AS episode_id,
    MAX(CASE
        WHEN ps.watched != 0
          OR (ps.duration_ms > 0
              AND ps.position_ms * 100 >= ps.duration_ms * __WATCHED_PERCENT__)
        THEN 1 ELSE 0
    END) AS watched
FROM episode_files ef
JOIN play_states ps ON ps.file_id = ef.file_id
GROUP BY ef.episode_id;

CREATE VIEW IF NOT EXISTS episode_play AS
WITH episode_files_ranked AS MATERIALIZED (
    SELECT
        ef.episode_id AS episode_id,
        ps.file_id AS file_id,
        ps.position_ms AS position_ms,
        ps.duration_ms AS duration_ms,
        ps.last_played_at_epoch_sec AS last_played_at_epoch_sec,
        ps.updated_at_epoch_sec AS updated_at_epoch_sec,
        CASE
            WHEN ps.watched != 0
              OR (ps.duration_ms > 0
                  AND ps.position_ms * 100 >= ps.duration_ms * __WATCHED_PERCENT__)
            THEN 1 ELSE 0
        END AS file_watched,
        ROW_NUMBER() OVER (
            PARTITION BY ef.episode_id
            ORDER BY ps.last_played_at_epoch_sec IS NULL ASC,
                     ps.last_played_at_epoch_sec DESC,
                     ps.updated_at_epoch_sec DESC,
                     ps.file_id DESC
        ) AS rn
    FROM play_states ps
    CROSS JOIN episode_files ef ON ef.file_id = ps.file_id
),
episode_totals AS MATERIALIZED (
    SELECT episode_id, MAX(file_watched) AS watched
    FROM episode_files_ranked
    GROUP BY episode_id
)
SELECT
    r.episode_id AS episode_id,
    r.file_id AS file_id,
    r.position_ms AS position_ms,
    r.duration_ms AS duration_ms,
    COALESCE(t.watched, 0) AS watched,
    r.last_played_at_epoch_sec AS last_played_at_epoch_sec,
    r.updated_at_epoch_sec AS updated_at_epoch_sec
FROM episode_files_ranked r
LEFT JOIN episode_totals t ON t.episode_id = r.episode_id
WHERE r.rn = 1;
"#;

fn migration_v1() -> String {
    MIGRATION_V1_TEMPLATE
        .replace("__WATCHED_PERCENT__", &WATCHED_PERCENT.to_string())
        .replace(
            "__MIN_POSITION_MS__",
            &IN_PROGRESS_MIN_POSITION_MS.to_string(),
        )
        + &sync::schema_sql()
}

/// Identifies the statements of version 1 (32-bit FNV-1a), to check that they
/// are still the released ones.
#[cfg(test)]
fn fingerprint() -> i32 {
    let hash = migration_v1().bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    hash as i32
}

/// One transactional schema migration step.
pub(crate) struct MigrationStep {
    pub(crate) version: i64,
    pub(crate) apply: fn(&rusqlite::Transaction<'_>) -> Result<(), StorageError>,
}

fn apply_v1(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
    tx.execute_batch(&migration_v1())?;
    tx.pragma_update(None, "application_id", RELEASED_V1_FINGERPRINT)?;
    Ok(())
}

fn apply_v2(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
    tx.execute_batch(MIGRATION_V2)?;
    tx.pragma_update(None, "application_id", UNRELEASED_V2_FINGERPRINT)?;
    Ok(())
}

const MIGRATIONS: &[MigrationStep] = &[
    MigrationStep {
        version: 1,
        apply: apply_v1,
    },
    MigrationStep {
        version: 2,
        apply: apply_v2,
    },
];

/// Applies all pending migration steps up to `current_version`, each inside its
/// own transaction so partial upgrades are never persisted.
pub(crate) fn apply_migrations(
    conn: &mut Connection,
    steps: &[MigrationStep],
    current_version: i64,
) -> Result<(), StorageError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > current_version {
        return Err(StorageError::UnsupportedSchemaVersion {
            found: version,
            supported: current_version,
        });
    }
    for step in steps {
        if step.version > version && step.version <= current_version {
            let tx = conn.transaction()?;
            (step.apply)(&tx)?;
            tx.pragma_update(None, "user_version", step.version)?;
            tx.commit()?;
        }
    }
    Ok(())
}

/// Applies the schema. Version 1 is released: a schema change appends a
/// [`MigrationStep`] to [`MIGRATIONS`] and raises [`CURRENT_SCHEMA_VERSION`].
pub(crate) fn migrate(conn: &mut Connection) -> Result<(), StorageError> {
    apply_migrations(conn, MIGRATIONS, CURRENT_SCHEMA_VERSION)
}

/// Builds version 1 alone, which the rows of a pre-release version 1 database
/// are carried into before any upgrade step runs.
pub(crate) fn migrate_to_v1(conn: &mut Connection) -> Result<(), StorageError> {
    apply_migrations(conn, MIGRATIONS, 1)
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn the_statements_of_version_1_are_the_released_ones() {
        assert_eq!(
            fingerprint(),
            RELEASED_V1_FINGERPRINT,
            "schema version 1 is released and must not change: put the change in a \
             version 2 migration step instead"
        );
    }

    fn version_2_fingerprint() -> i32 {
        let hash = MIGRATION_V2.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        hash as i32
    }

    #[test]
    fn the_fingerprint_of_version_2_follows_its_statements() {
        assert_eq!(version_2_fingerprint(), UNRELEASED_V2_FINGERPRINT);
    }

    fn structure(conn: &Connection) -> Vec<(String, String)> {
        conn.prepare("SELECT name, COALESCE(sql, '') FROM sqlite_master ORDER BY name")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_version_1_database_upgrades_without_losing_a_row() {
        let mut conn = Connection::open_in_memory().expect("in-memory db");
        migrate_to_v1(&mut conn).expect("v1 init");
        conn.execute_batch(
            "INSERT INTO sources (id, kind, name, address, created_at_epoch_sec)
                 VALUES (1, 'local', 'a', '/a', 1);
             INSERT INTO files (id, source_id, locator, first_seen_at_epoch_sec)
                 VALUES (7, 1, 'a.mkv', 1);
             INSERT INTO play_states (file_id, position_ms, updated_at_epoch_sec)
                 VALUES (7, 5000, 1);
             INSERT INTO movies (id, title, sort_title, added_at_epoch_sec)
                 VALUES (3, 'A', 'a', 1);
             INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec) VALUES (7, 3, 1);",
        )
        .expect("seed");
        migrate(&mut conn).expect("upgrade");
        for table in ["sources", "files", "play_states", "movies", "movie_files"] {
            let rows: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("count");
            assert_eq!(rows, 1, "{table}");
        }
        let name: String = conn
            .query_row("SELECT display_name FROM present_files", [], |row| {
                row.get(0)
            })
            .expect("new column through the old view");
        assert_eq!(name, "");

        let mut fresh = Connection::open_in_memory().expect("in-memory db");
        migrate(&mut fresh).expect("v2 init");
        assert_eq!(structure(&fresh), structure(&conn));
    }

    #[test]
    fn failed_migration_step_rolls_back_user_version_and_ddl() {
        let mut conn = Connection::open_in_memory().expect("in-memory db");
        migrate_to_v1(&mut conn).expect("v1 init");

        fn failing_v2(tx: &rusqlite::Transaction<'_>) -> Result<(), StorageError> {
            tx.execute_batch("CREATE TABLE half_applied (id INTEGER PRIMARY KEY);")?;
            Err(StorageError::InvalidState(
                "simulated upgrade failure".into(),
            ))
        }

        let steps = [
            MigrationStep {
                version: 1,
                apply: apply_v1,
            },
            MigrationStep {
                version: 2,
                apply: failing_v2,
            },
        ];
        assert!(apply_migrations(&mut conn, &steps, 2).is_err());

        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, 1);

        let exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'half_applied'",
                [],
                |row| row.get(0),
            )
            .expect("table check");
        assert_eq!(exists, 0);
    }
}
