-- What the player has unlocked for chat and emotes (sent at login).  Same shape as
-- the record tables of migration 6, data always empty (the id is the whole record):
--   kind 0  an action unlocked by an achievement (AchieveActionUnLockNotice.actionIdLst)
--   kind 1  an action learned from another player (AchieveActionUnLockNotice.studyAction)
--   kind 2  a chat sticker (ChatUnLockExpressionNotice.expressionId)
CREATE TABLE unlocks (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
