//! Notices waiting to be sent to everyone online (migration 23, game::notice).

use rusqlite::params;

use super::{Db, Result};

/// A notice an operator tool wrote, as the server takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedNotice {
    pub id: i64,
    pub text: String,
    /// Unix seconds.
    pub queued: i64,
}

/// A queued notice's history row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeRow {
    pub text: String,
    /// When the server took it (unix seconds); None: still waiting.
    pub taken: Option<i64>,
    /// How many players got it.
    pub sent_to: Option<i64>,
}

impl Db {
    /// Queue a notice (what operator tools do), written at `queued` (unix seconds).
    pub fn queue_notice(&self, text: &str, queued: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO notice_outbox (text, queued) VALUES (?, ?)",
            params![text, queued],
        )?;
        Ok(())
    }

    /// Every notice waiting (oldest first), marked taken at `now` (unix seconds).
    pub fn take_notices(&self, now: i64) -> Result<Vec<QueuedNotice>> {
        let mut q = self.conn.prepare_cached(
            "UPDATE notice_outbox SET taken=? WHERE taken IS NULL RETURNING id, text, queued",
        )?;
        let mut rows: Vec<QueuedNotice> = q
            .query_map([now], |r| {
                Ok(QueuedNotice {
                    id: r.get(0)?,
                    text: r.get(1)?,
                    queued: r.get(2)?,
                })
            })?
            .collect::<Result<_>>()?;
        rows.sort_by_key(|n| n.id);
        Ok(rows)
    }

    /// How many players a notice reached.
    pub fn notice_sent(&self, id: i64, sent_to: usize) -> Result<()> {
        self.conn.execute(
            "UPDATE notice_outbox SET sent_to=? WHERE id=?",
            params![sent_to as i64, id],
        )?;
        Ok(())
    }

    /// Forget notices sent (taken) before `before` (unix seconds); waiting ones stay. Returns how
    /// many went.
    pub fn prune_notices(&self, before: i64) -> Result<usize> {
        self.conn.execute(
            "DELETE FROM notice_outbox WHERE taken IS NOT NULL AND taken < ?",
            [before],
        )
    }

    /// Every notice queued, oldest first.
    pub fn notice_history(&self) -> Result<Vec<NoticeRow>> {
        let mut q = self
            .conn
            .prepare_cached("SELECT text, taken, sent_to FROM notice_outbox ORDER BY id")?;
        q.query_map([], |r| {
            Ok(NoticeRow {
                text: r.get(0)?,
                taken: r.get(1)?,
                sent_to: r.get(2)?,
            })
        })?
        .collect()
    }
}
