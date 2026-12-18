//! Mail waiting for delivery (migration 13) and mail for players who are offline.

use rusqlite::{OptionalExtension, params};

use super::{Db, Result, System};

/// A mail an operator tool wrote for the server to deliver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxMail {
    /// None: every player.
    pub player_id: Option<u32>,
    pub sender: String,
    pub title: String,
    pub content: String,
    /// "itemId:count,itemId:count"
    pub items: String,
    /// Days kept; 0: until deleted.
    pub keep_days: u32,
    /// One of the game's mail templates (Mail.json id): its own title, sender and text, with
    /// `content` filling its {0} blanks (migration 22); None: a plain mail.
    pub template: Option<u32>,
}

impl Db {
    /// Queue a mail (what operator tools do).
    pub fn queue_mail(&self, m: &OutboxMail) -> Result<()> {
        self.conn.execute(
            "INSERT INTO mail_outbox (player_id, sender, title, content, items, keep_days, created, model_id) \
             VALUES (?,?,?,?,?,?,?,?)",
            params![
                m.player_id,
                m.sender,
                m.title,
                m.content,
                m.items,
                m.keep_days,
                crate::log::unix_now(),
                m.template
            ],
        )?;
        Ok(())
    }

    /// Every mail waiting (oldest first), marked delivered: the rows stay as the history of what
    /// was sent.
    pub fn take_outbox(&self) -> Result<Vec<OutboxMail>> {
        let mut q = self.conn.prepare_cached(
            "UPDATE mail_outbox SET delivered=? WHERE delivered IS NULL \
             RETURNING id, player_id, sender, title, content, items, keep_days, model_id",
        )?;
        let mut rows: Vec<(i64, OutboxMail)> = q
            .query_map([crate::log::unix_now()], |r| {
                Ok((
                    r.get(0)?,
                    OutboxMail {
                        player_id: r.get(1)?,
                        sender: r.get(2)?,
                        title: r.get(3)?,
                        content: r.get(4)?,
                        items: r.get(5)?,
                        keep_days: r.get(6)?,
                        template: r.get(7)?,
                    },
                ))
            })?
            .collect::<Result<_>>()?;
        rows.sort_by_key(|(id, _)| *id);
        Ok(rows.into_iter().map(|(_, m)| m).collect())
    }

    /// Put a mail in an offline player's mailbox: `make` builds it (MailBriefData bytes) for the
    /// next free mail id.
    pub fn add_mail(&self, player_id: u32, make: impl FnOnce(u32) -> Vec<u8>) -> Result<()> {
        let max: Option<i64> = self
            .conn
            .query_row(
                "SELECT MAX(id) FROM mails WHERE player_id=? AND kind=0",
                [player_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let id = max.unwrap_or(0) + 1;
        let data = make(id as u32);
        self.put_record(player_id, System::Mails, 0, id, &data)
    }

    /// Every player id (mail for everyone).
    pub fn player_ids(&self) -> Result<Vec<u32>> {
        let mut q = self.conn.prepare_cached("SELECT player_id FROM players")?;
        q.query_map(params![], |r| r.get(0))?.collect()
    }
}
