-- Watchip initial schema.
-- Timestamps are stored as Unix seconds (INTEGER).

CREATE TABLE users (
    id            INTEGER PRIMARY KEY,
    username      TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT    NOT NULL,
    is_admin      INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL
);

-- Login sessions. Only a SHA-256 hash of each token is stored.
CREATE TABLE auth_sessions (
    token_hash   TEXT    PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_name  TEXT,
    created_at   INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL
);
CREATE INDEX auth_sessions_user ON auth_sessions(user_id);

-- Server-wide settings edited from the web client (key/value).
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE libraries (
    id           INTEGER PRIMARY KEY,
    name         TEXT    NOT NULL,
    kind         TEXT    NOT NULL CHECK (kind IN ('movies', 'shows')),
    created_at   INTEGER NOT NULL,
    last_scan_at INTEGER
);

CREATE TABLE library_paths (
    id         INTEGER PRIMARY KEY,
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    path       TEXT    NOT NULL,
    UNIQUE (library_id, path)
);

-- Everything browsable: movies, shows, seasons and episodes.
-- match_key identifies an item within its library across scans
-- (e.g. normalised "title|year" for movies, the show folder for shows).
CREATE TABLE items (
    id              INTEGER PRIMARY KEY,
    library_id      INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    kind            TEXT    NOT NULL CHECK (kind IN ('movie', 'show', 'season', 'episode')),
    parent_id       INTEGER REFERENCES items(id) ON DELETE CASCADE,
    match_key       TEXT    NOT NULL,
    title           TEXT    NOT NULL,
    sort_title      TEXT    NOT NULL,
    original_title  TEXT,
    year            INTEGER,
    season_number   INTEGER,
    episode_number  INTEGER,
    overview        TEXT,
    tagline         TEXT,
    genres          TEXT,           -- JSON array of strings
    rating          REAL,
    runtime_minutes INTEGER,
    release_date    TEXT,
    poster_path     TEXT,           -- TMDB image path, e.g. "/abc.jpg"
    backdrop_path   TEXT,
    still_path      TEXT,
    tmdb_id         INTEGER,
    imdb_id         TEXT,
    metadata_status TEXT    NOT NULL DEFAULT 'pending'
                    CHECK (metadata_status IN ('pending', 'matched', 'unmatched', 'error', 'locked')),
    metadata_updated_at INTEGER,
    added_at        INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL,
    UNIQUE (library_id, match_key)
);
CREATE INDEX items_library_kind ON items(library_id, kind);
CREATE INDEX items_parent ON items(parent_id);
CREATE INDEX items_added ON items(added_at);

-- Files on disk. A movie can have several versions; an episode usually one.
CREATE TABLE media_files (
    id             INTEGER PRIMARY KEY,
    item_id        INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    library_id     INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    path           TEXT    NOT NULL UNIQUE,
    size           INTEGER NOT NULL,
    mtime          INTEGER NOT NULL,
    container      TEXT,
    duration_secs  REAL,
    bitrate        INTEGER,
    video_codec    TEXT,
    video_profile  TEXT,
    pix_fmt        TEXT,
    width          INTEGER,
    height         INTEGER,
    audio_codec    TEXT,
    audio_channels INTEGER,
    streams        TEXT,            -- JSON array of probed streams
    probe_error    TEXT,
    probed_at      INTEGER,
    added_at       INTEGER NOT NULL
);
CREATE INDEX media_files_item ON media_files(item_id);
CREATE INDEX media_files_library ON media_files(library_id);

-- Per-user playback position and watched flag.
CREATE TABLE watch_state (
    user_id         INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    item_id         INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    position_secs   REAL    NOT NULL DEFAULT 0,
    duration_secs   REAL,
    watched         INTEGER NOT NULL DEFAULT 0,
    play_count      INTEGER NOT NULL DEFAULT 0,
    last_watched_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, item_id)
);
CREATE INDEX watch_state_recent ON watch_state(user_id, last_watched_at);
