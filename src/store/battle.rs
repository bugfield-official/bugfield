//! A player's field encounters (state, last clear).

use rusqlite::params;

use super::{Db, EncounterRow, Result};
impl Db {
    pub fn encounters(&self, player_id: u32) -> Result<Vec<EncounterRow>> {
        let mut q = self.conn.prepare_cached(
            "SELECT encounter_id, state, finished_at FROM encounters WHERE player_id=? ORDER BY encounter_id",
        )?;
        q.query_map([player_id], |r| {
            Ok(EncounterRow {
                encounter_id: r.get(0)?,
                state: r.get(1)?,
                finished_at: r.get(2)?,
            })
        })?
        .collect()
    }

    pub fn put_encounter(&self, player_id: u32, e: &EncounterRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO encounters VALUES (?,?,?,?) ON CONFLICT (player_id, encounter_id) \
             DO UPDATE SET state=excluded.state, finished_at=excluded.finished_at",
            params![player_id, e.encounter_id, e.state, e.finished_at],
        )?;
        Ok(())
    }
}
