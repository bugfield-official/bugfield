//! Per-player counters (migration 12).

use rusqlite::params;

use super::{Db, Result};

impl Db {
    pub fn counters(&self, player_id: u32) -> Result<Vec<(String, i64)>> {
        let mut q = self
            .conn
            .prepare_cached("SELECT name, value FROM counters WHERE player_id=? ORDER BY name")?;
        q.query_map([player_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    pub fn put_counter(&self, player_id: u32, name: &str, value: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO counters VALUES (?,?,?) ON CONFLICT (player_id, name) DO UPDATE SET value=excluded.value",
            params![player_id, name, value],
        )?;
        Ok(())
    }
}
