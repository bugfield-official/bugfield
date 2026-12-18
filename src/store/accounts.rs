//! Accounts, login tokens, and the launchers that stay logged in (device tokens).

use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::{Account, Db, FIRST_ACCOUNT, Result};
use crate::log::unix_now;

/// The most launchers one account stays logged in on; a new one pushes out the oldest.
pub const MAX_DEVICES: usize = 10;

/// An account as its password login needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub uid: i64,
    pub name: String,
    /// Argon2id PHC string; `None` until a password is set.
    pub password_hash: Option<String>,
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

impl Db {
    pub fn account_by_name(&self, name: &str) -> Result<Option<Account>> {
        self.conn
            .query_row("SELECT uid, name FROM accounts WHERE name=?", [name], |r| {
                Ok(Account {
                    uid: r.get(0)?,
                    name: r.get(1)?,
                })
            })
            .optional()
    }

    pub fn create_account(&self, name: &str) -> Result<i64> {
        let max: Option<i64> = self
            .conn
            .query_row("SELECT MAX(uid) FROM accounts", [], |r| r.get(0))?;
        let uid = max.unwrap_or(FIRST_ACCOUNT - 1) + 1;
        self.conn.execute(
            "INSERT INTO accounts (uid, name, created) VALUES (?,?,?)",
            params![uid, name, unix_now()],
        )?;
        Ok(uid)
    }

    /// A new login token for the account, valid for `ttl` seconds.
    ///
    /// Issuing one revokes the account's older tokens (one active login per account). Only its
    /// hash is stored. Call inside a transaction.
    pub fn issue_token(&self, uid: i64, ttl: i64, token: &str) -> Result<()> {
        let now = unix_now();
        self.conn.execute(
            "DELETE FROM login_tokens WHERE uid=? OR expires<=?",
            params![uid, now],
        )?;
        self.conn.execute(
            "INSERT INTO login_tokens VALUES (?,?,?,?)",
            params![token_hash(token), uid, now, now + ttl],
        )?;
        self.conn.execute(
            "UPDATE accounts SET last_login=? WHERE uid=?",
            params![now, uid],
        )?;
        Ok(())
    }

    /// True only for a token issued to this account that has not expired or been replaced.
    ///
    /// The gate checks it at every VerifyLoginToken (login and reconnect); see
    /// [`Self::renew_tokens`] for how long it lasts.
    pub fn token_valid(&self, uid: i64, token: &str) -> Result<bool> {
        if token.is_empty() {
            return Ok(false);
        }
        let row: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT uid, expires FROM login_tokens WHERE token_hash=?",
                [token_hash(token)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(matches!(row, Some((u, exp)) if u == uid && exp > unix_now()))
    }

    /// Keeps each account's current login token good until `ttl` seconds from now (never
    /// shorter): a game login lasts while its player is online and `ttl` after, so the game can
    /// log in again after a restart, a dropped connection or the title screen. An ended token
    /// (expired, replaced, logged out) stays ended. Returns how many were renewed. Call inside a
    /// transaction for many accounts.
    pub fn renew_tokens(&self, uids: &[i64], ttl: i64) -> Result<usize> {
        let now = unix_now();
        let mut renew = self.conn.prepare_cached(
            "UPDATE login_tokens SET expires=MAX(expires, ?1) WHERE uid=?2 AND expires>?3",
        )?;
        let mut renewed = 0;
        for uid in uids {
            renewed += renew.execute(params![now + ttl, uid, now])?;
        }
        Ok(renewed)
    }

    /// When the account's current login token stops working (unix seconds); `None` without one.
    pub fn token_expires(&self, uid: i64) -> Result<Option<i64>> {
        self.conn.query_row(
            "SELECT MAX(expires) FROM login_tokens WHERE uid=? AND expires>?",
            params![uid, unix_now()],
            |r| r.get(0),
        )
    }

    pub fn expire_tokens(&self, uid: i64) -> Result<()> {
        self.conn
            .execute("UPDATE login_tokens SET expires=0 WHERE uid=?", [uid])
            .map(|_| ())
    }

    /// The account whose name is `name` in any letter case (names are told apart only by
    /// more than case).
    pub fn credentials_by_name(&self, name: &str) -> Result<Option<Credentials>> {
        self.conn
            .query_row(
                "SELECT uid, name, password_hash FROM accounts WHERE name=? COLLATE NOCASE
                 ORDER BY name=? DESC LIMIT 1",
                params![name, name],
                |r| {
                    Ok(Credentials {
                        uid: r.get(0)?,
                        name: r.get(1)?,
                        password_hash: r.get(2)?,
                    })
                },
            )
            .optional()
    }

    /// The account's password hash: `None` when it has no password, or no such account.
    pub fn password_hash(&self, uid: i64) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT password_hash FROM accounts WHERE uid=?",
                [uid],
                |r| r.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// A new account with a password; `None` when the name is taken in any letter case.
    /// Call inside a transaction.
    pub fn create_account_with_password(
        &self,
        name: &str,
        password_hash: &str,
    ) -> Result<Option<i64>> {
        if self.credentials_by_name(name)?.is_some() {
            return Ok(None);
        }
        let uid = self.create_account(name)?;
        self.set_password_hash(uid, password_hash)?;
        Ok(Some(uid))
    }

    /// Sets an account's password, logs every launcher out of it and ends its game login (the
    /// token stops working; a game already in keeps playing until it disconnects). Call
    /// inside a transaction.
    pub fn set_password_hash(&self, uid: i64, password_hash: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE accounts SET password_hash=? WHERE uid=?",
            params![password_hash, uid],
        )?;
        self.conn
            .execute("DELETE FROM account_devices WHERE uid=?", [uid])?;
        self.expire_tokens(uid)
    }

