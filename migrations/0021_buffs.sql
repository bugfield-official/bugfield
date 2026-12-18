-- Timed buffs (game/buffs): kind = BuffSystemType (2 life: food), id = the buff, data = Buff
-- {buffId, endTime}.  Ended buffs are deleted when they end or at the next login.
CREATE TABLE buffs (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
