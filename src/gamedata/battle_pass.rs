//! The battle pass (game::battle_pass):
//!   Activity (NewActivityType BattlePass, 3)  ID: the pass the client knows; ActivityID: its
//!                     BattlePass row; OpeningTime / ClosingTime (server time): one a month
//!   BattlePass        ShopID (the paid track's purchase for money; the Pass Activation Card
//!                     opens it instead, game::battle_pass), MaxExp (the EXP a week can
//!                     add), DayQuestID / WeekQuestID / SeasonQuestID (its quest lists), and per
//!                     level its EXP and two rewards: the free track's first, the paid track's
//!                     second
//!   BattlePassQueset  per list its quests: AchieveID (the quest's one condition) and the EXP
//!                     its claim adds

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::quests::{Condition, load_conditions};
use super::rows;
use super::shop::parse_time;

/// Activity.NewActivityType of battle passes (EActivityType BattlePass).
const BATTLE_PASS: u32 = 3;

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
struct PassRow {
    #[serde(rename = "ID")]
    id: u32,
    max_exp: u32,
    #[serde(rename = "DayQuestID")]
    day_quest_id: u32,
    #[serde(rename = "WeekQuestID")]
    week_quest_id: u32,
    #[serde(rename = "SeasonQuestID")]
    season_quest_id: u32,
    #[serde(default)]
    battle_pass_level_ups: Vec<LevelRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    level: u32,
    exp: u32,
    #[serde(default)]
    battle_pass_reward: Vec<ItemRow>,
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
struct ListRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    battle_pass_queset_item: Vec<QuestRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QuestRow {
    #[serde(rename = "AchieveID")]
    achieve_id: u32,
    exp: u32,
}

/// How often a pass quest starts again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Every {
    Day,
    Week,
    /// Once for the whole pass.
    Season,
}

#[derive(Debug, Clone, Copy)]
pub struct PassQuest {
    pub every: Every,
    /// What claiming it adds.
    pub exp: u32,
}

#[derive(Debug, Clone)]
pub struct Level {
    /// The EXP from the level below to this one.
    pub exp: u32,
    /// The free track's reward.
    pub free: Vec<(u32, i64)>,
    /// The paid track's reward.
    pub paid: Vec<(u32, i64)>,
}

#[derive(Debug, Clone)]
pub struct Pass {
    /// The activity id the client knows it by.
    pub activity: u32,
    /// Unix seconds.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// The EXP a week can add.
    pub week_cap: u32,
    /// Level -> its EXP and its free and paid rewards, from 1.
    pub levels: BTreeMap<u32, Level>,
    /// Achievement (the quest's condition) -> the quest.
    pub quests: BTreeMap<u32, PassQuest>,
}

impl Pass {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| t <= now) && self.closes.is_none_or(|t| now <= t)
    }

    pub fn max_level(&self) -> u32 {
        self.levels.keys().last().copied().unwrap_or(0)
    }

    /// The level `total` EXP reaches and the EXP into the next one.
    pub fn level_of(&self, total: u32) -> (u32, u32) {
        let mut left = total;
        let mut level = 0;
        for (&l, cfg) in &self.levels {
            if left < cfg.exp {
                break;
            }
            left -= cfg.exp;
            level = l;
        }
        (level, left)
    }

    /// The EXP every level together takes.
    pub fn total_exp(&self) -> u32 {
        self.levels.values().map(|l| l.exp).sum()
    }
}

#[derive(Debug, Default)]
pub struct BattlePasses {
    /// In the Activity table's order.
    pub list: Vec<Pass>,
    /// The quests' conditions (their achievements).
    pub conditions: HashMap<u32, Condition>,
    /// What opening a pass's paid track gives (GlobalConfig BattlePass_Buys_Reward).
    pub opening_reward: Option<(u32, i64)>,
    /// What bought EXP costs, and how much EXP that is (GlobalConfig BattlePass_BuyExp_Currency,
    /// "item:count:EXP").
    pub exp_price: Option<((u32, i64), u32)>,
}

impl BattlePasses {
    /// `tz`: the server time zone the tables' times are in (seconds east of UTC).
    pub fn load(dir: &Path, tz: i64, items: &Items) -> Result<Self> {
        let passes: HashMap<u32, PassRow> = rows::<PassRow>(dir, "BattlePass.json", "BattlePass")?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        let lists: HashMap<u32, Vec<QuestRow>> =
            rows::<ListRow>(dir, "BattlePass.json", "BattlePassQueset")?
                .into_iter()
                .map(|r| (r.id, r.battle_pass_queset_item))
                .collect();
        let mut list = Vec::new();
        for a in rows::<ActivityRow>(dir, "Activity.json", "Activity")? {
            if a.new_activity_type != BATTLE_PASS {
                continue;
            }
            let Some(p) = passes.get(&a.activity_id) else {
                bail!("battle pass {}: no BattlePass row {}", a.id, a.activity_id);
            };
            let mut quests = BTreeMap::new();
            for (every, id) in [
                (Every::Day, p.day_quest_id),
                (Every::Week, p.week_quest_id),
                (Every::Season, p.season_quest_id),
            ] {
                let Some(l) = lists.get(&id) else {
                    bail!("battle pass {}: no quest list {id}", a.id);
                };
                for q in l {
                    quests.insert(q.achieve_id, PassQuest { every, exp: q.exp });
                }
            }
            let levels = (p.battle_pass_level_ups.iter())
                .map(|l| {
                    let reward = |i: usize| {
                        (l.battle_pass_reward.get(i))
                            .map(|r| vec![(r.item_id, r.item_num)])
                            .unwrap_or_default()
                    };
                    let (free, paid) = (reward(0), reward(1));
                    (
                        l.level,
                        Level {
                            exp: l.exp,
                            free,
                            paid,
                        },
                    )
                })
                .collect();
            let time = |t: &Option<String>| t.as_deref().and_then(|s| parse_time(s, tz));
            list.push(Pass {
                activity: a.id,
                opens: time(&a.opening_time),
                closes: time(&a.closing_time),
                week_cap: p.max_exp,
                levels,
                quests,
            });
        }
        let used: HashSet<u32> = (list.iter())
            .flat_map(|p| p.quests.keys().copied())
            .collect();
        let conditions = load_conditions(dir, &used)?;
        if let Some(missing) = used.iter().find(|id| !conditions.contains_key(id)) {
            bail!("battle pass quest {missing}: no Achieve row");
        }
        Ok(Self {
            list,
            conditions,
            opening_reward: items.global_cost("BattlePass_Buys_Reward"),
            exp_price: items.global_price("BattlePass_BuyExp_Currency"),
        })
    }

    pub fn get(&self, activity: u32) -> Option<&Pass> {
        self.list.iter().find(|p| p.activity == activity)
    }

    /// The pass running at `now`, if any (one a month).
    pub fn running(&self, now: i64) -> Option<&Pass> {
        self.list.iter().find(|p| p.open_at(now))
    }
}
