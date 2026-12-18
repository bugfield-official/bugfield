-- Accounts the launcher logs into: a password, and the launchers that stay logged in.
ALTER TABLE accounts ADD COLUMN password_hash TEXT;  -- Argon2id PHC string; NULL: no password yet
CREATE TABLE account_devices (
    token_hash TEXT PRIMARY KEY,                      -- sha256 of the device token: never the token
    uid INTEGER NOT NULL REFERENCES accounts(uid),
    created INTEGER NOT NULL, expires INTEGER NOT NULL);
CREATE INDEX account_devices_uid ON account_devices(uid);
