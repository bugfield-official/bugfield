//! The wishing tree's daily conversion (DailyTask.json DailyTaskReward): row n is the day's
//! n-th conversion of Wish Fragments into a Wish Stone and what it costs (60 for the first
//! four, rising to 420 for the 20th; the 21st costs 5000, which in practice ends the day).
//!
//! The daily wishing tasks: Quest rows of EQuestType RandomEventQuest, in pools by their
//! numbering (the table has no group for them; QuestGroup is each quest's own id): 520 (twice
//! 521's counts), 521 (stamina, energy, fragments, gold, a crate, kills, a part-time job), 522
//! (emoji, a plaza like, a friend, furniture, an outfit, an interaction item), 523 (a crate,
//! an encounter or an event in a named field), 524 (fishing, cooking, eating, crafting...).
//! Which pools fill the four slots is the server's rule, not in any table: `SLOTS`.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, ensure};
use serde::Deserialize;

use super::quests::Quests;
use super::rows;

/// EQuestType RandomEventQuest: the daily wishing tasks.
const RANDOM_EVENT_QUEST: i32 = 7;

/// The pools each of the day's four slots draws from (slot 1 first): slot 1 draws from 521,
/// slot 2 from any of 522-524, slot 3 from 523 or 524, and slot 4 from 522. The four quests
/// are always different, and 520 is never drawn.
pub const SLOTS: [&[u32]; 4] = [&[521], &[522, 523, 524], &[523, 524], &[522]];

/// Quests of those pools that are never drawn: "Make 1 new friend".
pub const NEVER_DRAWN: [u32; 1] = [522_004];

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StepRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "CostItemID")]
    cost_item_id: u32,
    cost_item_num: i64,
}

#[derive(Debug, Default)]
pub struct Wishing {
    /// The item converted (124 Wish Fragment).
    pub fragment: u32,
    /// Cost of the day's 1st, 2nd... conversion.
    costs: Vec<i64>,
    /// The daily tasks: pool -> its quests, in id order.
    pub pools: BTreeMap<u32, Vec<u32>>,
}

impl Wishing {
    pub fn load(dir: &Path, quests: &Quests) -> Result<Self> {
        let mut steps = rows::<StepRow>(dir, "DailyTask.json", "DailyTaskReward")?;
        steps.sort_by_key(|r| r.id);
        ensure!(!steps.is_empty(), "DailyTask.json: no DailyTaskReward rows");
        for (i, r) in steps.iter().enumerate() {
            ensure!(
                r.id as usize == i + 1,
                "DailyTaskReward: ids not 1..n ({})",
                r.id
            );
            ensure!(
                r.cost_item_num > 0,
                "DailyTaskReward {}: cost {}",
                r.id,
                r.cost_item_num
            );
            ensure!(
                r.cost_item_id == steps[0].cost_item_id,
                "DailyTaskReward {}: cost item {} differs",
                r.id,
                r.cost_item_id
            );
        }
        let mut pools: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for q in quests.quests.values() {
            if q.kind == RANDOM_EVENT_QUEST {
                pools.entry(q.id / 1000).or_default().push(q.id);
            }
        }
        for pool in pools.values_mut() {
            pool.sort_unstable();
        }
        for slot in SLOTS {
            for pool in slot {
                ensure!(
                    pools.contains_key(pool),
                    "Quest.json: no daily task pool {pool}"
                );
            }
        }
        Ok(Self {
            fragment: steps[0].cost_item_id,
            costs: steps.iter().map(|r| r.cost_item_num).collect(),
            pools,
        })
    }

    /// What the conversion after `done` conversions today costs; None once the day's are used.
    pub fn next_cost(&self, done: u32) -> Option<i64> {
        self.costs.get(done as usize).copied()
    }
}
