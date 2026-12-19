//! Treasure chests: which stand in each field, how long a field chest takes to come back,
//! which reward pool it rolls, and what one opening gives.
//!
//! The chests of a field: SceneChests.json (index, chest id, type per scene). No client table
//! lists them; they come from the client's SceneData, which holds a field's whole list.
//!
//! Refresh: CollectionTreasureBox.RefreshTime (seconds; 14400 for the field chests), none =
//! opened once for good.
//!
//! Pools: no table names a chest's pool; the Reward table's ids follow the chest ids:
//!   field chest 1SSVV  (scene prefix SS, variant VV) -> world-level pool 1SS2VV0
//!                        (10105 -> 1012050), else the scene's first one, 1SS2010
//!   big chest   1SSxyz                              -> 16SSxyz (101006 -> 1601006), else
//!                        16SS1yz: Orison School's chests 153001 / 153002 have only pools
//!                        1653101 (Happy Cheers) / 1653102 (the Summer Secret set)
//!   a chest dropped by a won fight (box 300000)      -> the scene's field chest pool
//!   tutorial chest 3000N                              -> world-level pool 15020N0
//!                        (30001 -> 1502010: gold x10, 30002 -> 1502020: Starstones x10; no
//!                        chest of a table uses the 150xxxx pools, and no pool names the
//!                        tutorial chests)
//!   (the 30xxxxx pools are the Aberrant Fields' chests: gamedata::dungeons::chest_pool)
//!
//! A big chest's reward is fixed (every map): all of its pool's groups, each item at its
//! listed count (`fixed`). The rest roll, as follows.
//!
//! One opening gives the pool's first item group (the currency: the player level's tier, 25%
//! more per world level, see `pick`) and one more group drawn from the rest (a group listed
//! twice is twice as likely). Each group gives one of its items for the player's level, so an
//! opening gives the currency and at most one other thing.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::items::{Items, RewardItem};
use super::{GOLD, rows};

/// The chest a won field fight or mission drops (EncounterTreasureBox).
pub const DROP_BOX: u32 = 300_000;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RefreshRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    refresh_time: Vec<i64>,
}

#[derive(Deserialize)]
struct SceneChestRow {
    #[serde(rename = "SceneID")]
    scene_id: u32,
    #[serde(rename = "Index")]
    index: u32,
    #[serde(rename = "BoxID")]
    box_id: u32,
    #[serde(rename = "Type")]
    kind: i32,
}

/// A chest standing in a field.
#[derive(Debug, Clone, Copy)]
pub struct SceneChest {
    /// Its place in the scene's list (TreasureBoxData.index).
    pub index: u32,
    pub box_id: u32,
    /// ETreasureBoxType
    pub kind: i32,
}

#[derive(Debug, Default)]
pub struct Chests {
    /// Chest id -> seconds until an opened chest is back.
    refresh: HashMap<u32, i64>,
    /// Scene -> its chests, by index.
    scenes: HashMap<u32, Vec<SceneChest>>,
}

impl Chests {
    pub fn load(dir: &Path) -> Result<Self> {
        let refresh = rows::<RefreshRow>(dir, "TreasureBox.json", "CollectionTreasureBox")?
            .into_iter()
            .filter_map(|r| Some((r.id, *r.refresh_time.first()?)))
            .collect();
        let mut scenes: HashMap<u32, Vec<SceneChest>> = HashMap::new();
        for r in rows::<SceneChestRow>(dir, "SceneChests.json", "SceneChests")? {
            scenes.entry(r.scene_id).or_default().push(SceneChest {
                index: r.index,
                box_id: r.box_id,
                kind: r.kind,
            });
        }
        Ok(Self { refresh, scenes })
    }

    /// The chests standing in a scene (none known: empty).
    pub fn of_scene(&self, scene_id: u32) -> &[SceneChest] {
        self.scenes.get(&scene_id).map_or(&[], Vec::as_slice)
    }

    /// Seconds until an opened chest is back, None if it stays open.
    /// A field chest variant without a row of its own (10105) takes its scene's (10101).
    pub fn refresh_secs(&self, box_id: u32) -> Option<i64> {
        let scene_row = (box_id / 100) * 100 + 1;
        self.refresh
            .get(&box_id)
            .or_else(|| {
                (box_id < 100_000)
                    .then(|| self.refresh.get(&scene_row))
                    .flatten()
            })
            .copied()
            .filter(|s| *s > 0)
    }
}

/// A big chest (1SSxyz): its reward is fixed.
pub fn is_big(box_id: u32) -> bool {
    (100_000..200_000).contains(&box_id)
}

/// The tutorial chests (30001, 30002).
const TUTORIAL_CHESTS: std::ops::RangeInclusive<u32> = 30_001..=30_002;

