//! The Laplace tree (Ability.json; PlayerAbility.json, read by the client, says what each level
//! does). An ability opens once the player holds its item (NeedItemID, from Astral Atlas boxes)
//! and goes up a level for Stein Crystals. Each level gives its own item (RewardItemID), which
//! carries its effect.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// The Stein Crystal (item 103): one for every crystal picked up in a field, spent only on
/// abilities.
pub const STEIN_CRYSTAL: u32 = 103;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    pub cost: (u32, i64),
    /// The item that carries the level's effect.
    pub gives: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ability {
    pub id: u32,
    /// The item that opens it.
    pub opener: u32,
    /// `levels[n]` takes it from level n to n + 1.
    pub levels: Vec<Level>,
}

impl Ability {
    /// How many of an item it costs in all to reach a level.
    pub fn spent(&self, level: u32, item: u32) -> i64 {
        (self.levels.iter().take(level as usize))
            .filter(|l| l.cost.0 == item)
            .map(|l| l.cost.1)
            .sum()
    }
}

#[derive(Debug, Default)]
pub struct Abilities {
    by_id: HashMap<u32, Ability>,
    /// Opening item -> ability.
    by_opener: HashMap<u32, u32>,
}

impl Abilities {
    pub fn load(dir: &Path) -> Result<Self> {
        let mut by_id = HashMap::new();
        for r in rows::<AbilityRow>(dir, "Ability.json", "Ability")? {
            let mut levels = r.level_info;
            levels.sort_by_key(|l| l.level);
            let levels = (levels.into_iter())
                .map(|l| Level {
                    cost: (l.cost_item_id, l.cost_count),
                    gives: l.reward_item_id,
                })
                .collect();
            by_id.insert(
                r.id,
                Ability {
                    id: r.id,
                    opener: r.need_item_id,
                    levels,
                },
            );
        }
        let by_opener = by_id.values().map(|a| (a.opener, a.id)).collect();
        Ok(Self { by_id, by_opener })
    }

    pub fn get(&self, id: u32) -> Option<&Ability> {
        self.by_id.get(&id)
    }

    /// The ability an item opens, if it opens one.
    pub fn opened_by(&self, item: u32) -> Option<&Ability> {
        self.by_id.get(self.by_opener.get(&item)?)
    }

    pub fn all(&self) -> impl Iterator<Item = &Ability> {
        self.by_id.values()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AbilityRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "NeedItemID")]
    need_item_id: u32,
    #[serde(default)]
    level_info: Vec<LevelRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    level: u32,
    #[serde(rename = "CostItemID", default)]
    cost_item_id: u32,
    #[serde(default)]
    cost_count: i64,
    #[serde(rename = "RewardItemID", default)]
    reward_item_id: u32,
}
