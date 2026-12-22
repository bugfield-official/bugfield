//! Fishing's tables (Fishing.json, FishPond.json) and the fishing numbers no table has.
//!
//! - FishingInfo: each catch (fish, other, garbage, special): the fishing level it needs, its
//!   UITypeID (which sets the rod wear), size class and length range. NewDayType is in the
//!   table but not kept to: any fish comes up at any time of day.
//! - FishingEvent: what can happen during a cast (ID -> its variants, each an ELifeFishEventType
//!   and a parameter): 0 rod wear (Param1 -5: 5 more wear), 2 catch chance (+Param1).
//! - FishingLevel: what a cast costs at each fishing level (NeedItemID / NeedItemCount).
//! - FishPond: the ponds.
//!
//! The rest: a cast catches something 3 times in 5. Events come one by one, each with its own
//! chance (`EVENT_CHANCES`; 0-3 a cast), and a variant is picked evenly. The wait is `wait_s` of
//! a base of 6-24 s. Rod wear goes by what was caught (`WEAR`): 0 for no catch, +5 per wear
//! event. The catch is drawn among the fish the level allows, weighted towards the bait's
//! favourites (`FAVOURED`) and by size skills.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// Catch chance with no skill and no event.
pub const BASE_CATCH: f64 = 0.6;
/// The base wait before the result, whole seconds, even.
pub const WAIT_S: std::ops::RangeInclusive<u32> = 6..=24;

/// The wait (costTime) for a base wait: Fishing Mastery takes its share off, rounded down.
pub fn wait_s(base: u32, mastery: f64) -> u32 {
    let wait = f64::from(base) * (1.0 - mastery.clamp(0.0, 0.9));
    ((wait + 1e-9).floor() as u32).max(1)
}
/// Rod wear by UITypeID of the catch.
pub const WEAR: [(u32, u32); 6] = [(1, 50), (2, 30), (3, 10), (4, 5), (5, 1), (6, 3)];
/// Each event's chance in a cast. The skill events (210, 220, 230) go by `SKILL_EVENT_CHANCE`.
pub const EVENT_CHANCES: [(u32, f64); 7] = [
    (100, 68.0 / 200.0),
    (200, 65.0 / 200.0),
    (204, 21.0 / 200.0),
    (240, 18.0 / 200.0),
    (250, 20.0 / 200.0),
    (260, 19.0 / 200.0),
    (300, 19.0 / 200.0),
];
/// Each skill event's chance in a cast when its skill is learnt ("Triggered the active skill"),
/// whatever the skill's level.
pub const SKILL_EVENT_CHANCE: f64 = 137.0 / 480.0;
/// How much a catch weighs when the bait used favours it (a fish favours bait
/// Lv.ceil(NeedLevel / 2), as its own text says).
pub const FAVOURED: f64 = 8.0;

/// The size class of the large fish.
pub const LARGE: u32 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct Fish {
    pub id: u32,
    pub need_level: u32,
    pub ui_type: u32,
    /// ELifeFishSizeType: 1 small, 2 middle, LARGE, 0 none.
    pub size: u32,
    pub min: f64,
    pub max: f64,
}

impl Fish {
    /// The bait level it favours.
    pub fn favoured_bait(&self) -> u32 {
        self.need_level.div_ceil(2)
    }

    pub fn wear(&self) -> u32 {
        WEAR.iter()
            .find(|(t, _)| *t == self.ui_type)
            .map_or(0, |w| w.1)
    }
}

/// One variant of an event: (ELifeFishEventType, Param1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventItem {
    pub index: u32,
    pub kind: u32,
    pub param: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Fishing {
    pub fish: Vec<Fish>,
    pub events: HashMap<u32, Vec<EventItem>>,
    /// Fishing level -> what a cast costs.
    pub cast_cost: HashMap<u32, (u32, i64)>,
    pub ponds: Vec<u32>,
}

impl Fishing {
    pub fn load(dir: &Path) -> Result<Self> {
        let fish = rows::<FishRow>(dir, "Fishing.json", "FishingInfo")?
            .into_iter()
            .map(|r| Fish {
                id: r.item_id.unwrap_or(r.id),
                need_level: r.need_level.max(1),
                ui_type: r.ui_type_id,
                size: r.new_size_type,
                min: r.min_size,
                max: r.max_size.max(r.min_size),
            })
            .collect();
        let events = rows::<EventRow>(dir, "Fishing.json", "FishingEvent")?
            .into_iter()
            .map(|r| {
                let items = r
                    .items
                    .into_iter()
                    .map(|i| EventItem {
                        index: i.index,
                        kind: i.new_fish_event_type,
                        param: i.param1,
                    })
                    .collect();
                (r.id, items)
            })
            .collect();
        let cast_cost = rows::<LevelRow>(dir, "Fishing.json", "FishingLevel")?
            .into_iter()
            .filter_map(|r| Some((r.id, (r.need_item_id?, r.need_item_count))))
            .collect();
        let ponds = rows::<PondRow>(dir, "FishPond.json", "FishPond")?
            .into_iter()
            .map(|r| r.id)
            .collect();
        Ok(Self {
            fish,
            events,
            cast_cost,
            ponds,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FishRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ItemID")]
    item_id: Option<u32>,
    #[serde(default)]
    need_level: u32,
    #[serde(rename = "UITypeID", default)]
    ui_type_id: u32,
    #[serde(default)]
    new_size_type: u32,
    #[serde(default)]
    min_size: f64,
    #[serde(default)]
    max_size: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EventRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "FishingEventItems", default)]
    items: Vec<EventItemRow>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EventItemRow {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    new_fish_event_type: u32,
    #[serde(default)]
    param1: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "NeedItemID")]
    need_item_id: Option<u32>,
    #[serde(default)]
    need_item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PondRow {
    #[serde(rename = "ID")]
    id: u32,
}
