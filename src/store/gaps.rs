//! Gaps: the ones found, the open ones and who is in them (game/gaps).

use rusqlite::params;

use super::{Db, Result};

/// A gap a player found and has not opened yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoundGap {
    pub player_id: u32,
    pub gap: u32,
    /// Unix ms, as every time here.
    pub until: i64,
}

/// An open gap, named by its owner and when they opened it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenGap {
    pub owner: u32,
    pub opened: i64,
    pub gap: u32,
    pub finish: i64,
    /// The owner first, then as they joined.
    pub members: Vec<GapMember>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GapMember {
    pub player_id: u32,
    pub joined: i64,
    pub rewarded: bool,
}

impl Db {
    pub fn found_gaps(&self) -> Result<Vec<FoundGap>> {
        self.conn
            .prepare("SELECT player_id, gap, until FROM gaps_found")?
            .query_map([], |r| {
                Ok(FoundGap {
                    player_id: r.get(0)?,
                    gap: r.get(1)?,
                    until: r.get(2)?,
                })
            })?
            .collect()
    }

    pub fn open_gaps(&self) -> Result<Vec<OpenGap>> {
        let mut members = self.conn.prepare(
            "SELECT player_id, joined, rewarded FROM gap_members WHERE owner=? AND opened=? \
             ORDER BY player_id<>owner, joined, player_id",
        )?;
        self.conn
            .prepare("SELECT owner, opened, gap, finish FROM gaps")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .map(|row| {
                let (owner, opened, gap, finish): (u32, i64, u32, i64) = row?;
                let members = members
                    .query_map(params![owner, opened], |r| {
                        Ok(GapMember {
                            player_id: r.get(0)?,
                            joined: r.get(1)?,
                            rewarded: r.get(2)?,
                        })
                    })?
                    .collect::<Result<_>>()?;
                Ok(OpenGap {
                    owner,
                    opened,
                    gap,
                    finish,
                    members,
                })
            })
            .collect()
    }

    pub fn put_found_gap(&self, g: FoundGap) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO gaps_found (player_id, gap, until) VALUES (?,?,?)",
            params![g.player_id, g.gap, g.until],
        )?;
        Ok(())
    }

    pub fn remove_found_gap(&self, player_id: u32) -> Result<()> {
        self.conn
            .execute("DELETE FROM gaps_found WHERE player_id=?", [player_id])?;
        Ok(())
    }

    /// Writes an open gap and its members as they are now.
    pub fn put_open_gap(&self, g: &OpenGap) -> Result<()> {
        self.conn.execute(
            "INSERT INTO gaps (owner, opened, gap, finish) VALUES (?,?,?,?) \
             ON CONFLICT (owner, opened) DO UPDATE SET finish=excluded.finish",
            params![g.owner, g.opened, g.gap, g.finish],
        )?;
        for m in &g.members {
            self.conn.execute(
                "INSERT INTO gap_members (owner, opened, player_id, joined, rewarded) \
                 VALUES (?,?,?,?,?) \
                 ON CONFLICT (owner, opened, player_id) DO UPDATE SET rewarded=excluded.rewarded",
                params![g.owner, g.opened, m.player_id, m.joined, m.rewarded],
            )?;
        }
        Ok(())
    }

    pub fn remove_open_gap(&self, owner: u32, opened: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM gaps WHERE owner=? AND opened=?",
            params![owner, opened],
        )?;
        Ok(())
    }
}
