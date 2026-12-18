-- The chests a player opened inside Aberrant Fields (game/dungeon): kind = the dungeon, id = the
-- chest's index in the field's list (data/cfg/AberrantFields.json), data empty.  An opened
-- chest stays open.
CREATE TABLE dungeon_chests (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
