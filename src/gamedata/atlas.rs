//! The Astral Atlas (MoonStone tables; the client's AbilityBadge requests): a page per field,
//! its boxes bought with that field's star keys, and goals that give the keys.
//!
//! - StoneAreaData: page (ID) -> its scene, star key (ItemID), the item that opens the Atlas
//!   (UnlockItemID), its grid of boxes (UnlockID), its goals (RewardQuestID) and the boxes that
//!   finish it (UnlockCount).
//! - StoneUnlockData: a grid's boxes; a slot without a StringID is empty. A box costs ItemCount
//!   of the page's key, and needs one of its RelateBoxIDs bought and every UnlockAchieveID
//!   condition met (a box with neither starts a branch). The client reads a condition as met only
//!   from the Atlas list (MoonStoneData.IsUnlockAchieve -> ConditionSystem), so the list carries
//!   every box condition of every grid (50001000 and 50001001).
//! - StoneRewardQuestData: the page's goals (Achieve conditions); each gives one star key.
//! - AtlasRewards.json (read from the boxes' descriptions): what each box and each finished page
//!   gives (items, exploration bag slots).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::quests::{Condition, load_conditions};
use super::rows;

#[derive(Debug, Clone, Default)]
pub struct AtlasBox {
    pub cost: i64,
    pub neighbours: Vec<u32>,
    /// Achieve conditions, all to be met.
    pub conditions: Vec<u32>,
    pub items: Vec<(u32, i64)>,
    pub bag_slots: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Page {
    pub id: u32,
    pub key: u32,
    /// The item a player needs to use the Atlas at all.
    pub opener: u32,
    pub boxes: HashMap<u32, AtlasBox>,
    /// Boxes bought before the page's reward can be claimed.
    pub to_finish: usize,
    pub goals: Vec<u32>,
    pub reward: Vec<(u32, i64)>,
}

#[derive(Debug, Default)]
pub struct Atlas {
    pub pages: HashMap<u32, Page>,
    /// Goal -> its page.
    goal_page: HashMap<u32, u32>,
    /// The conditions of boxes and goals.
    pub conditions: HashMap<u32, Condition>,
    /// Every condition a box of any grid asks for, in id order.
    pub box_conditions: Vec<u32>,
    /// (EAchieveCondition, scene) -> the goals counting it there (Param holds the scene).
    goals_by_kind: HashMap<(u32, u32), Vec<u32>>,
}

impl Atlas {
    pub fn page_of_goal(&self, goal: u32) -> Option<&Page> {
        self.pages.get(self.goal_page.get(&goal)?)
    }

    /// The goals that count this kind of thing done in this scene.
    pub fn goals(&self, kind: u32, scene: u32) -> &[u32] {
        self.goals_by_kind
            .get(&(kind, scene))
            .map_or(&[], Vec::as_slice)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let grids: HashMap<u32, Vec<BoxRow>> =
            rows::<GridRow>(dir, "MoonStone.json", "StoneUnlockData")?
                .into_iter()
                .map(|g| (g.id, g.boxes))
                .collect();
        let goals: HashMap<u32, Vec<u32>> =
            rows::<GoalsRow>(dir, "MoonStone.json", "StoneRewardQuestData")?
                .into_iter()
                .map(|q| (q.id, q.goals.into_iter().map(|g| g.condition).collect()))
                .collect();
        let path = dir.join("AtlasRewards.json");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("{} (game data in data/cfg, see README)", path.display()))?;
        let rewards: RewardsFile = serde_json::from_str(&text).context("AtlasRewards.json")?;
        let mut pages = HashMap::new();
        for a in rows::<AreaRow>(dir, "MoonStone.json", "StoneAreaData")? {
            let given = rewards.pages.get(&a.id.to_string());
            let boxes = grids
                .get(&a.unlock_id)
                .into_iter()
                .flatten()
                .filter(|b| b.string_id.is_some())
                .map(|b| {
                    let got = given.and_then(|g| g.boxes.get(&b.box_id.to_string()));
                    let atlas_box = AtlasBox {
                        cost: b.item_count,
                        neighbours: b.relate_box_ids.clone(),
                        conditions: b.unlock_achieve_id.clone(),
                        items: got.map(|g| g.items.clone()).unwrap_or_default(),
                        bag_slots: got.map_or(0, |g| g.bag_slots),
                    };
                    (b.box_id, atlas_box)
                })
                .collect();
            let page = Page {
                id: a.id,
                key: a.item_id,
                opener: a.unlock_item_id,
                boxes,
                to_finish: a.unlock_count as usize,
                goals: goals.get(&a.reward_quest_id).cloned().unwrap_or_default(),
                reward: given.map(|g| g.reward.clone()).unwrap_or_default(),
            };
            pages.insert(a.id, page);
        }
        let goal_page = pages
            .values()
            .flat_map(|p| p.goals.iter().map(move |&g| (g, p.id)))
            .collect();
        let mut box_conditions: Vec<u32> = grids
            .values()
            .flatten()
            .flat_map(|b| &b.unlock_achieve_id)
            .copied()
            .collect();
        box_conditions.sort_unstable();
        box_conditions.dedup();
        let used: HashSet<u32> = pages
            .values()
            .flat_map(|p| &p.goals)
            .chain(&box_conditions)
            .copied()
            .collect();
        let conditions = load_conditions(dir, &used)?;
        let mut goals_by_kind: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
        for c in pages
            .values()
            .flat_map(|p| &p.goals)
            .filter_map(|g| conditions.get(g))
        {
            if let Some(&scene) = c.params.first() {
                goals_by_kind.entry((c.kind, scene)).or_default().push(c.id);
            }
        }
        Ok(Self {
            pages,
            goal_page,
            conditions,
            box_conditions,
            goals_by_kind,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AreaRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ItemID")]
    item_id: u32,
    #[serde(rename = "UnlockItemID", default)]
    unlock_item_id: u32,
    #[serde(rename = "UnlockID")]
    unlock_id: u32,
    #[serde(rename = "RewardQuestID", default)]
    reward_quest_id: u32,
    #[serde(default)]
    unlock_count: u32,
}

#[derive(Deserialize)]
struct GridRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "StoneUnlockDataGroupInfo", default)]
    boxes: Vec<BoxRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BoxRow {
    #[serde(rename = "BoxID")]
    box_id: u32,
    #[serde(rename = "StringID")]
    string_id: Option<u32>,
    #[serde(default)]
    item_count: i64,
    #[serde(rename = "RelateBoxIDs", default)]
    relate_box_ids: Vec<u32>,
    #[serde(rename = "UnlockAchieveID", default)]
    unlock_achieve_id: Vec<u32>,
}

#[derive(Deserialize)]
struct GoalsRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "StoneRewardQuestDataGroupInfo", default)]
    goals: Vec<GoalRow>,
}

#[derive(Deserialize)]
struct GoalRow {
    #[serde(rename = "AchieveConditionID")]
    condition: u32,
}

#[derive(Deserialize)]
struct RewardsFile {
    pages: HashMap<String, PageRewards>,
}

#[derive(Deserialize)]
struct PageRewards {
    #[serde(default)]
    reward: Vec<(u32, i64)>,
    boxes: HashMap<String, BoxRewards>,
}

#[derive(Deserialize)]
struct BoxRewards {
    items: Vec<(u32, i64)>,
    bag_slots: u32,
}
