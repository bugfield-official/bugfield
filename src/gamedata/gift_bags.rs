//! Gift bags (GiftBag table, keyed by the bag's item id): what opening one gives.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GiftBag {
    pub id: u32,
    /// The player level needed to open it.
    pub level: u32,
    /// Another item opening it takes (a key), and how many.
    pub key: Option<(u32, i64)>,
    /// Reward ids (RewardPool, or a world-level pool), each rolled once per bag opened.
    pub pools: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Row {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    player_lv: u32,
    #[serde(rename = "UseItemID")]
    use_item_id: Option<u32>,
    #[serde(default)]
    use_item_count: i64,
    #[serde(default)]
    gift_bag_group: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    #[serde(rename = "RewardPoolGroupID")]
    pool: u32,
}

pub fn load(dir: &Path) -> Result<HashMap<u32, GiftBag>> {
    Ok(rows::<Row>(dir, "GiftBag.json", "GiftBag")?
        .into_iter()
        .map(|r| {
            (
                r.id,
                GiftBag {
                    id: r.id,
                    level: r.player_lv,
                    key: r.use_item_id.map(|i| (i, r.use_item_count.max(1))),
                    pools: r.gift_bag_group.into_iter().map(|g| g.pool).collect(),
                },
            )
        })
        .collect())
}
