//! Items, player levels, reward pools, the global settings and the items that unlock game
//! features (Item, Level, Reward, GlobalConfig and PlayerUnlock tables).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;
use crate::proto::pb;

#[derive(Debug, Clone, Copy)]
pub struct ItemCfg {
    pub id: u32,
    /// EBagItemTag
    pub tag: i32,
    /// Rarity: 3 = SR (purple), 4 = SSR (gold); the client's extraQuality.
    pub quality: u32,
    /// RelateID: what the item stands for, by kind (a vitality potion's amount, a gift's
    /// intimacy, a character's id...).
    pub relate: u32,
}

/// One item a reward pool gives: a count between min and max, for players within the levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RewardItem {
    pub item_id: u32,
    pub min: u32,
    pub max: u32,
    pub min_level: u32,
    pub max_level: u32,
}

#[derive(Debug, Default)]
pub struct Items {
    pub items: HashMap<u32, ItemCfg>,
    /// EXP needed to go from level n+1 to n+2 (index n); the last level is the cap.
    pub player_levels: Vec<u32>,
    /// Level.json PlayerLevel: the stamina (vitality) and energy caps at level n+1 (index n).
    pub level_caps: Vec<(i64, i64)>,
    /// RewardPool: pool id -> item pool ids (each drawn once: one of its items).
    pub reward_pools: HashMap<u32, Vec<u32>>,
    /// RewardItemPool: item pool id -> items.
    pub reward_items: HashMap<u32, Vec<RewardItem>>,
    /// WorldLevelPool: reward id -> (world level, RewardPool id).
    pub world_pools: HashMap<u32, Vec<(u32, u32)>>,
    /// GlobalConfig: key -> values.
    pub globals: HashMap<String, Vec<String>>,
    /// The items of every story gift pool (`story_gift`): the commemorative Footage.
    pub story_footage: HashSet<u32>,
    /// PlayerUnlock: a feature (EUnlockFunctionType) -> the item that opens it.
    pub unlocks: HashMap<i32, u32>,
}

/// A story's commemorative gift: Reward.json pool 20SS1NN, mailed when the story is done
/// ("Memories of Explorations"). SS is the chapter (the prologue shares chapter 1's series,
/// numbered first: 1000008 -> 2011108, 1000109 -> 2011118), and NN is the story's number in it.
/// For chapters 0-8 that is the story's Reward + 1000; chapter 9's Reward column repeats
/// chapter 8's, and story 1000907's gift is 2091107 (imprints 11430-11450). The game's banner
/// text says: "After completing the main story and obtaining special commemorative Footage, it
/// will automatically be added to the Gacha pool."
pub fn story_gift(story: u32) -> u32 {
    let (chapter, n) = (story / 100 % 100, story % 100);
    let (series, n) = match chapter {
        0 => (1, n),
        1 => (1, 9 + n),
        c => (c, n),
    };
    2_000_000 + series * 10_000 + 1_100 + n
}