/// A map's number in its chests' pools: 51 for event map 1001, 52 for 1002, else its own.
fn pool_map(scene_id: u32) -> u32 {
    match scene_id {
        1001.. => scene_id - 950,
        _ => scene_id,
    }
}

/// The reward pools a chest rolls in a scene (each rolled once), empty if it has none.
pub fn pools(items: &Items, box_id: u32, scene_id: u32) -> Vec<u32> {
    if TUTORIAL_CHESTS.contains(&box_id) {
        let pool = 1_502_000 + (box_id - 30_000) * 10;
        return [pool]
            .into_iter()
            .filter(|p| items.has_reward(*p))
            .collect();
    }
    let id = box_id.to_string();
    let candidates = match id.len() {
        _ if box_id == DROP_BOX => vec![format!("1{:02}2010", pool_map(scene_id))],
        5 => vec![
            format!("{}2{}0", &id[..3], &id[3..]),
            format!("{}2010", &id[..3]),
        ],
        6 => vec![
            format!("16{}", &id[1..]),
            format!("16{}1{}", &id[1..3], &id[4..]),
        ],
        _ => vec![],
    };
    candidates
        .into_iter()
        .filter_map(|c| c.parse().ok())
        .find(|p| items.has_reward(*p))
        .into_iter()
        .collect()
}

/// What a big chest with this pool gives: one draw of every group among the items `allowed`
/// for the player (Items::roll_group); items the bag cannot take (`grantable`) are left out.
pub fn fixed(
    items: &Items,
    pool: u32,
    level: u32,
    world_level: u32,
    grantable: impl Fn(u32) -> bool,
    allowed: &dyn Fn(u32) -> bool,
) -> Vec<(u32, i64)> {
    items
        .pool_groups(pool, world_level)
        .iter()
        .flat_map(|g| items.roll_group(*g, level, allowed))
        .filter(|(id, _)| grantable(*id))
        .collect()
}

/// The gold of a chest with this pool: its first group alone, as `roll` gives it (a challenge's
/// or a puzzle's chest holds the field drop pool's gold).
pub fn gold(items: &Items, pool: u32, level: u32, world_level: u32) -> Vec<(u32, i64)> {
    let groups = items.pool_groups(pool, world_level);
    (groups.first())
        .and_then(|&g| pick(&items.group_items(g, level), world_level))
        .into_iter()
        .collect()
}

/// What one opening of a chest with this pool gives (see the module notes).
///
/// `grantable` says which items the bag can take: groups of others (characters, pets) are
/// left out of the draw. A group draws among its items `allowed` for the player
/// (Items::drawable), and a group with nothing to draw is left out of the choice.
pub fn roll(
    items: &Items,
    pool: u32,
    level: u32,
    world_level: u32,
    grantable: impl Fn(u32) -> bool,
    allowed: &dyn Fn(u32) -> bool,
) -> Vec<(u32, i64)> {
    let groups = items.pool_groups(pool, world_level);
    let Some((&first, rest)) = groups.split_first() else {
        return vec![];
    };
    let rest: Vec<u32> = rest
        .iter()
        .copied()
        .filter(|&g| {
            let all = items.group_items(g, level);
            all.iter().all(|i| grantable(i.item_id))
                && !items.drawable(g, level, allowed).is_empty()
        })
        .collect();
    let mut picked = vec![first];
    if !rest.is_empty() {
        picked.push(rest[rand::random_range(0..rest.len())]);
    }
    picked
        .into_iter()
        .filter_map(|g| pick(&items.drawable(g, level, allowed), world_level))
        .collect()
}

/// One item of a group: for a tiered group (one item at several counts) the tier of the
/// player's level, the one with the highest MinLevelLimit (the first of equals); else any one
/// of its items.
///
/// The fields' gold group (1000001) lists 10/20/30/40 for levels 1-10/11-15/16-20/21+, then
/// 50-90 for every level. Those are 40 raised by the world level's 25% steps, so applying the
/// world-level bonus to the player level's tier gives them (90 at world level 5).
fn pick(choices: &[RewardItem], world_level: u32) -> Option<(u32, i64)> {
    let tiered = choices.windows(2).all(|w| w[0].item_id == w[1].item_id);
    let it = if tiered {
        choices.iter().rev().max_by_key(|i| i.min_level)?
    } else {
        choices.get(rand::random_range(0..choices.len().max(1)))?
    };
    let mut n = rand::random_range(it.min..=it.max.max(it.min));
    // Map chests give 25% more gold per world level (StringWorldLevel: "Gold in chests on the
    // map increased by 25%" at world level 1 ... "125%" at 5).
    if it.item_id == GOLD {
        n = n * (4 + world_level) / 4;
    }
    (n > 0).then_some((it.item_id, i64::from(n)))
}
