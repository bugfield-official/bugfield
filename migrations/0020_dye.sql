-- Dyeing (game/dye): kind 0 the player's random-dye palette (OutfitDyeParam), kind 1 the dye in
-- hand (UnSaveOutfitDyeScheme: the colorant chosen for an outfit, and the colour once dyed); id 0.
CREATE TABLE dye (player_id INTEGER NOT NULL REFERENCES players(player_id), kind INTEGER NOT NULL, id INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (player_id, kind, id));
