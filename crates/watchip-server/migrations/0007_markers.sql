-- Intros and end credits found in episodes, for the players' Skip intro
-- button and for showing Up next when the credits start. Times are in
-- seconds from the start of the file, as positions in the players are.
CREATE TABLE media_markers (
    media_file_id INTEGER NOT NULL REFERENCES media_files(id) ON DELETE CASCADE,
    kind          TEXT    NOT NULL CHECK (kind IN ('intro', 'credits')),
    start_secs    REAL    NOT NULL,
    end_secs      REAL    NOT NULL,
    -- How it was found: 'chapters' (a chapter's name), 'audio' (music the
    -- episode shares with others of the show) or 'video' (the picture).
    source        TEXT    NOT NULL,
    PRIMARY KEY (media_file_id, kind)
);

-- Which files have been looked at for intros and credits. A file is looked
-- at again when it changes, when the episodes it was compared with change
-- (a new episode arrives next to it), or when detection improves.
CREATE TABLE marker_scans (
    media_file_id INTEGER PRIMARY KEY REFERENCES media_files(id) ON DELETE CASCADE,
    size          INTEGER NOT NULL,
    mtime         INTEGER NOT NULL,
    -- A hash of the ids, sizes and modification times of the files it was
    -- compared with.
    compared      TEXT    NOT NULL,
    -- The version of the detection that looked at it.
    version       INTEGER NOT NULL,
    error         TEXT,
    scanned_at    INTEGER NOT NULL
);
