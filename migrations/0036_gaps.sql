-- Gaps (game/gaps). found: a gap a player uncovered and has not opened yet, until when (ms).
CREATE TABLE gaps_found (player_id INTEGER PRIMARY KEY REFERENCES players(player_id) ON DELETE CASCADE, gap INTEGER NOT NULL, until INTEGER NOT NULL);
-- An opened gap: its owner and when they opened it name it (ms); finish: when it is done (ms). It
-- goes once everyone in it has their reward.
CREATE TABLE gaps (owner INTEGER NOT NULL REFERENCES players(player_id) ON DELETE CASCADE, opened INTEGER NOT NULL, gap INTEGER NOT NULL, finish INTEGER NOT NULL, PRIMARY KEY (owner, opened)) WITHOUT ROWID;
-- Who is in it, the owner too, since when (ms), and whether they have their reward.
CREATE TABLE gap_members (owner INTEGER NOT NULL, opened INTEGER NOT NULL, player_id INTEGER NOT NULL REFERENCES players(player_id) ON DELETE CASCADE, joined INTEGER NOT NULL, rewarded INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (owner, opened, player_id), FOREIGN KEY (owner, opened) REFERENCES gaps(owner, opened) ON DELETE CASCADE) WITHOUT ROWID;
CREATE INDEX gap_members_player ON gap_members(player_id);
