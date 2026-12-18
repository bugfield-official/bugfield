-- The exploration bag (TempPack), as the other record systems: kind 0, id the slot
-- (ItemInfo.tempPackIndex), data the ItemInfo (a stack with its amount, or a whole weapon or
-- armor piece).  Field pickups wait here until the player is back in the plaza.
CREATE TABLE temp_pack (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
