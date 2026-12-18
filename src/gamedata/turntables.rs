//! Gachapons (turntables): costume sets drawn piece by piece.
//!
//!   Activity (NewActivityType 6)  when each runs: activity id -> turntable (ActivityID),
//!                                 opening and closing time (server time)
//!   ActivityTurntable             turntable -> its pool, the draw cost (CostItemID x
//!                                 OneNeedItemNum: one gachapon coin, 126)
//!   TurntablePool                 the pieces: item, count, how many times each can be won
//!                                 (LimitNum), weight, featured (IsSpecial)
//!   GlobalConfig TurntableFirstOneNeed  the first draw of a turntable instead costs 6 of item
//!                                 108 (rhombites); a coin is sold for 60 rhombites (Shop)

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::items::Items;
use super::rows;
use super::shop::parse_time;

const TURNTABLE_ACTIVITY: u32 = 6;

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
struct TurntableRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "TurntablePoolID", default)]
    pool_id: u32,
    #[serde(rename = "CostItemID", default)]
    cost_item: u32,
    #[serde(default)]
    one_need_item_num: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    turntable_pool_item: Vec<Piece>,
}

/// A piece of a turntable.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct Piece {
    pub index: u32,
    #[serde(rename = "ItemID")]
    pub item_id: u32,
    pub item_num: u32,
    #[serde(default = "one")]
    pub limit_num: u32,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub is_special: bool,
}

fn one() -> u32 {
    1
}

#[derive(Debug, Clone)]
pub struct Turntable {
    /// The activity id the client knows it by.
    pub activity: u32,
    pub opens: i64,
    pub closes: i64,
    pub pieces: Vec<Piece>,
    /// One draw: (item, count).
    pub cost: (u32, i64),
}

#[derive(Debug, Default)]
pub struct Turntables {
    pub by_activity: HashMap<u32, Turntable>,
    /// The first draw of a turntable: (item, count).
    pub first_cost: Option<(u32, i64)>,
}

impl Turntables {
    pub fn load(dir: &Path, tz: i64, items: &Items) -> Result<Self> {
        let pools: HashMap<u32, Vec<Piece>> =
            rows::<PoolRow>(dir, "ActivityTurntable.json", "TurntablePool")?
                .into_iter()
                .map(|p| (p.id, p.turntable_pool_item))
                .collect();
        let tables: HashMap<u32, TurntableRow> =
            rows::<TurntableRow>(dir, "ActivityTurntable.json", "ActivityTurntable")?
                .into_iter()
                .map(|t| (t.id, t))
                .collect();
        let when = |s: &Option<String>| s.as_deref().and_then(|s| parse_time(s, tz));
        let by_activity = rows::<ActivityRow>(dir, "Activity.json", "Activity")?
            .into_iter()
            .filter(|a| a.new_activity_type == TURNTABLE_ACTIVITY)
            .filter_map(|a| {
                let t = tables.get(&a.activity_id)?;
                let turntable = Turntable {
                    activity: a.id,
                    opens: when(&a.opening_time)?,
                    closes: when(&a.closing_time)?,
                    pieces: pools.get(&t.pool_id).cloned().unwrap_or_default(),
                    cost: (t.cost_item, t.one_need_item_num.max(1)),
                };
                Some((a.id, turntable))
            })
            .collect();
        let first_cost = items
            .global_numbers("TurntableFirstOneNeed")
            .and_then(|v| Some((u32::try_from(*v.first()?).ok()?, *v.get(1)?)));
        Ok(Self {
            by_activity,
            first_cost,
        })
    }

    /// The turntables running at `now` (unix seconds).
    pub fn open(&self, now: i64) -> impl Iterator<Item = &Turntable> {
        self.by_activity
            .values()
            .filter(move |t| (t.opens..=t.closes).contains(&now))
    }
}
