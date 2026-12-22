-- Keyframes of files without a seek index (MPEG-TS, AVI, ...), found by
-- reading the whole file once so that their video can be copied into
-- streams. Kept until the file's size or modification time changes.
CREATE TABLE keyframe_scans (
    file_id    INTEGER PRIMARY KEY REFERENCES media_files(id) ON DELETE CASCADE,
    size       INTEGER NOT NULL,
    mtime      INTEGER NOT NULL,
    -- ffmpeg's start time of the file, in seconds.
    start_secs REAL,
    -- Keyframe times in seconds, as little-endian 64-bit floats; NULL when
    -- the scan failed.
    times      BLOB,
    error      TEXT,
    scanned_at INTEGER NOT NULL
);
