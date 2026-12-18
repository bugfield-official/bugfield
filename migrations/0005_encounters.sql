-- A player's field encounters (protocol BattleEncounterData): the state they left it in and
-- when they cleared it (it is ready again after the encounter's CD).
CREATE TABLE encounters (
    player_id INTEGER NOT NULL REFERENCES players(player_id),
    encounter_id INTEGER NOT NULL,
    state INTEGER NOT NULL,                    -- BattleState
    finished_at INTEGER NOT NULL DEFAULT 0,    -- unix seconds of the last clear
    PRIMARY KEY (player_id, encounter_id));
