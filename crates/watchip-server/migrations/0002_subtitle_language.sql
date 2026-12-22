-- The subtitle language each user last chose, as an ISO 639-2/B code
-- ("swe"), "und" for subtitles without a language, or NULL for off.
ALTER TABLE users ADD COLUMN subtitle_language TEXT;
