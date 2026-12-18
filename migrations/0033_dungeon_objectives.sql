-- Where a player stands on each Aberrant Field objective (game/aberrant): kind = the dungeon,
-- id = the objective (its Achieve condition), data = Achieve{achieveId, count}, count never past
-- the objective's target.
CREATE TABLE dungeon_objectives (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
