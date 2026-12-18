-- Every column that names another player links to it.  A friend who is no Bugfield player is
-- dropped; from here a friend is a Bugfield player:
-- friends.id references players, and the row keeps only the relationship (FriendBriefInfo's
-- alias, tag, intimacy, background); the friend's own card is built from their player row.
-- Private chat names both players; the outbox names its player (NULL: every player).
CREATE TABLE friends_new (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL REFERENCES players(player_id), data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
INSERT INTO friends_new SELECT f.* FROM friends f WHERE f.id IN (SELECT player_id FROM players);
DROP TABLE friends;
ALTER TABLE friends_new RENAME TO friends;

CREATE TABLE private_chat_new (id INTEGER PRIMARY KEY, sender INTEGER NOT NULL REFERENCES players(player_id), receiver INTEGER NOT NULL REFERENCES players(player_id), sent_ms INTEGER NOT NULL, unread INTEGER NOT NULL, data BLOB NOT NULL);
INSERT INTO private_chat_new SELECT * FROM private_chat;
DROP TABLE private_chat;
ALTER TABLE private_chat_new RENAME TO private_chat;
CREATE INDEX private_chat_pair ON private_chat (sender, receiver, sent_ms);
CREATE INDEX private_chat_unread ON private_chat (receiver, unread);

CREATE TABLE mail_outbox_new (id INTEGER PRIMARY KEY, player_id INTEGER REFERENCES players(player_id), sender TEXT NOT NULL, title TEXT NOT NULL, content TEXT NOT NULL, items TEXT NOT NULL DEFAULT '', keep_days INTEGER NOT NULL DEFAULT 30, created INTEGER NOT NULL, delivered INTEGER);
INSERT INTO mail_outbox_new SELECT id, player_id, sender, title, content, items, keep_days, created, delivered FROM mail_outbox;
DROP TABLE mail_outbox;
ALTER TABLE mail_outbox_new RENAME TO mail_outbox;
