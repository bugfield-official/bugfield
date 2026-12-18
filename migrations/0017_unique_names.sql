-- Player names are unique (a taken one is answered DUPLICATED_NAME; the server
-- checks first, this index is the backstop).  Players not yet named ('') are exempt.  Where
-- players share a name, the first keeps it and the others' are cleared, so the game asks them
-- for a new one at their next login.
UPDATE players SET name = '' WHERE name <> '' AND player_id NOT IN
    (SELECT MIN(player_id) FROM players WHERE name <> '' GROUP BY name);
CREATE UNIQUE INDEX players_name ON players (name) WHERE name <> '';
