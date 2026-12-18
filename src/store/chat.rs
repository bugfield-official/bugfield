//! Private messages (migration 11).

use rusqlite::params;

use super::{Db, Result};

/// How many messages of one conversation are shown (the newest): 101
/// (GlobalConfig ChatMsgRecordLimit 100, and one more; game::chat::CHANNEL_KEPT).
pub const PRIVATE_SHOWN: u32 = 101;

impl Db {
    pub fn add_private(&self, sender: u32, receiver: u32, sent_ms: i64, data: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO private_chat (sender, receiver, sent_ms, unread, data) VALUES (?,?,?,1,?)",
            params![sender, receiver, sent_ms, data],
        )?;
        Ok(())
    }

    /// The newest messages between two players, oldest first.
    pub fn private_between(&self, a: u32, b: u32) -> Result<Vec<Vec<u8>>> {
        let mut q = self.conn.prepare_cached(
            "SELECT data FROM private_chat WHERE (sender=?1 AND receiver=?2) OR (sender=?2 AND receiver=?1) \
             ORDER BY sent_ms DESC, id DESC LIMIT ?3",
        )?;
        let mut rows: Vec<Vec<u8>> = q
            .query_map(params![a, b, PRIVATE_SHOWN], |r| r.get(0))?
            .collect::<Result<_>>()?;
        rows.reverse();
        Ok(rows)
    }

    /// Per player who sent `receiver` unread messages: the newest one.
    pub fn private_unread(&self, receiver: u32) -> Result<Vec<Vec<u8>>> {
        let mut q = self.conn.prepare_cached(
            "SELECT data FROM private_chat p WHERE receiver=? AND unread=1 AND id = \
             (SELECT max(id) FROM private_chat WHERE sender=p.sender AND receiver=p.receiver AND unread=1) \
             ORDER BY id",
        )?;
        q.query_map([receiver], |r| r.get(0))?.collect()
    }

    pub fn mark_private_read(&self, receiver: u32, sender: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE private_chat SET unread=0 WHERE receiver=? AND sender=? AND unread=1",
            params![receiver, sender],
        )?;
        Ok(())
    }
}
