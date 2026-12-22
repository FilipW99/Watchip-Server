-- Corrections to the timing of subtitle tracks, found by syncing them to
-- the speech in the video or set by hand in the player. A cue written for
-- time t is shown at speed * t + offset_ms / 1000 seconds.
CREATE TABLE subtitle_timing (
    media_file_id INTEGER NOT NULL REFERENCES media_files(id) ON DELETE CASCADE,
    -- The track as the player names it: the stream index of an embedded
    -- track, or "x" and a hash of an external file's name.
    track_id      TEXT    NOT NULL,
    -- Size and modification time of the subtitle file (of the video, for an
    -- embedded track). A row for another version of the file is ignored.
    version       TEXT    NOT NULL,
    offset_ms     INTEGER NOT NULL DEFAULT 0,
    speed         REAL    NOT NULL DEFAULT 1,
    -- 1 when a user set the timing; automatic syncing leaves it alone.
    manual        INTEGER NOT NULL DEFAULT 0,
    -- What syncing to the speech found: 'synced', 'in_sync' or 'unsure'.
    -- NULL when it hasn't run.
    sync_result   TEXT,
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (media_file_id, track_id)
);
