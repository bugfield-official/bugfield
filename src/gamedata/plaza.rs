//! Plaza rules from the game's tables: what furniture is worth (HomeItem HomeItemPointNum), how
//! much a plaza holds, the open/password lock, placing characters and room decor (GlobalConfig,
//! HomeItem RoomDecor).
//!
//! - A plaza holds furniture up to HomeItemPointMax points (50000) plus what the owner's Making
//!   skill adds (effect `MORE_POINTS`, "Increases ornament placement limit by 10,000" ..
//!   100,000: a level-8 skill makes furnitureLimitNum 130000).
//! - A lock (closed, or a password of GardenPasswordLen digits) lasts GardenPasswordExpireTime
//!   (259200 s); GardenPasswordPunishCount wrong passwords lock a visitor out for the next of
//!   GardenPasswordPunishTimeList's waits.
//! - Placing characters needs Character_HomeDisplay_Condition (5) character commemorative
//!   badges.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// The Making skill effect that raises a plaza's furniture points (its SpellParam1: how many).
pub const MORE_POINTS: u32 = 19;
/// The preset slots: two (keys 0 and 1), open once decorating is.
pub const PRESETS: [u32; 2] = [0, 1];

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct HomeItemRow {
    #[serde(rename = "ItemID", default)]
    item_id: u32,
    #[serde(default)]
    home_item_point_num: u32,
}

#[derive(Deserialize)]
struct RoomDecorRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "PosDecorInfo", default)]
    spots: Vec<SpotRow>,
}

#[derive(Deserialize)]
struct SpotRow {
    #[serde(rename = "PosID")]
    pos_id: u32,
}

#[derive(Debug, Default)]
pub struct Plaza {
    /// Furniture item -> its points.
    points: HashMap<u32, u32>,
    /// A plaza's points before the Making skill adds more.
    pub point_base: u32,
    pub password_len: usize,
    /// How long a lock lasts, in seconds.
    pub lock_s: i64,
    /// Wrong passwords before a lockout.
    pub tries: u32,
    /// Each lockout's wait in turn, in seconds (the last one repeats).
    pub lockouts_s: Vec<i64>,
    /// Commemorative badges needed to place characters.
    pub badges: usize,
    /// Room decor furniture -> the spots it takes ornaments at.
    pub room_decor: HashMap<u32, Vec<u32>>,
}

impl Plaza {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let points = rows::<HomeItemRow>(dir, "HomeItem.json", "HomeItem")?
            .into_iter()
            .map(|r| (r.item_id, r.home_item_point_num))
            .collect();
        let room_decor = rows::<RoomDecorRow>(dir, "HomeItem.json", "RoomDecor")?
            .into_iter()
            .map(|r| (r.id, r.spots.into_iter().map(|s| s.pos_id).collect()))
            .collect();
        let number = |key: &str, default: i64| {
            items
                .global_numbers(key)
                .and_then(|v| v.first().copied())
                .unwrap_or(default)
        };
        Ok(Self {
            points,
            point_base: number("HomeItemPointMax", 50_000) as u32,
            password_len: number("GardenPasswordLen", 4) as usize,
            lock_s: number("GardenPasswordExpireTime", 259_200),
            tries: number("GardenPasswordPunishCount", 5) as u32,
            lockouts_s: items
                .global_numbers("GardenPasswordPunishTimeList")
                .unwrap_or_default(),
            badges: number("Character_HomeDisplay_Condition", 5) as usize,
            room_decor,
        })
    }

    /// A furniture item's points; None if the item is no furniture.
    pub fn points(&self, item_id: u32) -> Option<u32> {
        self.points.get(&item_id).copied()
    }

    /// The wait of a visitor's `n`th lockout (0-based) on a plaza.
    pub fn lockout_s(&self, n: usize) -> i64 {
        self.lockouts_s
            .get(n)
            .or(self.lockouts_s.last())
            .copied()
            .unwrap_or(60)
    }
}
