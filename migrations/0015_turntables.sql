-- Gachapons (turntables), as the other record systems: kind 0: PlayerActivityTurntable, id the
-- activity (pieces left, the first-draw discount); kind 1: TurntableDrawRecord, id the draw
-- number (activity * 1_000_000 + n), the draw history.
CREATE TABLE turntables (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
