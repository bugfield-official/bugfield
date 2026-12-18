-- The wishing trees' opened boxes (game/bless_trees): kind 0, id = the tree (BlessingTree
-- ID), data = PlayerBlessTreeInfo {treeIds: the boxes opened, in opening order}.
CREATE TABLE bless_trees (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
