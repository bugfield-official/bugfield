-- Small per-player numbers the rules keep (vitality regeneration time, today's buys, ...),
-- by name; each rule documents its names.
CREATE TABLE counters (player_id INTEGER NOT NULL REFERENCES players(player_id), name TEXT NOT NULL, value INTEGER NOT NULL, PRIMARY KEY (player_id, name));
