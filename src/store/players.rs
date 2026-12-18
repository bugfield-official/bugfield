//! Players and everything they own: characters, items, scenes, dungeons, shop grids.

use rusqlite::{OptionalExtension, Row, params};

use super::{
    Db, FIRST_LABEL, FIRST_PLAYER_ID, ItemRow, PlayerData, PlayerRow, Result, SceneRow, Vec3,
};
use crate::log::unix_now;

const PLAYER_COLS: &str = "player_id, account_uid, label, name, level, exp, head, sign, created, last_login, \
                           team1, team2, team3, scene_id, channel_id, temp_pack_max, profile, supply_box_next";

fn player_row(r: &Row) -> rusqlite::Result<PlayerRow> {
    Ok(PlayerRow {
        player_id: r.get(0)?,
        account_uid: r.get(1)?,
        label: r.get(2)?,
        name: r.get(3)?,
        level: r.get(4)?,
        exp: r.get(5)?,
        head: r.get(6)?,
        sign: r.get(7)?,
        created: r.get(8)?,
        last_login: r.get(9)?,
        team: [r.get(10)?, r.get(11)?, r.get(12)?],
        scene_id: r.get(13)?,
        channel_id: r.get(14)?,
        temp_pack_max: r.get(15)?,
        profile: r.get(16)?,
        supply_box_next: r.get(17)?,
    })
}

fn vec3(r: &Row, at: usize) -> rusqlite::Result<Option<Vec3>> {
    let x: Option<i32> = r.get(at)?;
    Ok(match x {
        Some(x) => Some((x, r.get(at + 1)?, r.get(at + 2)?)),
        None => None,
    })
}

impl Db {
    // --- players ------------------------------------------------------------------------