    /// Keeps a launcher logged in to `uid` for `ttl` seconds with `token` (only its hash is
    /// stored). Expired devices go, and past [`MAX_DEVICES`] the oldest. Call inside a
    /// transaction.
    pub fn issue_device(&self, uid: i64, ttl: i64, token: &str) -> Result<()> {
        let now = unix_now();
        self.conn
            .execute("DELETE FROM account_devices WHERE expires<=?", [now])?;
        self.conn.execute(
            "INSERT INTO account_devices VALUES (?,?,?,?)",
            params![token_hash(token), uid, now, now + ttl],
        )?;
        self.conn.execute(
            "DELETE FROM account_devices WHERE uid=?1 AND token_hash NOT IN
             (SELECT token_hash FROM account_devices WHERE uid=?1
              ORDER BY created DESC, rowid DESC LIMIT ?2)",
            params![uid, MAX_DEVICES as i64],
        )?;
        Ok(())
    }

    /// The account a launcher's token keeps it logged in to, if the token is current; using
    /// it keeps the launcher logged in for another `ttl` seconds.
    pub fn use_device(&self, token: &str, ttl: i64) -> Result<Option<Account>> {
        let now = unix_now();
        let hash = token_hash(token);
        let found = self
            .conn
            .query_row(
                "SELECT a.uid, a.name FROM account_devices d JOIN accounts a ON a.uid=d.uid
                 WHERE d.token_hash=? AND d.expires>?",
                params![hash, now],
                |r| {
                    Ok(Account {
                        uid: r.get(0)?,
                        name: r.get(1)?,
                    })
                },
            )
            .optional()?;
        if found.is_some() {
            self.conn.execute(
                "UPDATE account_devices SET expires=? WHERE token_hash=?",
                params![now + ttl, hash],
            )?;
        }
        Ok(found)
    }

    /// Logs a launcher out: its token no longer works, and neither does the account's game
    /// login token (an account has one game login at a time, whichever launcher started it).
    /// True when the token was known. Call inside a transaction.
    pub fn revoke_device(&self, token: &str) -> Result<bool> {
        let uid: Option<i64> = self
            .conn
            .query_row(
                "DELETE FROM account_devices WHERE token_hash=? RETURNING uid",
                [token_hash(token)],
                |r| r.get(0),
            )
            .optional()?;
        match uid {
            Some(uid) => self.expire_tokens(uid).map(|()| true),
            None => Ok(false),
        }
    }

    pub fn device_count(&self, uid: i64) -> Result<usize> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM account_devices WHERE uid=?",
            [uid],
            |r| r.get::<_, i64>(0).map(|n| n as usize),
        )
    }
}
