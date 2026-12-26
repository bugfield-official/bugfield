//! Recruitment banners (Gacha table: Info, Pool, RewardPool).
//!
//! The client's tables say which banners exist, when each is open, what a pull costs and which
//! item pools a banner draws from; they hold no weights. The draw rules (rates, pity) are the
//! game's published banner text (StringGacha), applied in game::gacha.
//!
//! GlobalConfig adds what a duplicate pays (Gacha_Character_Quality{q}_Reward, its
//! FullStarQuality one for a Salvager at 5 stars, Gacha_Poster_Quality{q}_Reward: "item:count")
//! and the luck an SSR Salvager spreads (Player_GachaRate_Up: buff, radius in metres, seconds;
//! the buff's Buff row: ScriptParams [0.5], "Slightly increases recruitment probability", read
//! as percentage points added to the SSR Salvager rate: 1% -> 1.5%).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::items::Items;
use super::rows;
use super::shop::parse_time;

/// The highest item quality (SSR).
const MAX_QUALITY: u32 = 4;
const CM: i64 = 100;

/// NewUIGachaType: what kind of recruitment a banner is.
pub const BEGINNER: i32 = 1;
pub const REGULAR: i32 = 2;
pub const LIMITED: i32 = 3;
pub const ROTA: i32 = 5;

#[derive(Debug, Clone)]
pub struct Banner {
    pub id: u32,
    /// NewUIGachaType (BEGINNER, REGULAR, LIMITED, ROTA).
    pub kind: i32,
    /// Open from / until (unix seconds); None = always.
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// The ticket a pull costs: 1 for a single pull, `ten_cost` for 10.
    pub cost_item: u32,
    pub ten_cost: i64,
    /// Pulls after which the banner closes (MaxTimes: the Beginners' 50).
    pub max_times: Option<u32>,
    /// The reward pools it draws from.
    pub pools: Vec<u32>,
    /// BigGuaranteePoolID: where the hard pity draws (a limited banner's featured Salvager).
    pub guarantee_pool: Option<u32>,
    pub full_pick: Option<FullPick>,
}

/// A Salvager to choose, once, for the pulls on a banner (OptionalNum, OptionalPoolID).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullPick {
    /// The pulls it takes.
    pub pulls: u32,
    /// The reward pool with the choices.
    pub pool: u32,
}

impl Banner {
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|t| now >= t) && self.closes.is_none_or(|t| now <= t)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PoolItem {
    pub item_id: u32,
    pub opens: Option<i64>,
    pub closes: Option<i64>,
    /// IsOptional: offered for the wish on Rota Featured, while it is open.
    pub optional: bool,
}

impl PoolItem {
    /// Whether it can be wished for at `now`.
    pub fn offered_at(&self, now: i64) -> bool {
        self.optional && self.opens.is_none_or(|t| now >= t) && self.closes.is_none_or(|t| now <= t)
    }
}

/// The Pool row no banner names (Method1ID): the tutorial pull's, one reward pool holding one
/// Salvager (102001, Shiika).
const TUTORIAL_METHOD: u32 = 1;

/// The tutorial's pull.
///
/// GlobalConfig Gacha_QuestUnlock [quest, banner] opens the banner with the quest (100013,
/// Regular Recruitment 2000), and the quest before it pays the one ticket it takes (reward
/// 650). The client sends an ordinary pull (UIGachaSystem::OnOneButtonClick), so the server
/// decides the result: Shiika, the tutorial pool's only item.
#[derive(Debug, Clone)]
pub struct TutorialPull {
    pub quest: u32,
    pub banner: u32,
    pub pools: Vec<u32>,
}

