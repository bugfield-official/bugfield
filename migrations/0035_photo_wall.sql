-- The Photo Wall (game/photos). The pictures are kept by code (pictures/). A code is never given
-- twice: the game keeps every picture it has shown by its address. up: 0 until the pictures are
-- kept, nobody is shown it before. shown: what was photographed (protocol PhotoDetailInfo:
-- character, weapon, outfits, camera); bytes: the pictures' size; uploaded, added, reported,
-- since: unix seconds; day: the game day's number.
CREATE TABLE photos (code INTEGER PRIMARY KEY AUTOINCREMENT, player_id INTEGER NOT NULL REFERENCES players(player_id), uploaded INTEGER NOT NULL, title TEXT NOT NULL, tag1 TEXT NOT NULL, tag2 TEXT NOT NULL, tag3 TEXT NOT NULL, shown BLOB NOT NULL, bytes INTEGER NOT NULL, up INTEGER NOT NULL DEFAULT 0, dye_copies INTEGER NOT NULL DEFAULT 0);
CREATE INDEX photos_player ON photos(player_id);
-- Pictures still to be removed: the server does it soon after a photo's row goes, whoever deleted
-- it, and tries again until it is done.
CREATE TABLE photo_trash (code INTEGER PRIMARY KEY);
CREATE TRIGGER photo_gone AFTER DELETE ON photos BEGIN INSERT OR IGNORE INTO photo_trash (code) VALUES (OLD.code); END;
CREATE TABLE photo_likes (code INTEGER NOT NULL REFERENCES photos(code) ON DELETE CASCADE, player_id INTEGER NOT NULL REFERENCES players(player_id), day INTEGER NOT NULL, PRIMARY KEY (code, player_id)) WITHOUT ROWID;
CREATE INDEX photo_likes_day ON photo_likes(day);
CREATE TABLE photo_favorites (player_id INTEGER NOT NULL REFERENCES players(player_id), code INTEGER NOT NULL REFERENCES photos(code) ON DELETE CASCADE, added INTEGER NOT NULL, PRIMARY KEY (player_id, code)) WITHOUT ROWID;
CREATE INDEX photo_favorites_code ON photo_favorites(code);
-- How many photos a player uploaded on their last day of uploading; deleting one gives none back.
CREATE TABLE photo_days (player_id INTEGER PRIMARY KEY REFERENCES players(player_id), day INTEGER NOT NULL, uploads INTEGER NOT NULL);
-- kind: the reason picked from the game's list (protocol ReportStatus); reason: what was written.
CREATE TABLE photo_reports (code INTEGER NOT NULL REFERENCES photos(code) ON DELETE CASCADE, player_id INTEGER NOT NULL REFERENCES players(player_id), reported INTEGER NOT NULL, kind INTEGER NOT NULL, reason TEXT NOT NULL, PRIMARY KEY (code, player_id)) WITHOUT ROWID;
-- Players an operator keeps from uploading.
CREATE TABLE photo_bans (player_id INTEGER PRIMARY KEY REFERENCES players(player_id), since INTEGER NOT NULL);
