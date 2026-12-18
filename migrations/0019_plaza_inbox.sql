-- What happened in a player's plaza while they were offline: visits and likes, summed into the
-- "visits and Likes" mail (Mail 11) at their next login and cleared.
CREATE TABLE plaza_inbox (owner_id INTEGER PRIMARY KEY REFERENCES players(player_id), visits INTEGER NOT NULL, likes INTEGER NOT NULL);
