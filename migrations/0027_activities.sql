-- The player's state in events (game/sign_in, ...): kind = the event type (Activity
-- NewActivityType; 1 sign-in), id = the activity id, data = its state as the client gets it
-- (sign-in: PlayerActivitySignIn {loginDay, rewardId = the days claimed as bits, initTime}).
CREATE TABLE activities (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
