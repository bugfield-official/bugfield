-- What an operator does about a player (game/moderation). kind: ban (no login), mute (no chat),
-- friend_search and friend_add (none of either). until: unix seconds, NULL for good; since: unix
-- seconds. reason: which of the game's own reasons the player is shown (Text_Forbidden_Reason_*).
CREATE TABLE penalties (player_id INTEGER NOT NULL REFERENCES players(player_id) ON DELETE CASCADE, kind TEXT NOT NULL CHECK (kind IN ('ban', 'mute', 'friend_search', 'friend_add')), since INTEGER NOT NULL, until INTEGER, reason TEXT NOT NULL, PRIMARY KEY (player_id, kind)) WITHOUT ROWID;
-- Players to be sent away once; the server takes the rows.
CREATE TABLE kicks (player_id INTEGER PRIMARY KEY REFERENCES players(player_id) ON DELETE CASCADE);
-- Players reported by others, until an operator settles it. kind: the reason picked from the
-- game's list (protocol ReportStatus); reason: what was written; channel, said: the chat message
-- it is about (protocol ChatChannelType), if one; reported: unix seconds.
CREATE TABLE player_reports (player_id INTEGER NOT NULL REFERENCES players(player_id) ON DELETE CASCADE, reporter_id INTEGER NOT NULL REFERENCES players(player_id) ON DELETE CASCADE, kind INTEGER NOT NULL, reported INTEGER NOT NULL, reason TEXT NOT NULL, channel INTEGER NOT NULL, said TEXT NOT NULL, PRIMARY KEY (player_id, reporter_id, kind)) WITHOUT ROWID;
