//! A plaza owner's inbox while they are offline (migration 19).

use rusqlite::{OptionalExtension, params};

use super::{Db, Result};

impl Db {
    /// Adds `visits` and `likes` to `owner`'s inbox for their next login.
    pub fn add_to_plaza_inbox(&self, owner: u32, visits: i64, likes: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO plaza_inbox VALUES (?,?,?) ON CONFLICT (owner_id) DO UPDATE \
             SET visits=visits+excluded.visits, likes=likes+excluded.likes",
            params![owner, visits, likes],
        )?;
        Ok(())
    }

    /// `owner`'s inbox (visits, likes), if anything is in it.
    pub fn plaza_inbox(&self, owner: u32) -> Result<Option<(i64, i64)>> {
        self.conn
            .query_row(
                "SELECT visits, likes FROM plaza_inbox WHERE owner_id=?",
                [owner],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Takes `visits` and `likes` reported to `owner` out of their inbox; what came in since
    /// stays.
    pub fn take_from_plaza_inbox(&self, owner: u32, visits: i64, likes: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE plaza_inbox SET visits=visits-?, likes=likes-? WHERE owner_id=?",
            params![visits, likes, owner],
        )?;
        self.conn.execute(
            "DELETE FROM plaza_inbox WHERE owner_id=? AND visits<=0 AND likes<=0",
            [owner],
        )?;
        Ok(())
    }
}
