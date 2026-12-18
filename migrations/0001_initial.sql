-- Bugfield schema, version 1.  Nested game objects the protocol already describes completely
-- (a character, an item, a scene's progress) are stored as that protocol message in `data`.
CREATE TABLE accounts (
    uid INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL,
    created INTEGER NOT NULL, last_login INTEGER);
CREATE TABLE login_tokens (
    token_hash TEXT PRIMARY KEY,                    -- sha256 of the token: the token itself is never stored
    uid INTEGER NOT NULL REFERENCES accounts(uid),
    created INTEGER NOT NULL, expires INTEGER NOT NULL);
CREATE TABLE players (
    player_id INTEGER PRIMARY KEY,
    account_uid INTEGER NOT NULL UNIQUE REFERENCES accounts(uid),
    label INTEGER NOT NULL UNIQUE,                  -- the shown UID, also the own channel's label
    name TEXT NOT NULL,
    level INTEGER NOT NULL DEFAULT 1, exp INTEGER NOT NULL DEFAULT 0,
    head INTEGER NOT NULL DEFAULT 0, sign TEXT NOT NULL DEFAULT '',
    created INTEGER NOT NULL, last_login INTEGER,
    team1 INTEGER NOT NULL DEFAULT 0, team2 INTEGER NOT NULL DEFAULT 0, team3 INTEGER NOT NULL DEFAULT 0,
    scene_id INTEGER NOT NULL, channel_id INTEGER NOT NULL,
    temp_pack_max INTEGER,
    profile BLOB NOT NULL DEFAULT x'');              -- PlayerMainDataRsp fields no rule uses yet
CREATE TABLE characters (
    player_id INTEGER NOT NULL REFERENCES players(player_id), char_id INTEGER NOT NULL,
    data BLOB NOT NULL, PRIMARY KEY (player_id, char_id));
CREATE TABLE items (
    id INTEGER PRIMARY KEY,
    player_id INTEGER NOT NULL REFERENCES players(player_id),
    item_id INTEGER NOT NULL, tag INTEGER NOT NULL,
    instance_id INTEGER NOT NULL DEFAULT 0,         -- weapons, armor, posters, pets, treasures
    num INTEGER NOT NULL DEFAULT 1,
    data BLOB NOT NULL);
CREATE INDEX items_by_player ON items (player_id, item_id);
CREATE TABLE scenes (
    player_id INTEGER NOT NULL REFERENCES players(player_id), scene_id INTEGER NOT NULL,
    process INTEGER NOT NULL DEFAULT 0,
    pos_x INTEGER, pos_y INTEGER, pos_z INTEGER, rot_x INTEGER, rot_y INTEGER, rot_z INTEGER,
    data BLOB NOT NULL, source TEXT NOT NULL,       -- 'capture' or 'config'
    PRIMARY KEY (player_id, scene_id));
CREATE TABLE legacy_replies (
    player_id INTEGER NOT NULL, msg TEXT NOT NULL, req BLOB NOT NULL, body BLOB NOT NULL,
    PRIMARY KEY (player_id, msg, req));
CREATE TABLE legacy_push (
    player_id INTEGER NOT NULL, n INTEGER NOT NULL, msg TEXT NOT NULL, body BLOB NOT NULL,
    PRIMARY KEY (player_id, n));