#[derive(Debug, Default)]
pub struct Gacha {
    /// In table order.
    pub banners: Vec<Banner>,
    /// Reward pool id -> its items.
    pub reward_pools: HashMap<u32, Vec<PoolItem>>,
    pub tutorial: Option<TutorialPull>,
    /// What a duplicate pays, by kind and quality.
    duplicates: HashMap<(Duplicate, u32), (u32, i64)>,
    /// What a Promotion Certificate is worth past the last star, by the Salvager's quality.
    certificates: HashMap<u32, (u32, i64)>,
    /// The buff an SSR Salvager gives the players near its puller.
    pub luck: Option<Luck>,
    /// Gacha_OptionalUp_Param: the percent a wish on Rota Featured starts with, and what each
    /// ten without it adds.
    pub wish: (u32, u32),
}

/// A pulled item the player had already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Duplicate {
    /// A Salvager below 5 stars.
    Character,
    /// A Salvager at 5 stars.
    FullStarCharacter,
    /// Footage
    Poster,
}

impl Duplicate {
    fn key(self) -> &'static str {
        match self {
            Duplicate::Character => "Gacha_Character_Quality",
            Duplicate::FullStarCharacter => "Gacha_Character_FullStarQuality",
            Duplicate::Poster => "Gacha_Poster_Quality",
        }
    }
}

/// Player_GachaRate_Up: the buff the players near an SSR Salvager's puller get.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Luck {
    pub buff: u32,
    /// How near, in cm (positions are cm).
    pub reach: i64,
    pub seconds: i64,
    /// Added to the SSR Salvager rate while it lasts (a fraction: 0.005 = 0.5 points).
    pub ssr_bonus: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BuffRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    script_params: Vec<f64>,
}

impl Gacha {
    /// What a duplicate of this kind and quality pays (item, count).
    pub fn duplicate_pay(&self, kind: Duplicate, quality: u32) -> Option<(u32, i64)> {
        self.duplicates.get(&(kind, quality)).copied()
    }

    /// What a Promotion Certificate of a Salvager of this quality is worth past the last star
    /// (item, count).
    pub fn certificate_pay(&self, quality: u32) -> Option<(u32, i64)> {
        self.certificates.get(&quality).copied()
    }

    pub fn banner(&self, id: u32) -> Option<&Banner> {
        self.banners.iter().find(|b| b.id == id)
    }

    /// A reward pool's items, whenever they are open.
    pub fn pool(&self, pool: u32) -> &[PoolItem] {
        self.reward_pools.get(&pool).map_or(&[], Vec::as_slice)
    }

    /// A reward pool's items that are in the pool at `now`.
    pub fn pool_items(&self, pool: u32, now: i64) -> Vec<u32> {
        self.reward_pools
            .get(&pool)
            .into_iter()
            .flatten()
            .filter(|i| i.opens.is_none_or(|t| now >= t) && i.closes.is_none_or(|t| now <= t))
            .map(|i| i.item_id)
            .collect()
    }

