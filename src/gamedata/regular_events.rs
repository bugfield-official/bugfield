//! Regular events (game::regular_events), such as Daily Dessert:
//!   Activity (NewActivityType ActivityRegular, 4)  ID: the activity the client knows;
//!                     ActivityID: its ActivityRegular row; OpeningTime / ClosingTime (server
//!                     time), none: always on (4008 Daily Dessert)
//!   ActivityRegular   its pools: DailyPoolID (prizes again every game day), RandomPoolID,
//!                     PoolID (the event's own prizes)
//!   ActivityRegularPool  per pool its prizes: an achievement (Achieve) and its items
//!
//! Only daily prizes for logging in are built: Achieve NewAchieveCondition LoginDays with
//! CountParam 1, done by the day's first login (Daily Dessert's one prize, 80400801, claimable
//! at every first login of a day). Daily prizes of other kinds (4007's kind 84), random pools
//! and event pools are not built, since no event that has them runs now. An event is listed
//! only if it has login prizes.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::rows;
use super::shop::parse_time;

/// Activity.NewActivityType of regular events (EActivityType ActivityRegular).
const REGULAR: u32 = 4;
/// Achieve.NewAchieveCondition (EAchieveCondition LoginDays).
const LOGIN_DAYS: i32 = 82;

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
struct RegularRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "DailyPoolID", default)]
    daily_pool: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    activity_regular_pool_item: Vec<PrizeRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PrizeRow {
    #[serde(rename = "AchieveID")]
    achieve: u32,
    #[serde(default)]
    activity_regular_pool_reward_item: Vec<ItemRow>,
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
struct AchieveRow {
    #[serde(rename = "ID", default)]
    id: u32,
    #[serde(default)]
    count_param: u32,
    #[serde(default)]
    new_achieve_condition: i32,
}

/// A prize: its achievement and the items it gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prize {
    pub achieve: u32,
    pub items: Vec<(u32, i64)>,
}

#[derive(Debug, Clone)]
pub struct RegularEvent {
    /// The activity id the client knows it by.
    pub activity: u32,
    /// Unix seconds; None: always on.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// The daily prizes for logging in.
    pub daily: Vec<Prize>,
}

impl RegularEvent {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| t <= now) && self.closes.is_none_or(|t| now <= t)
    }

    pub fn daily_prize(&self, achieve: u32) -> Option<&Prize> {
        self.daily.iter().find(|p| p.achieve == achieve)
    }
}

#[derive(Debug, Default)]
pub struct RegularEvents {
    /// In the Activity table's order.
    pub list: Vec<RegularEvent>,
}

impl RegularEvents {
    /// `tz`: the server time zone the tables' times are in (seconds east of UTC).
    pub fn load(dir: &Path, tz: i64, items: &Items) -> Result<Self> {
        let login: HashMap<u32, bool> = rows::<AchieveRow>(dir, "Achieve.json", "Achieve")?
            .into_iter()
            .map(|a| {
                let daily_login = a.new_achieve_condition == LOGIN_DAYS && a.count_param == 1;
                (a.id, daily_login)
            })
            .collect();
        let pools: HashMap<u32, Vec<PrizeRow>> =
            rows::<PoolRow>(dir, "ActivityRegular.json", "ActivityRegularPool")?
                .into_iter()
                .map(|p| (p.id, p.activity_regular_pool_item))
                .collect();
        let daily_pools: HashMap<u32, u32> =
            rows::<RegularRow>(dir, "ActivityRegular.json", "ActivityRegular")?
                .into_iter()
                .map(|r| (r.id, r.daily_pool))
                .collect();
        let mut list = Vec::new();
        for a in rows::<ActivityRow>(dir, "Activity.json", "Activity")? {
            if a.new_activity_type != REGULAR {
                continue;
            }
            let pool = daily_pools.get(&a.activity_id).copied().unwrap_or(0);
            let mut daily = Vec::new();
            for p in pools.get(&pool).into_iter().flatten() {
                if !login.get(&p.achieve).copied().unwrap_or(false) {
                    continue; // Another kind of daily prize: not built
                }
                let prize = Prize {
                    achieve: p.achieve,
                    items: (p.activity_regular_pool_reward_item.iter())
                        .map(|i| (i.item_id, i.item_num))
                        .collect(),
                };
                if let Some((bad, _)) = prize.items.iter().find(|(i, _)| items.item(*i).is_none()) {
                    bail!(
                        "regular event {}: prize {} gives no item {bad}",
                        a.id,
                        p.achieve
                    );
                }
                daily.push(prize);
            }
            if daily.is_empty() {
                continue;
            }
            let time = |t: &Option<String>| t.as_deref().and_then(|s| parse_time(s, tz));
            list.push(RegularEvent {
                activity: a.id,
                opens: time(&a.opening_time),
                closes: time(&a.closing_time),
                daily,
            });
        }
        Ok(Self { list })
    }

    pub fn get(&self, activity: u32) -> Option<&RegularEvent> {
        self.list.iter().find(|e| e.activity == activity)
    }

    /// The events running at `now`.
    pub fn open_at(&self, now: i64) -> impl Iterator<Item = &RegularEvent> {
        self.list.iter().filter(move |e| e.open_at(now))
    }
}