fn is_story_gift(pool: u32) -> bool {
    (2_000_000..2_100_000).contains(&pool) && pool / 1000 % 10 == 1
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_bag_item_tag: i32,
    #[serde(default)]
    quality: u32,
    #[serde(rename = "RelateID", default)]
    relate_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    need_exp: u32,
    #[serde(default)]
    player_vitality: i64,
    #[serde(default)]
    player_energy: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    reward_pool_group: Vec<PoolRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolRef {
    #[serde(rename = "RewardPoolGroupID", default)]
    id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemPoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    reward_item_pool_group: Vec<ItemPoolEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemPoolEntry {
    #[serde(rename = "ItemID", default)]
    item_id: u32,
    #[serde(default)]
    item_min_count: u32,
    #[serde(default)]
    item_max_count: u32,
    #[serde(default)]
    min_level_limit: u32,
    #[serde(default = "max_level")]
    max_level_limit: u32,
}

fn max_level() -> u32 {
    u32::MAX
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WorldPoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    world_level_pool_group: Vec<WorldPoolEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct WorldPoolEntry {
    #[serde(default)]
    world_level: u32,
    #[serde(rename = "PoolID", default)]
    pool_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct UnlockRow {
    #[serde(rename = "ItemID")]
    item_id: u32,
    #[serde(default)]
    new_unlock_function_type: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GlobalRow {
    key: String,
    #[serde(default)]
    values: Vec<String>,
}

impl Items {
    pub fn load(dir: &Path) -> Result<Self> {
        let items = rows::<ItemRow>(dir, "Item.json", "Item")?
            .into_iter()
            .map(|r| {
                (
                    r.id,
                    ItemCfg {
                        id: r.id,
                        tag: r.new_bag_item_tag,
                        quality: r.quality,
                        relate: r.relate_id,
                    },
                )
            })
            .collect();
        let mut levels = rows::<LevelRow>(dir, "Level.json", "PlayerLevel")?;
        levels.sort_by_key(|l| l.id);
        let reward_pools: HashMap<u32, Vec<u32>> =
            rows::<PoolRow>(dir, "Reward.json", "RewardPool")?
                .into_iter()
                .map(|r| {
                    (
                        r.id,
                        r.reward_pool_group.into_iter().map(|g| g.id).collect(),
                    )
                })
                .collect();
        let reward_items: HashMap<u32, Vec<RewardItem>> =
            rows::<ItemPoolRow>(dir, "Reward.json", "RewardItemPool")?
                .into_iter()
                .map(|r| {
                    let items = r
                        .reward_item_pool_group
                        .into_iter()
                        .filter(|e| e.item_id != 0)
                        .map(|e| RewardItem {
                            item_id: e.item_id,
                            min: e.item_min_count,
                            max: e.item_max_count.max(e.item_min_count),
                            min_level: e.min_level_limit,
                            max_level: e.max_level_limit,
                        })
                        .collect();
                    (r.id, items)
                })
                .collect();
        let world_pools = rows::<WorldPoolRow>(dir, "Reward.json", "WorldLevelPool")?
            .into_iter()
            .map(|r| {
                let entries = r
                    .world_level_pool_group
                    .into_iter()
                    .filter(|e| e.pool_id != 0)
                    .map(|e| (e.world_level, e.pool_id))
                    .collect();
                (r.id, entries)
            })
            .collect();
        let globals = rows::<GlobalRow>(dir, "GlobalConfig.json", "Config")?
            .into_iter()
            .map(|r| (r.key, r.values))
            .collect();
        let story_footage: HashSet<u32> = reward_pools
            .iter()
            .filter(|(pool, _)| is_story_gift(**pool))
            .flat_map(|(_, groups)| groups)
            .flat_map(|g| reward_items.get(g).into_iter().flatten())
            .map(|i| i.item_id)
            .collect();
        let unlocks = rows::<UnlockRow>(dir, "PlayerUnlock.json", "PlayerUnlock")?
            .into_iter()
            .filter(|r| r.new_unlock_function_type != 0)
            .map(|r| (r.new_unlock_function_type, r.item_id))
            .collect();
        Ok(Self {
            items,
            level_caps: levels
                .iter()
                .map(|l| (l.player_vitality, l.player_energy))
                .collect(),
            player_levels: levels.into_iter().map(|l| l.need_exp).collect(),
            reward_pools,
            reward_items,
            world_pools,
            globals,
            story_footage,
            unlocks,
        })
    }

    /// The item that opens a feature, if the table has one.
    pub fn unlock_item(&self, function: pb::EUnlockFunctionType) -> Option<u32> {
        self.unlocks.get(&(function as i32)).copied()
    }

    /// The lowest item id with this bag tag (EBagItemTag): the plain first one of a kind.
    pub fn first_of_tag(&self, tag: i32) -> Option<u32> {
        self.items
            .values()
            .filter(|i| i.tag == tag)
            .map(|i| i.id)
            .min()
    }

    /// Every item with this bag tag (EBagItemTag), by id.
    pub fn of_tag(&self, tag: i32) -> Vec<&ItemCfg> {
        let mut items: Vec<&ItemCfg> = self.items.values().filter(|i| i.tag == tag).collect();
        items.sort_by_key(|i| i.id);
        items
    }

    /// The bag tag of an item (EBagItemTag), None for an unknown item.
    pub fn tag(&self, item_id: u32) -> Option<i32> {
        self.items.get(&item_id).map(|i| i.tag)
    }

    /// An item's config, None for an unknown item.
    pub fn item(&self, item_id: u32) -> Option<&ItemCfg> {
        self.items.get(&item_id)
    }

    /// The rarity of an item (3 = SR, 4 = SSR), 0 for an unknown item.
    pub fn quality(&self, item_id: u32) -> u32 {
        self.items.get(&item_id).map_or(0, |i| i.quality)
    }

    pub fn max_player_level(&self) -> u32 {
        self.player_levels.len() as u32
    }

    /// EXP needed at `level` to reach the next one (None at the cap or beyond).
    pub fn exp_to_next(&self, level: u32) -> Option<u32> {
        if level == 0 || level >= self.max_player_level() {
            return None;
        }
        self.player_levels.get(level as usize - 1).copied()
    }

    /// The stamina (vitality) and energy caps at a player level (PlayerVitality /
    /// PlayerEnergy: 120 / 600 at level 1 up to 150 / 800 at 50); past the last level, the last
    /// level's caps.
    pub fn level_caps(&self, level: u32) -> (i64, i64) {
        let i = level.saturating_sub(1) as usize;
        let caps = self.level_caps.get(i).or(self.level_caps.last());
        caps.copied().unwrap_or_default()
    }

    /// A GlobalConfig value as it is written, empty if absent.
    pub fn global_texts(&self, key: &str) -> &[String] {
        self.globals.get(key).map_or(&[], Vec::as_slice)
    }

    /// A GlobalConfig value as numbers.
    pub fn global_numbers(&self, key: &str) -> Option<Vec<i64>> {
        self.globals
            .get(key)?
            .iter()
            .map(|v| v.trim().parse().ok())
            .collect()
    }

    /// A GlobalConfig setting's (first) number, None if absent or malformed.
    pub fn global_number(&self, key: &str) -> Option<i64> {
        self.globals.get(key)?.first()?.trim().parse().ok()
    }

    /// A GlobalConfig setting's (first) number as a fraction ("0.01"), None if absent or
    /// malformed.
    pub fn global_fraction(&self, key: &str) -> Option<f64> {
        self.globals.get(key)?.first()?.trim().parse().ok()
    }

    /// A GlobalConfig price written "item:count" ("102:100"), None if absent or malformed.
    pub fn global_cost(&self, key: &str) -> Option<(u32, i64)> {
        let (id, n) = self.globals.get(key)?.first()?.split_once(':')?;
        Some((id.trim().parse().ok()?, n.trim().parse().ok()?))
    }

    /// A GlobalConfig price with what it buys, written "item:count:amount" ("102:50:1000"), None
    /// if absent or malformed.
    pub fn global_price(&self, key: &str) -> Option<((u32, i64), u32)> {
        let mut parts = self.globals.get(key)?.first()?.split(':').map(str::trim);
        let cost = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some((cost, parts.next()?.parse().ok()?))
    }

    /// The items a reward (RewardID) gives a player: the world-level pool picks the RewardPool
    /// for the player's world level (the entry with the highest WorldLevel not above it; an id
    /// that is no world-level pool is a RewardPool itself), then one draw of each of its item
    /// pool groups (`roll_group`; a group listed twice is drawn twice) among the items
    /// `allowed` for the player.
    pub fn roll_reward(
        &self,
        reward_id: u32,
        level: u32,
        world_level: u32,
        allowed: &dyn Fn(u32) -> bool,
    ) -> Vec<(u32, i64)> {
        self.pool_groups(reward_id, world_level)
            .iter()
            .flat_map(|g| self.roll_group(*g, level, allowed))
            .collect()
    }

    /// The item pool groups of a reward (RewardID) at a world level: the world-level pool's
    /// entry with the highest WorldLevel not above it, or its lowest one for a world level
    /// below them all (an id that is no world-level pool is a RewardPool itself).
    pub fn pool_groups(&self, reward_id: u32, world_level: u32) -> &[u32] {
        let pool = self
            .world_pools
            .get(&reward_id)
            .and_then(|entries| {
                entries
                    .iter()
                    .filter(|(wl, _)| *wl <= world_level)
                    .max_by_key(|(wl, _)| *wl)
                    .or_else(|| entries.iter().min_by_key(|(wl, _)| *wl))
                    .map(|(_, p)| *p)
            })
            .unwrap_or(reward_id);
        self.reward_pools.get(&pool).map_or(&[], Vec::as_slice)
    }

    /// Whether a reward id names a world-level pool or a RewardPool.
    pub fn has_reward(&self, reward_id: u32) -> bool {
        self.world_pools.contains_key(&reward_id) || self.reward_pools.contains_key(&reward_id)
    }

    /// The items of a reward item pool group a player at `level` may get.
    pub fn group_items(&self, group: u32, level: u32) -> Vec<RewardItem> {
        self.reward_items
            .get(&group)
            .into_iter()
            .flatten()
            .filter(|i| (i.min_level..=i.max_level).contains(&level))
            .copied()
            .collect()
    }

    /// The items a draw of a group picks among for a player at `level`: its items for the
    /// level, less those not `allowed` for the player. A group holding one item alone is no
    /// draw and keeps it (a hidden chest's own weapon, which opens its family).
    pub fn drawable(
        &self,
        group: u32,
        level: u32,
        allowed: &dyn Fn(u32) -> bool,
    ) -> Vec<RewardItem> {
        let mut fits = self.group_items(group, level);
        let one_item = fits.windows(2).all(|w| w[0].item_id == w[1].item_id);
        if !one_item {
            fits.retain(|i| allowed(i.item_id));
        }
        fits
    }

    /// One draw of a reward item pool group (RewardItemPool): one of its `drawable` items, each
    /// as likely, at a random count between min and max ("Randomly obtain one of the
    /// following"); none when nothing is drawable or the count drawn is 0.
    pub fn roll_group(
        &self,
        group: u32,
        level: u32,
        allowed: &dyn Fn(u32) -> bool,
    ) -> Option<(u32, i64)> {
        let fits = self.drawable(group, level, allowed);
        let i = fits.get(rand::random_range(0..fits.len().max(1)))?;
        let n = i64::from(rand::random_range(i.min..=i.max.max(i.min)));
        (n > 0).then_some((i.item_id, n))
    }

    /// Every item a reward (RewardID) may give, at any world level and player level.
    pub fn reward_item_ids(&self, reward_id: u32) -> HashSet<u32> {
        let pools: Vec<u32> = match self.world_pools.get(&reward_id) {
            Some(entries) => entries.iter().map(|(_, pool)| *pool).collect(),
            None => vec![reward_id],
        };
        (pools.iter())
            .flat_map(|p| self.reward_pools.get(p).into_iter().flatten())
            .flat_map(|g| self.reward_items.get(g).into_iter().flatten())
            .map(|i| i.item_id)
            .collect()
    }

    /// The items a RewardPool may give a player at `level`.
    pub fn pool_items(&self, pool_id: u32, level: u32) -> Vec<RewardItem> {
        self.reward_pools
            .get(&pool_id)
            .into_iter()
            .flatten()
            .flat_map(|g| self.reward_items.get(g).into_iter().flatten())
            .filter(|i| (i.min_level..=i.max_level).contains(&level))
            .copied()
            .collect()
    }
}
