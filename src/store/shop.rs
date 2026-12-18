//! A player's shop grids (what is on offer to them, how many they bought).

use rusqlite::params;

use super::{Db, Result, ShopGridRow};

impl Db {
    pub fn shop_grids(&self, player_id: u32) -> Result<Vec<ShopGridRow>> {
        let mut q = self.conn.prepare_cached(
            "SELECT shop_id, grid_id, pool_id, pool_index, buy_times, bought_at, picked_at FROM shop_grids \
             WHERE player_id=? ORDER BY shop_id, grid_id",
        )?;
        q.query_map([player_id], |r| {
            Ok(ShopGridRow {
                shop_id: r.get(0)?,
                grid_id: r.get(1)?,
                pool_id: r.get(2)?,
                pool_index: r.get(3)?,
                buy_times: r.get(4)?,
                bought_at: r.get(5)?,
                picked_at: r.get(6)?,
            })
        })?
        .collect()
    }

    pub fn put_shop_grid(&self, player_id: u32, g: &ShopGridRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO shop_grids VALUES (?,?,?,?,?,?,?,?) ON CONFLICT (player_id, shop_id, grid_id) \
             DO UPDATE SET pool_id=excluded.pool_id, pool_index=excluded.pool_index, \
             buy_times=excluded.buy_times, bought_at=excluded.bought_at, picked_at=excluded.picked_at",
            params![
                player_id,
                g.shop_id,
                g.grid_id,
                g.pool_id,
                g.pool_index,
                g.buy_times,
                g.bought_at,
                g.picked_at
            ],
        )?;
        Ok(())
    }
}
