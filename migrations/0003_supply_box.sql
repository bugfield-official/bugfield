-- The keychain (supply box): when the player's next reward is ready (unix seconds, 0 = now).
ALTER TABLE players ADD COLUMN supply_box_next INTEGER NOT NULL DEFAULT 0;
