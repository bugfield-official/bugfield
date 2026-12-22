//! Investigations and the gaps they uncover (Explore.json, GlobalConfig Explore_*).
//!
//! ExploreArea: an area's time, the scene and the item that open it, and the items it can give;
//! no table has their counts (`COUNTS`). An easy area uncovers the first gap, a middle one the
//! second, a hard one the third. ExploreInterval: how long a gap stays and takes, and its
//! Stamina for who opens it and for who joins. What a gap pays: the reward pools `Gap::reward`.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// How much of an item an area gives, for those that come more than one at a time.
const COUNTS: [(u32, u32, i64); 13] = [
    (10101, 101, 100),
    (10101, 109, 20),
    (10102, 101, 300),
    (10102, 10, 5),
    (10201, 101, 1000),
    (10201, 102, 10),
    (10201, 2020, 2),
    (10202, 10, 20),
    (10202, 11, 10),
    (10202, 2070, 2),
    (10301, 101, 3000),
    (10301, 102, 30),
    (10301, 10, 40),
];
/// The gap an easy area uncovers; each difficulty above has the next.
const FIRST_GAP: u32 = 101;
/// A gap's reward pools: its number after 30, then 1 for who opened it, 2 for who joined.
const FIRST_POOL: u32 = 3010;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub seconds: i64,
    /// What a minute less costs (item, count).
    pub hurry: (u32, i64),
    pub scene: u32,
    pub level: u32,
    /// Held to investigate here, not spent.
    pub needs: Option<u32>,
    /// (item, count), each once.
    pub items: Vec<(u32, i64)>,
    /// 0 easy, 1 middle, 2 hard.
    pub difficulty: usize,
    /// The gap it can uncover.
    pub gap: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub id: u32,
    /// How long it can be opened, in seconds.
    pub stays: i64,
    pub seconds: i64,
    /// Item, and how much of it who opens the gap pays, and who joins.
    pub cost: (u32, i64, i64),
    pub hurry: (u32, i64),
}

impl Gap {
    /// The reward pool of who opened it, or of who joined.
    pub fn reward(&self, owner: bool) -> u32 {
        let number = self.id + 1 - FIRST_GAP;
        FIRST_POOL + (number - 1) * 10 + if owner { 1 } else { 2 }
    }
}

#[derive(Debug, Default)]
pub struct Investigations {
    pub areas: HashMap<u32, Area>,
    pub gaps: HashMap<u32, Gap>,
    /// How many investigations run at a time.
    pub at_once: usize,
    /// How many percent of the time left each player who joins takes off a gap.
    pub join_percent: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AreaRow {
    #[serde(rename = "ID")]
    id: u32,
    need_time: i64,
    quick_need_item: u32,
    quick_need_item_count: i64,
    #[serde(rename = "NeedSceneID")]
    need_scene_id: u32,
    #[serde(default)]
    need_player_level: u32,
    need_item: Option<u32>,
    explore_area_item: Vec<ItemRow>,
    #[serde(default)]
    new_explore_difficulty: usize,
}

#[derive(Deserialize)]
struct ItemRow {
    #[serde(rename = "RewarItemID")]
    id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GapRow {
    #[serde(rename = "ID")]
    id: u32,
    retention_time: i64,
    time: i64,
    #[serde(rename = "NeedItemID")]
    need_item_id: u32,
    captain_count: i64,
    member_count: i64,
    quick_need_item: u32,
    quick_need_item_count: i64,
}

impl Investigations {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let number = |key: &str| {
            let n = items.global_number(key).filter(|n| *n > 0);
            n.with_context(|| format!("GlobalConfig {key}"))
        };
        let gaps: HashMap<u32, Gap> = rows::<GapRow>(dir, "Explore.json", "ExploreInterval")?
            .into_iter()
            .map(|r| {
                let gap = Gap {
                    id: r.id,
                    stays: r.retention_time,
                    seconds: r.time,
                    cost: (r.need_item_id, r.captain_count, r.member_count),
                    hurry: (r.quick_need_item, r.quick_need_item_count),
                };
                (r.id, gap)
            })
            .collect();
        for gap in gaps.values() {
            ensure!(
                items.has_reward(gap.reward(true)) && items.has_reward(gap.reward(false)),
                "Explore.json ExploreInterval {}: no reward pools",
                gap.id
            );
        }
        let count = |area: u32, item: u32| {
            let found = COUNTS.iter().find(|c| (c.0, c.1) == (area, item));
            found.map_or(1, |c| c.2)
        };
        let areas = rows::<AreaRow>(dir, "Explore.json", "ExploreArea")?
            .into_iter()
            .map(|r| {
                let mut found: Vec<(u32, i64)> = vec![];
                for item in r.explore_area_item {
                    if found.iter().all(|(id, _)| *id != item.id) {
                        found.push((item.id, count(r.id, item.id)));
                    }
                }
                let gap = FIRST_GAP + r.new_explore_difficulty as u32;
                ensure!(
                    !found.is_empty() && gaps.contains_key(&gap),
                    "Explore.json ExploreArea {}: no items or no gap {gap}",
                    r.id
                );
                let area = Area {
                    seconds: r.need_time,
                    hurry: (r.quick_need_item, r.quick_need_item_count),
                    scene: r.need_scene_id,
                    level: r.need_player_level,
                    needs: r.need_item,
                    items: found,
                    difficulty: r.new_explore_difficulty,
                    gap,
                };
                Ok((r.id, area))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            areas,
            gaps,
            at_once: number("Explore_ProcessIng_MaxCount")? as usize,
            join_percent: number("Explore_InterVal_ReduceTime")?,
        })
    }
}
