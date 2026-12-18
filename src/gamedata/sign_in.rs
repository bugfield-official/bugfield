//! Sign-ins (game::sign_in):
//!   Activity (NewActivityType SevenDaySign, 1)  ID: the activity the client knows; ActivityID: its
//!                     ActivitySign row; OpeningTime / ClosingTime (server time), none: always
//!                     on (2001, the new player's 7 days, and 2003, the welcome gift)
//!   ActivitySign      per row its days (Days) and each day's items (ActivitySignRewardItem)

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::rows;
use super::shop::parse_time;

/// Activity.NewActivityType of sign-ins (EActivityType SevenDaySign).
const SIGN_IN: u32 = 1;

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
struct SignRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    activity_sign_item: Vec<DayRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DayRow {
    days: u32,
    #[serde(default)]
    activity_sign_reward_item: Vec<ItemRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemRow {
    #[serde(rename = "ItemID")]
    item_id: u32,
    item_num: i64,
}

#[derive(Debug, Clone)]
pub struct SignIn {
    /// The activity id the client knows it by.
    pub activity: u32,
    /// Unix seconds; None: always on.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// Day -> its items (item, count).
    pub days: BTreeMap<u32, Vec<(u32, i64)>>,
}

impl SignIn {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| t <= now) && self.closes.is_none_or(|t| now <= t)
    }
}

#[derive(Debug, Default)]
pub struct SignIns {
    /// In the Activity table's order.
    pub list: Vec<SignIn>,
}

impl SignIns {
    /// `tz`: the server time zone the tables' times are in (seconds east of UTC).
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let days: HashMap<u32, BTreeMap<u32, Vec<(u32, i64)>>> =
            rows::<SignRow>(dir, "ActivitySign.json", "ActivitySign")?
                .into_iter()
                .map(|r| {
                    let days = (r.activity_sign_item.into_iter())
                        .map(|d| {
                            let items = (d.activity_sign_reward_item.into_iter())
                                .map(|i| (i.item_id, i.item_num))
                                .collect();
                            (d.days, items)
                        })
                        .collect();
                    (r.id, days)
                })
                .collect();
        let mut list = Vec::new();
        for a in rows::<ActivityRow>(dir, "Activity.json", "Activity")? {
            if a.new_activity_type != SIGN_IN {
                continue;
            }
            let Some(d) = days.get(&a.activity_id) else {
                bail!("sign-in {}: no ActivitySign row {}", a.id, a.activity_id);
            };
            let time = |t: &Option<String>| t.as_deref().and_then(|s| parse_time(s, tz));
            list.push(SignIn {
                activity: a.id,
                opens: time(&a.opening_time),
                closes: time(&a.closing_time),
                days: d.clone(),
            });
        }
        Ok(Self { list })
    }

    pub fn get(&self, activity: u32) -> Option<&SignIn> {
        self.list.iter().find(|s| s.activity == activity)
    }

    /// The sign-ins running at `now`.
    pub fn open_at(&self, now: i64) -> impl Iterator<Item = &SignIn> {
        self.list.iter().filter(move |s| s.open_at(now))
    }
}
