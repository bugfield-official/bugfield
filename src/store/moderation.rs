//! What operators do about players, and the reports they do it for (migration 37,
//! game::moderation).

use rusqlite::{OptionalExtension, Row, params};

use super::{Db, Result};

/// What a player may not do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PenaltyKind {
    /// Log in.
    Ban,
    /// Chat.
    Mute,
    FriendSearch,
    FriendAdd,
}

impl PenaltyKind {
    pub const ALL: [Self; 4] = [Self::Ban, Self::Mute, Self::FriendSearch, Self::FriendAdd];

    /// Its name in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ban => "ban",
            Self::Mute => "mute",
            Self::FriendSearch => "friend_search",
            Self::FriendAdd => "friend_add",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Penalty {
    pub player_id: u32,
    pub kind: PenaltyKind,
    /// Unix seconds; None: for good.
    pub until: Option<i64>,
    /// Which of the game's reasons the player is shown (game::moderation).
    pub reason: String,
}

/// A player's report of another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerReport {
    pub player_id: u32,
    pub reporter_id: u32,
    /// The reason picked from the game's list (protocol ReportStatus).
    pub kind: i32,
    /// Unix seconds.
    pub reported: i64,
    /// What they wrote.
    pub reason: String,
    /// The chat message it is about (protocol ChatChannelType, its text), if one.
    pub channel: i32,
    pub said: String,
}

const RUNNING: &str = "SELECT player_id, kind, until, reason FROM penalties \
    WHERE (until IS NULL OR until > ?1)";

fn penalty(r: &Row) -> Result<Option<Penalty>> {
    let name: String = r.get(1)?;
    let kind = PenaltyKind::ALL.into_iter().find(|k| k.name() == name);
    Ok(match kind {
        Some(kind) => Some(Penalty {
            player_id: r.get(0)?,
            kind,
            until: r.get(2)?,
            reason: r.get(3)?,
        }),
        None => None,
    })
}

impl Db {
    /// Every penalty that runs at `now` (unix seconds).
    pub fn penalties(&self, now: i64) -> Result<Vec<Penalty>> {
        let mut q = self.conn.prepare_cached(RUNNING)?;
        let rows = q.query_map([now], penalty)?;
        rows.filter_map(Result::transpose).collect()
    }

    /// A player's penalty of this kind, if it runs at `now`.
    pub fn penalty(&self, player_id: u32, kind: PenaltyKind, now: i64) -> Result<Option<Penalty>> {
        let one = format!("{RUNNING} AND player_id=?2 AND kind=?3");
        let mut q = self.conn.prepare_cached(&one)?;
        let found = q.query_row(params![now, player_id, kind.name()], penalty);
        Ok(found.optional()?.flatten())
    }

    /// Sets a penalty from `since` on (unix seconds), in place of one of its kind.
    pub fn punish(&self, p: &Penalty, since: i64) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO penalties (player_id, kind, since, until, reason) \
             VALUES (?,?,?,?,?)",
            params![p.player_id, p.kind.name(), since, p.until, p.reason],
        )?;
        Ok(())
    }

    pub fn lift_penalty(&self, player_id: u32, kind: PenaltyKind) -> Result<()> {
        self.conn.execute(
            "DELETE FROM penalties WHERE player_id=? AND kind=?",
            params![player_id, kind.name()],
        )?;
        Ok(())
    }

    /// Asks the server to send a player away once.
    pub fn kick(&self, player_id: u32) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO kicks (player_id) VALUES (?)",
            [player_id],
        )?;
        Ok(())
    }

    /// Who is to be sent away; asked once.
    pub fn take_kicks(&self) -> Result<Vec<u32>> {
        let mut q = self
            .conn
            .prepare_cached("DELETE FROM kicks RETURNING player_id")?;
        q.query_map([], |r| r.get(0))?.collect()
    }

    /// Notes a report; false while the same player's last one of this kind is not settled.
    pub fn report_player(&self, r: &PlayerReport) -> Result<bool> {
        let noted = self.conn.execute(
            "INSERT OR IGNORE INTO player_reports \
             (player_id, reporter_id, kind, reported, reason, channel, said) VALUES (?,?,?,?,?,?,?)",
            params![
                r.player_id,
                r.reporter_id,
                r.kind,
                r.reported,
                r.reason,
                r.channel,
                r.said
            ],
        )?;
        Ok(noted > 0)
    }

    /// Every report not settled, the oldest first.
    pub fn player_reports(&self) -> Result<Vec<PlayerReport>> {
        let mut q = self.conn.prepare_cached(
            "SELECT player_id, reporter_id, kind, reported, reason, channel, said \
             FROM player_reports ORDER BY reported, player_id, reporter_id, kind",
        )?;
        q.query_map([], |r| {
            Ok(PlayerReport {
                player_id: r.get(0)?,
                reporter_id: r.get(1)?,
                kind: r.get(2)?,
                reported: r.get(3)?,
                reason: r.get(4)?,
                channel: r.get(5)?,
                said: r.get(6)?,
            })
        })?
        .collect()
    }
}
