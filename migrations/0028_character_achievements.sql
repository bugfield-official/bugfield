-- Character achievements and medallions (game/character_achievements): kind 0 = an achievement's
-- count (Achieve; id = the achievement, kinds counted from events only: battles won), kind 1 = a
-- medallion claimed (id = the achievement), kind 2 = a reward claimed (id = character * 100 +
-- Num), kind 3 = the paid set bought (id = the character); no data but kind 0's.
CREATE TABLE character_achievements (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
