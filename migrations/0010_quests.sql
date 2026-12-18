-- The player's quests (PlayerMainDataRsp.quest_detail and QuestNotice), in the shape of the
-- record tables of migration 6:
--   kind 0  a quest, by quest id (data = Quest)
--   kind 1  an entry without a quest id, by its first condition id (data = Quest)
--   kind 2  a story chapter, by chapter id (data = Chapter: the stories rewarded)
--   kind 3  id 0: the daily and random quest bonus counters (data = QuestDetail, only those)
CREATE TABLE quests (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
