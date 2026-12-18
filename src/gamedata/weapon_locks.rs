//! Weapons that random rolls leave out until the player has had their family (Manual.json
//! ManualShowReward NeedItems).
//!
//! The reward previews list such a weapon with NeedItems: the five quality tiers of its family.
//! The client shows it only to a player who ever had one of them (its list of every item ever
//! collected), and a roll gives it only to that player. A family opens through its field's
//! hidden chest, a Rota Featured pull, or any other way of getting a tier. The previews' rows
//! that name one item alone are used by no table and are not read.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Default)]
pub struct WeaponLocks(HashMap<u32, Vec<u32>>);

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PreviewRow {
    #[serde(default)]
    manual_reward_items: Vec<PreviewItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PreviewItem {
    #[serde(rename = "ItemID", default)]
    item_id: u32,
    #[serde(default)]
    need_items: Vec<u32>,
}

impl WeaponLocks {
    pub fn load(dir: &Path) -> Result<Self> {
        let mut locks = HashMap::new();
        for row in rows::<PreviewRow>(dir, "Manual.json", "ManualShowReward")? {
            for item in row.manual_reward_items {
                if item.need_items.len() > 1 {
                    locks.entry(item.item_id).or_insert(item.need_items);
                }
            }
        }
        Ok(Self(locks))
    }

    /// The family a locked weapon opens with (any of these ever had); None for an item no roll
    /// leaves out.
    pub fn family(&self, item: u32) -> Option<&[u32]> {
        self.0.get(&item).map(Vec::as_slice)
    }

    /// Every locked weapon.
    pub fn locked(&self) -> impl Iterator<Item = u32> + '_ {
        self.0.keys().copied()
    }
}
