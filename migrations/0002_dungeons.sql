-- A player's record per dungeon (protocol DungeonData: counts, last team, the entry spot).
CREATE TABLE dungeons (
    player_id INTEGER NOT NULL REFERENCES players(player_id), dungeon_id INTEGER NOT NULL,
    data BLOB NOT NULL, PRIMARY KEY (player_id, dungeon_id));
