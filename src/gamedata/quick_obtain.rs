//! Quick obtaining (QuickObtaining table): materials bought with vitality or Starstones instead of
//! farmed, the price by the player's level.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// One level bracket: from `level` on, `num` of the item cost `vitality` or `starstones`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    pub level: u32,
    pub num: u32,
    pub vitality: u32,
    pub starstones: u32,
}

#[derive(Debug, Default)]
pub struct QuickObtain(HashMap<u32, Vec<Price>>);

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Row {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    quick_obtaining_item: Vec<PriceRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PriceRow {
    #[serde(default)]
    player_level: u32,
    #[serde(default)]
    num: u32,
    #[serde(default)]
    need_vitality: u32,
    #[serde(default)]
    need_specialcurrency: u32,
}

impl QuickObtain {
    pub fn load(dir: &Path) -> Result<Self> {
        Ok(Self(
            rows::<Row>(dir, "QuickObtaining.json", "QuickObtaining")?
                .into_iter()
                .map(|r| {
                    let mut prices: Vec<Price> = r
                        .quick_obtaining_item
                        .into_iter()
                        .map(|p| Price {
                            level: p.player_level,
                            num: p.num.max(1),
                            vitality: p.need_vitality,
                            starstones: p.need_specialcurrency,
                        })
                        .collect();
                    prices.sort_by_key(|p| p.level);
                    (r.id, prices)
                })
                .collect(),
        ))
    }

    /// The price of an item for a player of `level`: the highest bracket not above it.
    pub fn price(&self, item_id: u32, level: u32) -> Option<Price> {
        self.0
            .get(&item_id)?
            .iter()
            .rev()
            .find(|p| p.level <= level)
            .copied()
    }
}
