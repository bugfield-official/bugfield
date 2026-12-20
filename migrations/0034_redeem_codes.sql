-- Redeem codes (game/redeem): a code a player types gives them this mail, once each. code: as it
-- has to be typed, capitals included; start_time, end_time: unix seconds, NULL: no end; max_uses:
-- how many players it is for, NULL: everyone; active: 0 once switched off.
CREATE TABLE redeem_codes (code TEXT PRIMARY KEY, sender TEXT NOT NULL, title TEXT NOT NULL, content TEXT NOT NULL, items TEXT NOT NULL, keep_days INTEGER NOT NULL, start_time INTEGER NOT NULL, end_time INTEGER, max_uses INTEGER, active INTEGER NOT NULL DEFAULT 1, created INTEGER NOT NULL);
CREATE TABLE redeem_uses (code TEXT NOT NULL REFERENCES redeem_codes(code), player_id INTEGER NOT NULL REFERENCES players(player_id), used INTEGER NOT NULL, PRIMARY KEY (code, player_id));
-- The redeem code a mail came from; NULL: sent by an operator.
ALTER TABLE mail_outbox ADD COLUMN code TEXT;
