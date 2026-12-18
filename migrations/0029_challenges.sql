-- Field challenges (game/challenge): kind 0 = a challenge's best time (id = the challenge, data =
-- PlayerChallengeInfo {challenge_id, use_time in ms}).
CREATE TABLE challenges (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
