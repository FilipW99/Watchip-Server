-- Video files the last scan found but couldn't place, such as an episode
-- without a season and episode number in its name, so admins can see them
-- without reading the log.
CREATE TABLE skipped_files (
    library_id INTEGER NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    path       TEXT    NOT NULL,
    -- Why, in words for the admin.
    reason     TEXT    NOT NULL,
    -- When a scan first skipped it.
    found_at   INTEGER NOT NULL,
    PRIMARY KEY (library_id, path)
);
