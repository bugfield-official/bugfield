-- Mail written by operator tools for the server to deliver.
-- The server takes the rows within seconds: player_id NULL is every player.  items is
-- "itemId:count,itemId:count" (stackable items); keep_days how long the mail stays.
CREATE TABLE mail_outbox (id INTEGER PRIMARY KEY, player_id INTEGER, sender TEXT NOT NULL, title TEXT NOT NULL, content TEXT NOT NULL, items TEXT NOT NULL DEFAULT '', keep_days INTEGER NOT NULL DEFAULT 30, created INTEGER NOT NULL);
