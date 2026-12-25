//! Character achievements and medallions (game::character_achievements), per character
//! (Character.json):
//!   Character         CharacterAchieveID / AchieveRewardID: its rows below; ShopID: the shop
//!                     whose one grid sells the paid rewards' unlock (500 Rhombites)
//!   CharacterAchieve  its achievements (eight): AchieveID, and the medallion its claim gives
//!                     (ItemID x ItemCount: the character's CharacterBadge item, 51101 for 101001)
//!   CharacterAchieveReward  its rewards by Num (1-16): the medallions held that open it
//!                     (UnlockItemID x UnlockItemCount) and its item; NewRewardPriceType 1: of
//!                     the paid set (Num 9-16), open once bought

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::quests::{Condition, load_conditions};
use super::rows;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CharacterRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ShopID", default)]
    shop_id: u32,
    #[serde(rename = "CharacterAchieveID", default)]
    achieve_id: u32,
    #[serde(rename = "AchieveRewardID", default)]
    reward_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    achieve_info: Vec<AchieveItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveItem {
    #[serde(rename = "AchieveID")]
    achieve_id: u32,
    #[serde(rename = "ItemID")]
    item_id: u32,
    item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    achieve_reward_info: Vec<RewardItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardItem {
    num: u32,
    #[serde(rename = "UnlockItemID")]
    unlock_item_id: u32,
    unlock_item_count: i64,
    #[serde(rename = "RewardItemID", default)]
    reward_item_id: u32,
    reward_item_count: i64,
    #[serde(default)]
    new_reward_price_type: u32,
}

#[derive(Debug, Clone)]
pub struct Reward {
    /// The medallions (item, count) that open it.
    pub needs: (u32, i64),
    /// None: the table names no item (some paid rewards of 102003, 103001, 202003...).
    pub item: Option<(u32, i64)>,
    /// Of the paid set: open once the set is bought.
    pub paid: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Track {
    /// Achievement -> the medallion its claim gives (item, count), in the table's order.
    pub achieves: Vec<(u32, (u32, i64))>,
    /// Num -> the reward.
    pub rewards: BTreeMap<u32, Reward>,
    /// The shop selling the paid set's unlock.
    pub shop: u32,
}

impl Track {
    pub fn medallion_of(&self, achieve: u32) -> Option<(u32, i64)> {
        self.achieves
            .iter()
            .find(|(a, _)| *a == achieve)
            .map(|(_, m)| *m)
    }
}

#[derive(Debug, Default)]
pub struct CharacterAchievements {
    /// Character -> its achievements and rewards.
    pub tracks: HashMap<u32, Track>,
    /// The achievements' conditions.
    pub conditions: HashMap<u32, Condition>,
}

impl CharacterAchievements {
    /// The character whose paid set this shop sells.
    pub fn sold_by(&self, shop: u32) -> Option<u32> {
        (self.tracks.iter())
            .find(|(_, t)| t.shop == shop)
            .map(|(&id, _)| id)
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let achieves: HashMap<u32, Vec<AchieveItem>> =
            rows::<AchieveRow>(dir, "Character.json", "CharacterAchieve")?
                .into_iter()
                .map(|r| (r.id, r.achieve_info))
                .collect();
        let rewards: HashMap<u32, Vec<RewardItem>> =
            rows::<RewardRow>(dir, "Character.json", "CharacterAchieveReward")?
                .into_iter()
                .map(|r| (r.id, r.achieve_reward_info))
                .collect();
        let mut tracks = HashMap::new();
        for c in rows::<CharacterRow>(dir, "Character.json", "Character")? {
            let Some(a) = achieves.get(&c.achieve_id) else {
                continue;
            };
            let track = Track {
                achieves: (a.iter())
                    .map(|i| (i.achieve_id, (i.item_id, i.item_count)))
                    .collect(),
                rewards: (rewards.get(&c.reward_id).into_iter().flatten())
                    .map(|r| {
                        let reward = Reward {
                            needs: (r.unlock_item_id, r.unlock_item_count),
                            item: (r.reward_item_id != 0)
                                .then_some((r.reward_item_id, r.reward_item_count)),
                            paid: r.new_reward_price_type == 1,
                        };
                        (r.num, reward)
                    })
                    .collect(),
                shop: c.shop_id,
            };
            tracks.insert(c.id, track);
        }
        let used: HashSet<u32> = (tracks.values())
            .flat_map(|t| t.achieves.iter().map(|(a, _)| *a))
            .collect();
        let conditions = load_conditions(dir, &used)?;
        Ok(Self { tracks, conditions })
    }
}
