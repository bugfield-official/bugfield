//! The achievement book (AchieveQuest.json): its groups of goals, each goal a condition of
//! Achieve.json with a reward, and what a whole group and each player level pay.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Result, ensure};
use serde::Deserialize;

use super::items::Items;
use super::quests::{Condition, load_conditions};
use super::rows;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Goal {
    pub condition: Condition,
    pub group: u32,
    pub reward: u32,
}

#[derive(Debug, Default)]
pub struct AchieveBook {
    pub goals: BTreeMap<u32, Goal>,
    /// Group -> the reward for all its goals; none for one the book does not show.
    pub groups: HashMap<u32, Option<u32>>,
    /// Player level -> its reward.
    pub levels: HashMap<u32, u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ShownRow {
    #[serde(rename = "AchieveGroupID")]
    group: u32,
    #[serde(rename = "RewardID")]
    reward: u32,
}

#[derive(Deserialize)]
struct GroupRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "AchieveQuestGroupInfo")]
    goals: Vec<GoalRow>,
}

#[derive(Deserialize)]
struct GoalRow {
    #[serde(rename = "AchieveConditionID")]
    condition: u32,
    #[serde(rename = "RewardID")]
    reward: u32,
}

#[derive(Deserialize)]
struct LevelRow {
    #[serde(rename = "ID")]
    level: u32,
    #[serde(rename = "RewardID")]
    reward: u32,
}

impl AchieveBook {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let shown: HashMap<u32, u32> = rows::<ShownRow>(dir, "AchieveQuest.json", "AchieveQuest")?
            .into_iter()
            .map(|r| (r.group, r.reward))
            .collect();
        let table = rows::<GroupRow>(dir, "AchieveQuest.json", "AchieveQuestGroup")?;
        let ids: HashSet<u32> = (table.iter())
            .flat_map(|g| g.goals.iter().map(|goal| goal.condition))
            .collect();
        let mut conditions = load_conditions(dir, &ids)?;
        let mut book = Self::default();
        for group in table {
            book.groups.insert(group.id, shown.get(&group.id).copied());
            for row in group.goals {
                let Some(condition) = conditions.remove(&row.condition) else {
                    anyhow::bail!("AchieveQuest.json: goal {} has no condition", row.condition);
                };
                let goal = Goal {
                    condition,
                    group: group.id,
                    reward: row.reward,
                };
                book.goals.insert(row.condition, goal);
            }
        }
        for level in rows::<LevelRow>(dir, "Level.json", "PlayerLevel")? {
            book.levels.insert(level.level, level.reward);
        }
        let rewards = (book.goals.values().map(|g| g.reward))
            .chain(shown.into_values())
            .chain(book.levels.values().copied());
        for reward in rewards {
            ensure!(
                items.has_reward(reward),
                "the achievement book: no reward {reward}"
            );
        }
        Ok(book)
    }

    /// The goals of a group, in order.
    pub fn of_group(&self, group: u32) -> impl Iterator<Item = &Goal> {
        self.goals.values().filter(move |g| g.group == group)
    }
}