    pub fn load(dir: &Path, tz: i64, items: &Items) -> Result<Self> {
        let when = |s: &Option<String>| s.as_deref().and_then(|s| parse_time(s, tz));
        let pools: HashMap<u32, Vec<u32>> = rows::<PoolRow>(dir, "Gacha.json", "Pool")?
            .into_iter()
            .map(|r| {
                (
                    r.id,
                    r.items.into_iter().map(|i| i.free_gacha_pool_id).collect(),
                )
            })
            .collect();
        let reward_pools = rows::<RewardPoolRow>(dir, "Gacha.json", "RewardPool")?
            .into_iter()
            .map(|r| {
                let items = r
                    .items
                    .into_iter()
                    .filter(|i| i.item_id != 0)
                    .map(|i| PoolItem {
                        item_id: i.item_id,
                        opens: when(&i.opening_time),
                        closes: when(&i.closing_time),
                        optional: i.is_optional,
                    })
                    .collect();
                (r.id, items)
            })
            .collect();
        let banners = rows::<InfoRow>(dir, "Gacha.json", "Info")?
            .into_iter()
            .map(|r| Banner {
                id: r.id,
                kind: r.new_ui_gacha_type,
                opens: when(&r.opening_time),
                closes: when(&r.closing_time),
                cost_item: r.consume_item2_id,
                ten_cost: r.consume_item2_num,
                max_times: r.max_times.filter(|m| *m > 0),
                pools: pools.get(&r.method1_id).cloned().unwrap_or_default(),
                guarantee_pool: r.big_guarantee_pool_id,
                full_pick: (r.optional_num.zip(r.optional_pool_id))
                    .map(|(pulls, pool)| FullPick { pulls, pool }),
            })
            .collect();
        let tutorial = match items.global_numbers("Gacha_QuestUnlock").as_deref() {
            Some(&[quest, banner]) => Some(TutorialPull {
                quest: u32::try_from(quest)?,
                banner: u32::try_from(banner)?,
                pools: pools.get(&TUTORIAL_METHOD).cloned().unwrap_or_default(),
            }),
            _ => None,
        };
        let kinds = [
            Duplicate::Character,
            Duplicate::FullStarCharacter,
            Duplicate::Poster,
        ];
        let duplicates = (kinds.into_iter())
            .flat_map(|k| (0..=MAX_QUALITY).map(move |q| (k, q)))
            .filter_map(|(k, q)| {
                let pay = items.global_cost(&format!("{}{q}_Reward", k.key()))?;
                Some(((k, q), pay))
            })
            .collect();
        let certificates = (0..=MAX_QUALITY)
            .filter_map(|q| {
                let pay = items.global_cost(&format!("Character_FullStarQuality{q}_Exchange"))?;
                Some((q, pay))
            })
            .collect();
        let luck = match items.global_numbers("Player_GachaRate_Up").as_deref() {
            Some(&[buff, metres, seconds, ..]) => {
                let buff = u32::try_from(buff)?;
                let points = (rows::<BuffRow>(dir, "Buff.json", "Buff")?.into_iter())
                    .find(|r| r.id == buff)
                    .and_then(|r| r.script_params.first().copied())
                    .unwrap_or(0.0);
                Some(Luck {
                    buff,
                    reach: metres * CM,
                    seconds,
                    ssr_bonus: points / 100.0,
                })
            }
            _ => None,
        };
        let wish = match items.global_numbers("Gacha_OptionalUp_Param").as_deref() {
            Some(&[first, step]) => (u32::try_from(first)?, u32::try_from(step)?),
            other => anyhow::bail!("GlobalConfig Gacha_OptionalUp_Param {other:?}"),
        };
        Ok(Self {
            wish,
            banners,
            reward_pools,
            tutorial,
            duplicates,
            certificates,
            luck,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct InfoRow {
    #[serde(rename = "ID")]
    id: u32,
    opening_time: Option<String>,
    closing_time: Option<String>,
    #[serde(rename = "Method1ID", default)]
    method1_id: u32,
    #[serde(rename = "ConsumeItem2ID", default)]
    consume_item2_id: u32,
    #[serde(rename = "ConsumeItem2Num", default)]
    consume_item2_num: i64,
    max_times: Option<u32>,
    #[serde(rename = "BigGuaranteePoolID")]
    big_guarantee_pool_id: Option<u32>,
    optional_num: Option<u32>,
    #[serde(rename = "OptionalPoolID")]
    optional_pool_id: Option<u32>,
    #[serde(rename = "NewUIGachaType", default)]
    new_ui_gacha_type: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    items: Vec<PoolRef>,
}

#[derive(Deserialize)]
struct PoolRef {
    #[serde(rename = "FreeGachaPoolID", default)]
    free_gacha_pool_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardPoolRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    items: Vec<RewardRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardRef {
    #[serde(rename = "ItemID", default)]
    item_id: u32,
    opening_time: Option<String>,
    closing_time: Option<String>,
    #[serde(default)]
    is_optional: bool,
}
