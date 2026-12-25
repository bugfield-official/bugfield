//! Bugfield's database (SQLite, var/bugfield.db): the game state, one row per thing.
//!
//! The schema is `migrations/*.sql`, applied in order at open (`PRAGMA user_version`).
//! `Db` is the typed query layer; `StoreHandle` runs every job on one store thread in arrival
//! order, so a write queued before a load is always visible to it, and the network never waits
//! on disk. Each request's changes arrive as one `UnitOfWork`, applied in one transaction.
//!
//!   accounts        login name -> account id (the id the game sends to the gate as sdkUid)
//!   login_tokens    tokens handed out by the account login; the gate accepts only these
//!   account_devices launchers that stay logged in to an account (auth::service)
//!   players         one player per account: ids, profile, team, where they are
//!   characters      a player's characters (protocol Character)
//!   items           a player's bag: one row per stack or instance (protocol ItemInfo)
//!   scenes          a player's progress per scene (protocol SceneData, without who is there)
//!   dungeons        a player's record per dungeon (protocol DungeonData)
//!   shop_grids      a player's state per shop grid (protocol ShopGrid)
//!   encounters      a player's field encounters: state, last clear
//!   abilities, achieve_groups, ... (records.rs)  per-system lists of the game's own records
//!   archive         the client's saved settings and progress flags (free text keys/values)
//!   private_chat    private messages, kept for both players (chat.rs)
//!   photos, photo_* the Photo Wall's photos, their likes, favourites and reports (photos.rs)
//!   counters        small per-player numbers by name (counters.rs)

pub mod accounts;
mod battle;
pub mod board;
pub mod chat;
mod counters;
mod gaps;
mod handle;
mod mail;
mod moderation;
mod notice;
mod photos;
mod players;
mod plaza;
mod records;
mod redeem;
pub mod rows;
mod shop;

use std::path::Path;

use rusqlite::Connection;

pub use gaps::{FoundGap, GapMember, OpenGap};
pub use handle::{StoreError, StoreHandle, UnitOfWork};
pub use mail::OutboxMail;
pub use moderation::{Penalty, PenaltyKind, PlayerReport};
pub use notice::{NoticeRow, QueuedNotice};
pub use photos::{Added, NewPhoto, Photo, PhotoList, PhotoReport, WallLimits};
pub use records::{PityRow, RecordRow, System};
pub use redeem::{RedeemCode, Redeemed};
pub use rows::*;

pub const FIRST_ACCOUNT: i64 = 1_000_001;
/// Fresh player numbers sit above every official one (player ids and shown UIDs both stayed
/// below these); low numbers are public channels (1, 40, 8282).
pub const FIRST_PLAYER_ID: i64 = 2_500_001;
pub const FIRST_LABEL: i64 = 3_000_001;

const MIGRATIONS: &[&str] = &[
    include_str!("../../migrations/0001_initial.sql"),
    include_str!("../../migrations/0002_dungeons.sql"),
    include_str!("../../migrations/0003_supply_box.sql"),
    include_str!("../../migrations/0004_shop.sql"),
    include_str!("../../migrations/0005_encounters.sql"),
    include_str!("../../migrations/0006_player_records.sql"),
    include_str!("../../migrations/0007_drop_replay.sql"),
    include_str!("../../migrations/0008_gacha.sql"),
    include_str!("../../migrations/0009_unlocks.sql"),
    include_str!("../../migrations/0010_quests.sql"),
    include_str!("../../migrations/0011_private_chat.sql"),
    include_str!("../../migrations/0012_counters.sql"),
    include_str!("../../migrations/0013_mail_outbox.sql"),
    include_str!("../../migrations/0014_mail_outbox_history.sql"),
    include_str!("../../migrations/0015_turntables.sql"),
    include_str!("../../migrations/0016_player_links.sql"),
    include_str!("../../migrations/0017_unique_names.sql"),
    include_str!("../../migrations/0018_temp_pack.sql"),
    include_str!("../../migrations/0019_plaza_inbox.sql"),
    include_str!("../../migrations/0020_dye.sql"),
    include_str!("../../migrations/0021_buffs.sql"),
    include_str!("../../migrations/0022_mail_templates.sql"),
    include_str!("../../migrations/0023_notice_outbox.sql"),
    include_str!("../../migrations/0024_bless_trees.sql"),
    include_str!("../../migrations/0025_last_online.sql"),
    include_str!("../../migrations/0026_default_look.sql"),
    include_str!("../../migrations/0027_activities.sql"),
    include_str!("../../migrations/0028_character_achievements.sql"),
    include_str!("../../migrations/0029_challenges.sql"),
    include_str!("../../migrations/0030_account_passwords.sql"),
    include_str!("../../migrations/0031_board_notices.sql"),
    include_str!("../../migrations/0032_dungeon_chests.sql"),
    include_str!("../../migrations/0033_dungeon_objectives.sql"),
    include_str!("../../migrations/0034_redeem_codes.sql"),
    include_str!("../../migrations/0035_photo_wall.sql"),
    include_str!("../../migrations/0036_gaps.sql"),
    include_str!("../../migrations/0037_moderation.sql"),
];

/// The schema version this build creates and reads.
pub const SCHEMA_VERSION: usize = MIGRATIONS.len();

pub type Result<T> = rusqlite::Result<T>;
pub use rusqlite::Error;

pub struct Db {
    pub(crate) conn: Connection,
}

impl Db {
    /// Open (creating it if needed) and migrate. ":memory:" gives a private database for tests.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub fn schema_version(&self) -> Result<usize> {
        self.conn
            .pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
            .map(|v| v as usize)
    }

    fn migrate(&self) -> Result<()> {
        let have = self.schema_version()?;
        for (n, sql) in MIGRATIONS.iter().enumerate().skip(have) {
            // One transaction per migration: the schema change and its number land together.
            self.conn.execute_batch(&format!(
                "BEGIN; {sql}\nPRAGMA user_version={}; COMMIT;",
                n + 1
            ))?;
        }
        Ok(())
    }

    /// Run `f` in one transaction: all of its writes land, or none.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(self) {
            Ok(v) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }
}
