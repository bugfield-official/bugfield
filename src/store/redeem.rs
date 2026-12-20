//! Redeem codes: what each gives and who has used it (game/redeem).

use rusqlite::{OptionalExtension, params};

use super::{Db, Result};

/// A code and the mail it gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedeemCode {
    /// As the player has to type it, capitals included.
    pub code: String,
    pub sender: String,
    pub title: String,
    pub content: String,
    /// "itemId:count,itemId:count"
    pub items: String,
    /// Days the mail is kept; 0: until deleted.
    pub keep_days: u32,
    /// Unix seconds from which on it works, and until when (None: no end).
    pub start_time: i64,
    pub end_time: Option<i64>,
    /// How many players it is for (None: everyone).
    pub max_uses: Option<u32>,
    pub active: bool,
}

/// What came of a player's code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Redeemed {
    /// Its mail is in the outbox, with these items.
    Mail { items: String },
    /// No code that works now, and why.
    Invalid(&'static str),
    /// The player had it before.
    Used,
    /// As many players as it is for had it before.
    UsedUp,
}

impl Db {
    /// Add a code (what operator tools do).
    pub fn add_redeem_code(&self, c: &RedeemCode) -> Result<()> {
        self.conn.execute(
            "INSERT INTO redeem_codes (code, sender, title, content, items, keep_days, start_time, \
             end_time, max_uses, active, created) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
            params![
                c.code,
                c.sender,
                c.title,
                c.content,
                c.items,
                c.keep_days,
                c.start_time,
                c.end_time,
                c.max_uses,
                c.active,
                crate::log::unix_now()
            ],
        )?;
        Ok(())
    }

    /// A player uses a code at `now`: noted, and its mail queued for them. Call inside a
    /// transaction, so that a use and its mail are never one without the other.
    pub fn redeem(&self, code: &str, player_id: u32, now: i64) -> Result<Redeemed> {
        type Row = (String, i64, Option<i64>, Option<i64>, bool);
        let found: Option<Row> = self
            .conn
            .query_row(
                "SELECT items, start_time, end_time, max_uses, active FROM redeem_codes WHERE code=?",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((items, start, end, max, active)) = found else {
            return Ok(Redeemed::Invalid("no such code"));
        };
        if !active {
            return Ok(Redeemed::Invalid("switched off"));
        }
        if now < start {
            return Ok(Redeemed::Invalid("not started"));
        }
        if end.is_some_and(|end| now >= end) {
            return Ok(Redeemed::Invalid("ended"));
        }
        let (uses, own): (i64, bool) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(MAX(player_id=?2), 0) FROM redeem_uses WHERE code=?1",
            params![code, player_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if own {
            return Ok(Redeemed::Used);
        }
        if max.is_some_and(|max| uses >= max) {
            return Ok(Redeemed::UsedUp);
        }
        self.conn.execute(
            "INSERT INTO redeem_uses (code, player_id, used) VALUES (?,?,?)",
            params![code, player_id, now],
        )?;
        self.conn.execute(
            "INSERT INTO mail_outbox (player_id, sender, title, content, items, keep_days, created, code) \
             SELECT ?2, sender, title, content, items, keep_days, ?3, code FROM redeem_codes WHERE code=?1",
            params![code, player_id, now],
        )?;
        Ok(Redeemed::Mail { items })
    }
}
