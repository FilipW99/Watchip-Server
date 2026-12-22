-- Whether the player goes on to the next episode by itself when one ends.
ALTER TABLE users ADD COLUMN autoplay_next INTEGER NOT NULL DEFAULT 1;