    /// Every player: id, shown UID, name (the world's directory).
    pub fn directory(&self) -> Result<Vec<(u32, u32, String)>> {
        let mut q = self
            .conn
            .prepare("SELECT player_id, label, name FROM players")?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    /// The next player id and shown UID: one above the highest, and never below the first ones. A
    /// restored player keeps a UID of the old game, and the numbers after it are other old players'.
    pub fn new_player_ids(&self) -> Result<(u32, u32)> {
        let (pid, label): (Option<i64>, Option<i64>) =
            self.conn
                .query_row("SELECT MAX(player_id), MAX(label) FROM players", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        Ok((
            (pid.map_or(FIRST_PLAYER_ID, |p| FIRST_PLAYER_ID.max(p + 1))) as u32,
            (label.map_or(FIRST_LABEL, |l| FIRST_LABEL.max(l + 1))) as u32,
        ))
    }

    pub fn insert_player(&self, p: &PlayerRow) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO players ({PLAYER_COLS}) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
            ),
            params![
                p.player_id,
                p.account_uid,
                p.label,
                p.name,
                p.level,
                p.exp,
                p.head,
                p.sign,
                p.created,
                p.last_login,
                p.team[0],
                p.team[1],
                p.team[2],
                p.scene_id,
                p.channel_id,
                p.temp_pack_max,
                p.profile,
                p.supply_box_next
            ],
        )?;
        Ok(())
    }

    /// A new player for an account: fresh ids, no name yet (the player chooses it), level 1,
    /// `team` leading, in its own channel of `scene`.
    pub fn create_player(
        &self,
        account_uid: i64,
        scene_id: u32,
        team: [u32; 3],
    ) -> Result<PlayerRow> {
        let (player_id, label) = self.new_player_ids()?;
        let p = PlayerRow {
            player_id,
            account_uid,
            label,
            name: String::new(),
            level: 1,
            exp: 0,
            head: 0,
            sign: String::new(),
            created: unix_now(),
            last_login: None,
            team,
            scene_id,
            channel_id: player_id,
            temp_pack_max: None,
            profile: vec![],
            supply_box_next: 0,
        };
        self.insert_player(&p)?;
        Ok(p)
    }

    fn player_where(&self, col: &str, v: i64) -> Result<Option<PlayerRow>> {
        self.conn
            .query_row(
                &format!("SELECT {PLAYER_COLS} FROM players WHERE {col}=?"),
                [v],
                player_row,
            )
            .optional()
    }

    pub fn player(&self, player_id: u32) -> Result<Option<PlayerRow>> {
        self.player_where("player_id", player_id.into())
    }

    pub fn player_of_account(&self, uid: i64) -> Result<Option<PlayerRow>> {
        self.player_where("account_uid", uid)
    }

    pub fn player_by_label(&self, label: u32) -> Result<Option<PlayerRow>> {
        self.player_where("label", label.into())
    }

    pub fn set_location(&self, player_id: u32, scene_id: u32, channel_id: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET scene_id=?, channel_id=? WHERE player_id=?",
            params![scene_id, channel_id, player_id],
        )?;
        Ok(())
    }

    pub fn set_temp_pack_max(&self, player_id: u32, slots: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET temp_pack_max=? WHERE player_id=?",
            params![slots, player_id],
        )?;
        Ok(())
    }

    pub fn set_head(&self, player_id: u32, head: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET head=? WHERE player_id=?",
            params![head, player_id],
        )?;
        Ok(())
    }

    pub fn set_sign(&self, player_id: u32, sign: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET sign=? WHERE player_id=?",
            params![sign, player_id],
        )?;
        Ok(())
    }

    pub fn set_name(&self, player_id: u32, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET name=? WHERE player_id=?",
            params![name, player_id],
        )?;
        Ok(())
    }

    pub fn set_profile(&self, player_id: u32, profile: &[u8]) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET profile=? WHERE player_id=?",
            params![profile, player_id],
        )?;
        Ok(())
    }

    pub fn set_team(&self, player_id: u32, team: [u32; 3]) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET team1=?, team2=?, team3=? WHERE player_id=?",
            params![team[0], team[1], team[2], player_id],
        )?;
        Ok(())
    }

    /// When the player was last online (left the game), unix milliseconds.
    pub fn set_last_online(&self, player_id: u32, ms: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET last_login=? WHERE player_id=?",
            params![ms, player_id],
        )?;
        Ok(())
    }

    /// Everything a session works on, in the order it was stored.
    pub fn load_player_data(&self, player_id: u32) -> Result<PlayerData> {
        let mut d = PlayerData::default();
        let mut q = self.conn.prepare_cached(
            "SELECT char_id, data FROM characters WHERE player_id=? ORDER BY rowid",
        )?;
        d.characters = q
            .query_map([player_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_>>()?;
        let mut q = self.conn.prepare_cached(
            "SELECT id, item_id, tag, instance_id, num, data FROM items WHERE player_id=? ORDER BY id")?;
        d.items = q
            .query_map([player_id], |r| {
                Ok(ItemRow {
                    id: r.get(0)?,
                    item_id: r.get(1)?,
                    tag: r.get(2)?,
                    instance_id: r.get(3)?,
                    num: r.get(4)?,
                    data: r.get(5)?,
                })
            })?
            .collect::<Result<_>>()?;
        let mut q = self.conn.prepare_cached(
            "SELECT scene_id, process, pos_x, pos_y, pos_z, rot_x, rot_y, rot_z, data, source FROM scenes WHERE player_id=? ORDER BY rowid")?;
        d.scenes = q
            .query_map([player_id], |r| {
                Ok(SceneRow {
                    scene_id: r.get(0)?,
                    process: r.get(1)?,
                    pos: vec3(r, 2)?,
                    rot: vec3(r, 5)?,
                    data: r.get(8)?,
                    source: r.get(9)?,
                })
            })?
            .collect::<Result<_>>()?;
        let mut q = self.conn.prepare_cached(
            "SELECT dungeon_id, data FROM dungeons WHERE player_id=? ORDER BY rowid",
        )?;
        d.dungeons = q
            .query_map([player_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_>>()?;
        d.shop_grids = self.shop_grids(player_id)?;
        d.encounters = self.encounters(player_id)?;
        for s in super::System::ALL {
            d.records.push((s, self.records(player_id, s)?));
        }
        d.archive = self.archive(player_id)?;
        d.gacha_pity = self.gacha_pity(player_id)?;
        d.private_unread = self.private_unread(player_id)?;
        d.counters = self.counters(player_id)?;
        d.plaza_inbox = self.plaza_inbox(player_id)?;
        Ok(d)
    }

    // --- what a player owns ---------------------------------------------------------------

    /// One of a player's characters (a pb::Character), if they have it.
    pub fn character(&self, player_id: u32, char_id: u32) -> Result<Option<Vec<u8>>> {
        self.conn
            .query_row(
                "SELECT data FROM characters WHERE player_id=? AND char_id=?",
                params![player_id, char_id],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn put_character(&self, player_id: u32, char_id: u32, data: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO characters VALUES (?,?,?) ON CONFLICT (player_id, char_id) DO UPDATE SET data=excluded.data",
            params![player_id, char_id, data],
        )?;
        Ok(())
    }

    pub fn add_item(
        &self,
        player_id: u32,
        item_id: u32,
        tag: i32,
        data: &[u8],
        instance_id: u32,
        num: i64,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO items (player_id, item_id, tag, instance_id, num, data) VALUES (?,?,?,?,?,?)",
            params![player_id, item_id, tag, instance_id, num, data],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn put_scene(&self, player_id: u32, s: &SceneRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO scenes (player_id, scene_id, process, data, source) VALUES (?,?,?,?,?) \
             ON CONFLICT (player_id, scene_id) DO UPDATE SET data=excluded.data, source=excluded.source",
            params![player_id, s.scene_id, s.process, s.data, s.source],
        )?;
        Ok(())
    }

    pub fn scene_row(&self, player_id: u32, scene_id: u32) -> Result<Option<SceneRow>> {
        self.conn
            .query_row(
                "SELECT scene_id, process, pos_x, pos_y, pos_z, rot_x, rot_y, rot_z, data, source FROM scenes WHERE player_id=? AND scene_id=?",
                params![player_id, scene_id],
                |r| Ok(SceneRow { scene_id: r.get(0)?, process: r.get(1)?, pos: vec3(r, 2)?, rot: vec3(r, 5)?, data: r.get(8)?, source: r.get(9)? }),
            )
            .optional()
    }

    pub fn set_scene_position(
        &self,
        player_id: u32,
        scene_id: u32,
        pos: Vec3,
        rot: Vec3,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE scenes SET pos_x=?, pos_y=?, pos_z=?, rot_x=?, rot_y=?, rot_z=? WHERE player_id=? AND scene_id=?",
            params![pos.0, pos.1, pos.2, rot.0, rot.1, rot.2, player_id, scene_id],
        )?;
        Ok(())
    }

    pub fn put_dungeon(&self, player_id: u32, dungeon_id: u32, data: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO dungeons VALUES (?,?,?) ON CONFLICT (player_id, dungeon_id) DO UPDATE SET data=excluded.data",
            params![player_id, dungeon_id, data],
        )?;
        Ok(())
    }

    // --- bag changes ----------------------------------------------------------------------

    /// The highest item row id in use (new rows are numbered by the game, above it).
    pub fn max_item_id(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM items", [], |r| r.get(0))
    }

    /// Write an item row as it now is (a new row keeps the id the game gave it). A row id that
    /// already holds another player's or another item's row is an error, never an overwrite:
    /// the server owns the database while it runs, and a row written beside it (by a tool) can
    /// take an id the game also hands out.
    pub fn put_item(&self, player_id: u32, it: &ItemRow) -> Result<()> {
        let n = self.conn.execute(
            "INSERT INTO items (id, player_id, item_id, tag, instance_id, num, data) VALUES (?,?,?,?,?,?,?) \
             ON CONFLICT (id) DO UPDATE SET num=excluded.num, data=excluded.data \
             WHERE items.player_id=excluded.player_id AND items.item_id=excluded.item_id",
            params![it.id, player_id, it.item_id, it.tag, it.instance_id, it.num, it.data],
        )?;
        if n == 0 {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                Some(format!(
                    "item row {} belongs to another player or item (written beside the server?)",
                    it.id
                )),
            ));
        }
        Ok(())
    }

    /// Delete a player's item rows (rows of other players are left alone).
    pub fn delete_items(&self, player_id: u32, row_ids: &[i64]) -> Result<()> {
        let mut stmt =
            (self.conn).prepare_cached("DELETE FROM items WHERE id=? AND player_id=?")?;
        for id in row_ids {
            stmt.execute(params![id, player_id])?;
        }
        Ok(())
    }

    pub fn set_level_exp(&self, player_id: u32, level: u32, exp: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET level=?, exp=? WHERE player_id=?",
            params![level, exp, player_id],
        )?;
        Ok(())
    }

    pub fn set_supply_box_next(&self, player_id: u32, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE players SET supply_box_next=? WHERE player_id=?",
            params![at, player_id],
        )?;
        Ok(())
    }
}
