//! Event quests (game::activity_quests):
//!   Activity (NewActivityType SevenDayQuest, 0)  ID: the activity the client knows; ActivityID:
//!                     its ActivityQuest row; OpeningTime / ClosingTime (server time), none: no
//!                     end (1001, the new player's seven days, from 2025-11-06 05:00)
//!   ActivityQuest     per row its quests (ActivityQuestAchieveItems: the day that shows it,
//!                     its achievement, which is the quest's one condition, and its items) and
//!                     its progress rewards (ActivityQuestRewardID)
//!   ActivityQuestReward  per id its steps: Index, the points that open it (ConditionItemID /
//!                     ConditionItemNum: an item held) and its items

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::quests::{Condition, load_conditions};
use super::rows;
use super::shop::parse_time;

/// Activity.NewActivityType of event quests (EActivityType SevenDayQuest).
const SEVEN_DAY_QUEST: u32 = 0;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ActivityRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ActivityID", default)]
    activity_id: u32,
    #[serde(default)]
    new_activity_type: u32,
    opening_time: Option<String>,
    closing_time: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QuestRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ActivityQuestRewardID", default)]
    reward_id: u32,
    #[serde(default)]
    activity_quest_achieve_items: Vec<AchieveRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveRow {
    days: u32,
    #[serde(rename = "AchieveID")]
    achieve_id: u32,
    #[serde(default)]
    activity_quest_item: Vec<ItemRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemRow {
    #[serde(rename = "ItemID")]
    item_id: u32,
    item_num: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    activity_quest_reward_item: Vec<StepRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StepRow {
    index: u32,
    #[serde(rename = "ConditionItemID")]
    condition_item_id: u32,
    condition_item_num: i64,
    #[serde(rename = "RewardItemID")]
    reward_item_id: u32,
    reward_item_num: i64,
}

/// One quest of an event: the day it shows from and what claiming it gives.
#[derive(Debug, Clone)]
pub struct EventQuest {
    pub day: u32,
    pub items: Vec<(u32, i64)>,
}

/// A progress reward: open once the player holds `need` of `item` (the points the quests give).
#[derive(Debug, Clone)]
pub struct Step {
    pub item: u32,
    pub need: i64,
    pub reward: (u32, i64),
}

#[derive(Debug, Clone)]
pub struct EventQuests {
    /// The activity id the client knows it by.
    pub activity: u32,
    /// Unix seconds; None: always on.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// Achievement (the quest's condition) -> the quest.
    pub quests: BTreeMap<u32, EventQuest>,
    /// Index -> the progress reward.
    pub steps: BTreeMap<u32, Step>,
}

impl EventQuests {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| t <= now) && self.closes.is_none_or(|t| now <= t)
    }
}

#[derive(Debug, Default)]
pub struct ActivityQuests {
    /// In the Activity table's order.
    pub list: Vec<EventQuests>,
    /// The quests' conditions (their achievements).
    pub conditions: HashMap<u32, Condition>,
}

impl ActivityQuests {
    /// `tz`: the server time zone the tables' times are in (seconds east of UTC).
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let quests: HashMap<u32, QuestRow> =
            rows::<QuestRow>(dir, "ActivityQuest.json", "ActivityQuest")?
                .into_iter()
                .map(|r| (r.id, r))
                .collect();
        let steps: HashMap<u32, BTreeMap<u32, Step>> =
            rows::<RewardRow>(dir, "ActivityQuest.json", "ActivityQuestReward")?
                .into_iter()
                .map(|r| {
                    let steps = (r.activity_quest_reward_item.into_iter())
                        .map(|s| {
                            let step = Step {
                                item: s.condition_item_id,
                                need: s.condition_item_num,
                                reward: (s.reward_item_id, s.reward_item_num),
                            };
                            (s.index, step)
                        })
                        .collect();
                    (r.id, steps)
                })
                .collect();
        let mut list = Vec::new();
        for a in rows::<ActivityRow>(dir, "Activity.json", "Activity")? {
            if a.new_activity_type != SEVEN_DAY_QUEST || a.activity_id == 0 {
                continue;
            }
            let Some(q) = quests.get(&a.activity_id) else {
                bail!(
                    "event quests {}: no ActivityQuest row {}",
                    a.id,
                    a.activity_id
                );
            };
            let time = |t: &Option<String>| t.as_deref().and_then(|s| parse_time(s, tz));
            list.push(EventQuests {
                activity: a.id,
                opens: time(&a.opening_time),
                closes: time(&a.closing_time),
                quests: (q.activity_quest_achieve_items.iter())
                    .map(|r| {
                        let items = (r.activity_quest_item.iter())
                            .map(|i| (i.item_id, i.item_num))
                            .collect();
                        (r.achieve_id, EventQuest { day: r.days, items })
                    })
                    .collect(),
                steps: steps.get(&q.reward_id).cloned().unwrap_or_default(),
            });
        }
        let used: HashSet<u32> = (list.iter())
            .flat_map(|e| e.quests.keys().copied())
            .collect();
        let conditions = load_conditions(dir, &used)?;
        if let Some(missing) = used.iter().find(|id| !conditions.contains_key(id)) {
            bail!("event quest {missing}: no Achieve row");
        }
        Ok(Self { list, conditions })
    }

    pub fn get(&self, activity: u32) -> Option<&EventQuests> {
        self.list.iter().find(|e| e.activity == activity)
    }

    /// The events running at `now`.
    pub fn open_at(&self, now: i64) -> impl Iterator<Item = &EventQuests> {
        self.list.iter().filter(move |e| e.open_at(now))
    }
}
