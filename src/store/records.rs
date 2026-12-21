//! A player's records in the systems whose state is a list of the game's own messages: one
//! table per system, all shaped (player_id, kind, id, data) (see migrations/0006), plus the
//! client's archive (free text keys and values).

use rusqlite::{OptionalExtension, params};

use super::{Db, Result};

/// The record tables. `table()` is the only place their names are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum System {
    Abilities,
    AchieveGroups,
    WorldLevel,
    AbilityBadges,
    Life,
    TreasureBook,
    PosterBook,
    CollectedItems,
    Explores,
    ManualFlags,
    Mails,
    Friends,
    Gachas,
    GachaRecords,
    Gardens,
    Abyss,
    Unlocks,
    Quests,
    Turntables,
    TempPack,
    Dye,
    Buffs,
    BlessTrees,
    Activities,
    CharacterAchievements,
    Challenges,
    DungeonChests,
    DungeonObjectives,
}

impl System {
    pub const ALL: [System; 28] = [
        System::Abilities,
        System::AchieveGroups,
        System::WorldLevel,
        System::AbilityBadges,
        System::Life,
        System::TreasureBook,
        System::PosterBook,
        System::CollectedItems,
        System::Explores,
        System::ManualFlags,
        System::Mails,
        System::Friends,
        System::Gachas,
        System::GachaRecords,
        System::Gardens,
        System::Abyss,
        System::Unlocks,
        System::Quests,
        System::Turntables,
        System::TempPack,
        System::Dye,
        System::Buffs,
        System::BlessTrees,
        System::Activities,
        System::CharacterAchievements,
        System::Challenges,
        System::DungeonChests,
        System::DungeonObjectives,
    ];

    pub fn table(self) -> &'static str {
        match self {
            System::Abilities => "abilities",
            System::AchieveGroups => "achieve_groups",
            System::WorldLevel => "world_level",
            System::AbilityBadges => "ability_badges",
            System::Life => "life",
            System::TreasureBook => "treasure_book",
            System::PosterBook => "poster_book",
            System::CollectedItems => "collected_items",
            System::Explores => "explores",
            System::ManualFlags => "manual_flags",
            System::Mails => "mails",
            System::Friends => "friends",
            System::Gachas => "gachas",
            System::GachaRecords => "gacha_records",
            System::Gardens => "gardens",
            System::Abyss => "abyss",
            System::Unlocks => "unlocks",
            System::Quests => "quests",
            System::Turntables => "turntables",
            System::TempPack => "temp_pack",
            System::Dye => "dye",
            System::Buffs => "buffs",
            System::BlessTrees => "bless_trees",
            System::Activities => "activities",
            System::CharacterAchievements => "character_achievements",
            System::Challenges => "challenges",
            System::DungeonChests => "dungeon_chests",
            System::DungeonObjectives => "dungeon_objectives",
        }
    }
}

/// One record: kind, id, the protocol message (empty where the id is the whole record).
pub type RecordRow = (i64, i64, Vec<u8>);

impl Db {
    /// One record's data, if the player has it.
    pub fn record(
        &self,
        player_id: u32,
        system: System,
        kind: i64,
        id: i64,
    ) -> Result<Option<Vec<u8>>> {
        let mut q = self.conn.prepare_cached(&format!(
            "SELECT data FROM {} WHERE player_id=? AND kind=? AND id=?",
            system.table()
        ))?;
        q.query_row(params![player_id, kind, id], |r| r.get(0))
            .optional()
    }

    pub fn records(&self, player_id: u32, system: System) -> Result<Vec<RecordRow>> {
        let mut q = self.conn.prepare_cached(&format!(
            "SELECT kind, id, data FROM {} WHERE player_id=? ORDER BY kind, id",
            system.table()
        ))?;
        q.query_map([player_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    /// One record of every player who has it.
    pub fn record_of_all(&self, system: System, kind: i64, id: i64) -> Result<Vec<(u32, Vec<u8>)>> {
        let mut q = self.conn.prepare(&format!(
            "SELECT player_id, data FROM {} WHERE kind=? AND id=?",
            system.table()
        ))?;
        q.query_map([kind, id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// What each player has on record under `id`, in the lists from `kind` on.
    pub fn records_under(&self, system: System, kind: i64, id: i64) -> Result<Vec<(u32, Vec<u8>)>> {
        let mut q = self.conn.prepare_cached(&format!(
            "SELECT player_id, data FROM {} WHERE kind>=? AND id=?",
            system.table()
        ))?;
        q.query_map([kind, id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    pub fn put_record(
        &self,
        player_id: u32,
        system: System,
        kind: i64,
        id: i64,
        data: &[u8],
    ) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO {} VALUES (?,?,?,?) ON CONFLICT (player_id, kind, id) \
                 DO UPDATE SET data=excluded.data",
                system.table()
            ),
            params![player_id, kind, id, data],
        )?;
        Ok(())
    }

    pub fn delete_record(&self, player_id: u32, system: System, kind: i64, id: i64) -> Result<()> {
        self.conn.execute(
            &format!(
                "DELETE FROM {} WHERE player_id=? AND kind=? AND id=?",
                system.table()
            ),
            params![player_id, kind, id],
        )?;
        Ok(())
    }

    pub fn archive(&self, player_id: u32) -> Result<Vec<(String, String)>> {
        let mut q = self
            .conn
            .prepare_cached("SELECT key, value FROM archive WHERE player_id=? ORDER BY key")?;
        q.query_map([player_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    pub fn put_archive(&self, player_id: u32, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO archive VALUES (?,?,?) ON CONFLICT (player_id, key) DO UPDATE SET value=excluded.value",
            params![player_id, key, value],
        )?;
        Ok(())
    }
}

/// A pity group's counters (gacha_pity).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PityRow {
    pub grp: i32,
    /// Pulls left until the guaranteed SSR Salvager.
    pub ssr_left: u32,
    /// Pulls since the last SR Salvager.
    pub sr_since: u32,
}

impl Db {
    pub fn gacha_pity(&self, player_id: u32) -> Result<Vec<PityRow>> {
        let mut q = self.conn.prepare_cached(
            "SELECT grp, ssr_left, sr_since FROM gacha_pity WHERE player_id=? ORDER BY grp",
        )?;
        q.query_map([player_id], |r| {
            Ok(PityRow {
                grp: r.get(0)?,
                ssr_left: r.get(1)?,
                sr_since: r.get(2)?,
            })
        })?
        .collect()
    }

    pub fn put_gacha_pity(&self, player_id: u32, p: &PityRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO gacha_pity VALUES (?,?,?,?) ON CONFLICT (player_id, grp) \
             DO UPDATE SET ssr_left=excluded.ssr_left, sr_since=excluded.sr_since",
            params![player_id, p.grp, p.ssr_left, p.sr_since],
        )?;
        Ok(())
    }
}
