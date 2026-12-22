-- Subtitles downloaded from online sources, so Watchip knows which files
-- it wrote (and may replace) and what it already found.
CREATE TABLE downloaded_subtitles (
    id            INTEGER PRIMARY KEY,
    media_file_id INTEGER NOT NULL REFERENCES media_files(id) ON DELETE CASCADE,
    path          TEXT    NOT NULL UNIQUE,
    language      TEXT    NOT NULL,
    provider      TEXT    NOT NULL,
    provider_id   TEXT    NOT NULL,
    -- 1 when downloaded automatically, 0 when picked by a user.
    automatic     INTEGER NOT NULL DEFAULT 0,
    downloaded_at INTEGER NOT NULL
);
CREATE INDEX downloaded_subtitles_file ON downloaded_subtitles(media_file_id);

-- When automatic downloading last looked for a language for a file, so
-- files without subtitles online aren't searched over and over.
CREATE TABLE subtitle_searches (
    media_file_id INTEGER NOT NULL REFERENCES media_files(id) ON DELETE CASCADE,
    language      TEXT    NOT NULL,
    searched_at   INTEGER NOT NULL,
    PRIMARY KEY (media_file_id, language)
);
