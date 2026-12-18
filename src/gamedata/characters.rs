//! Characters (Character table) and what a newly obtained one starts with, how they grow, and
//! each outfit piece's slot, gender and owner (Fashion table FashionInfo).
//!
//! Growth: Character.GrowthLevelID names a Level row (LevelInfo: the EXP each level needs to
//! reach the next, and the gold each EXP costs, ExpToCoin), and Character.RuleID names a
//! LevelRule row (LevelRuleInfo: at each cap, TopLevel, what lifting it to TopMaxLevel costs).
//! Stars: Character.StarEffectID names a CharacterStar row (StarInfo: each star's Promotion
//! Certificates, ItemID x ItemNum, and NeedGoldCount gold). Skills: each skill's levels are in
//! Spell.json SpellInfo, and every level names a CostID in SpellLevelUpInfo (items and their
//! counts, paired). Leaving a level costs that level's CostID (1 x 1101 and 1250 gold from
//! level 1, CostID 10001).

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::{GOLD, rows};

/// Items and their counts, paid together.
pub type Cost = Vec<(u32, i64)>;

#[derive(Debug, Clone, Default)]
pub struct CharacterCfg {
    pub id: u32,
    /// The character's Promotion Certificate (what duplicates turn into).
    pub repeat_item: u32,
    /// SpellIDs then ExSpellIDs: the three skills, each starting at level 1.
    pub skills: Vec<u32>,
    /// ExSpellIDs: the ultimates among them (the rest are ordinary skills).
    pub ultimates: Vec<u32>,
    /// Default outfit: hat, hair, clothes, ornaments (any slot, by their fashion type).
    pub hat: Option<u32>,
    pub hair: Option<u32>,
    pub cloth: Option<u32>,
    pub orns: Vec<u32>,
    pub default_weapon: Option<u32>,
    /// NewSexType (ESexType: 1 male, 2 female).
    pub sex: i32,
    /// The first level cap (LevelRule: the first TopLevel).
    pub first_max_level: u32,
    /// Level -> the EXP to reach the next level, and the gold an EXP of it costs.
    pub levels: HashMap<u32, LevelExp>,
    /// The level caps, lowest first.
    pub breaks: Vec<Break>,
    /// Star -> what reaching it costs.
    pub stars: HashMap<u32, Cost>,
    /// Skill -> the cost of leaving each of its levels, level 1 first; as many as its levels.
    pub skill_costs: HashMap<u32, Vec<Cost>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelExp {
    pub need_exp: i64,
    pub coin_per_exp: f64,
}

/// Lifting the level cap `from` to `to`, for `cost`.
#[derive(Debug, Clone, PartialEq)]
pub struct Break {
    pub from: u32,
    pub to: u32,
    pub cost: Cost,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CharacterRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "RepeatItemID", default)]
    repeat_item_id: u32,
    #[serde(rename = "RuleID", default)]
    rule_id: u32,
    #[serde(rename = "GrowthLevelID", default)]
    growth_level_id: u32,
    #[serde(rename = "StarEffectID", default)]
    star_effect_id: u32,
    #[serde(rename = "SpellIDs", default)]
    spell_ids: Vec<u32>,
    #[serde(rename = "ExSpellIDs", default)]
    ex_spell_ids: Vec<u32>,
    #[serde(rename = "HatID")]
    hat_id: Option<u32>,
    #[serde(rename = "HairID")]
    hair_id: Option<u32>,
    #[serde(rename = "ClothID")]
    cloth_id: Option<u32>,
    #[serde(rename = "OrnID", default)]
    orn_id: Vec<u32>,
    #[serde(rename = "DefaultWeaponID")]
    default_weapon_id: Option<u32>,
    #[serde(rename = "NewSexType", default)]
    sex: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRuleRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    level_rule_info: Vec<LevelRuleStep>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRuleStep {
    #[serde(default)]
    top_level: u32,
    #[serde(default)]
    top_max_level: u32,
    #[serde(default)]
    rule_need_item: Vec<NeedItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NeedItem {
    #[serde(rename = "NeedItemID")]
    need_item_id: u32,
    #[serde(default)]
    need_item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    level_info: Vec<LevelInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelInfo {
    level: u32,
    #[serde(default)]
    need_exp: i64,
    #[serde(default)]
    exp_to_coin: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StarRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    star_info: Vec<StarStep>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StarStep {
    #[serde(default)]
    star: u32,
    #[serde(rename = "ItemID", default)]
    item_id: u32,
    #[serde(default)]
    item_num: i64,
    #[serde(default)]
    need_gold_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SpellRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    spell_configure_items: Vec<SpellLevel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SpellLevel {
    #[serde(default)]
    level: u32,
    #[serde(rename = "CostID", default)]
    cost_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SpellCostRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    spell_level_up_info_item: Vec<SpellCost>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SpellCost {
    #[serde(rename = "ItemID", default)]
    item_id: Vec<u32>,
    #[serde(default)]
    num: Vec<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct FashionRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_fashion_type: i32,
    #[serde(default)]
    new_sex_type: i32,
    #[serde(rename = "OnlyCharacterID", default)]
    only_character_id: u32,
}

/// An outfit piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fashion {
    /// EFashionType: the preset slot it goes in (0 hat, 1 hair, 2 clothes, 3 ornament, 4-12
    /// pendants).
    pub slot: i32,
    /// ESexType: 0 anyone, 1 male, 2 female.
    pub sex: i32,
    /// The one character it is made for (an exclusive piece).
    pub only: Option<u32>,
}

/// Character id -> its config.
pub fn load(dir: &Path) -> Result<HashMap<u32, CharacterCfg>> {
    let rules: HashMap<u32, Vec<Break>> = rows::<LevelRuleRow>(dir, "Character.json", "LevelRule")?
        .into_iter()
        .map(|r| {
            let breaks = r
                .level_rule_info
                .into_iter()
                .map(|s| Break {
                    from: s.top_level,
                    to: s.top_max_level,
                    cost: (s.rule_need_item.iter())
                        .map(|n| (n.need_item_id, n.need_item_count))
                        .collect(),
                })
                .collect();
            (r.id, breaks)
        })
        .collect();
    let curves: HashMap<u32, HashMap<u32, LevelExp>> =
        rows::<LevelRow>(dir, "Character.json", "Level")?
            .into_iter()
            .map(|r| {
                let levels = (r.level_info.iter())
                    .map(|l| {
                        let exp = LevelExp {
                            need_exp: l.need_exp,
                            coin_per_exp: l.exp_to_coin,
                        };
                        (l.level, exp)
                    })
                    .collect();
                (r.id, levels)
            })
            .collect();
    let stars: HashMap<u32, HashMap<u32, Cost>> =
        rows::<StarRow>(dir, "Character.json", "CharacterStar")?
            .into_iter()
            .map(|r| {
                let steps = (r.star_info.into_iter())
                    .map(|s| {
                        let cost = [(s.item_id, s.item_num), (GOLD, s.need_gold_count)]
                            .into_iter()
                            .filter(|&(item, n)| item != 0 && n > 0)
                            .collect();
                        (s.star, cost)
                    })
                    .collect();
                (r.id, steps)
            })
            .collect();
    let characters = rows::<CharacterRow>(dir, "Character.json", "Character")?;
    let skill_costs = skill_costs(dir, characters.iter().flat_map(|c| c.skills()))?;
    Ok(characters
        .into_iter()
        .map(|r| {
            let skills: Vec<u32> = r.skills().collect();
            let breaks = rules.get(&r.rule_id).cloned().unwrap_or_default();
            let skill_costs = (skills.iter())
                .filter_map(|id| Some((*id, skill_costs.get(id)?.clone())))
                .collect();
            let cfg = CharacterCfg {
                id: r.id,
                repeat_item: r.repeat_item_id,
                skills,
                ultimates: r.ex_spell_ids.clone(),
                hat: r.hat_id,
                hair: r.hair_id,
                cloth: r.cloth_id,
                orns: r.orn_id,
                default_weapon: r.default_weapon_id,
                sex: r.sex,
                first_max_level: breaks.first().map_or(20, |b| b.from),
                levels: curves.get(&r.growth_level_id).cloned().unwrap_or_default(),
                breaks,
                stars: stars.get(&r.star_effect_id).cloned().unwrap_or_default(),
                skill_costs,
            };
            (r.id, cfg)
        })
        .collect())
}

impl CharacterRow {
    /// SpellIDs then ExSpellIDs: the character's skills.
    fn skills(&self) -> impl Iterator<Item = u32> + '_ {
        self.spell_ids.iter().chain(&self.ex_spell_ids).copied()
    }
}

/// The level costs of the skills `wanted` (Spell.json holds every spell, monsters' too).
fn skill_costs(dir: &Path, wanted: impl Iterator<Item = u32>) -> Result<HashMap<u32, Vec<Cost>>> {
    let wanted: std::collections::HashSet<u32> = wanted.collect();
    let costs: HashMap<u32, Cost> = rows::<SpellCostRow>(dir, "Spell.json", "SpellLevelUpInfo")?
        .into_iter()
        .map(|r| {
            let items = (r.spell_level_up_info_item.iter())
                .flat_map(|c| c.item_id.iter().copied().zip(c.num.iter().copied()))
                .collect();
            (r.id, items)
        })
        .collect();
    Ok(rows::<SpellRow>(dir, "Spell.json", "SpellInfo")?
        .into_iter()
        .filter(|r| wanted.contains(&r.id))
        .map(|mut r| {
            r.spell_configure_items.sort_by_key(|l| l.level);
            let levels = (r.spell_configure_items.iter())
                .map(|l| costs.get(&l.cost_id).cloned().unwrap_or_default())
                .collect();
            (r.id, levels)
        })
        .collect())
}

/// Outfit item id -> the piece.
pub fn fashion(dir: &Path) -> Result<HashMap<u32, Fashion>> {
    Ok(rows::<FashionRow>(dir, "Fashion.json", "FashionInfo")?
        .into_iter()
        .map(|r| {
            let piece = Fashion {
                slot: r.new_fashion_type,
                sex: r.new_sex_type,
                only: (r.only_character_id != 0).then_some(r.only_character_id),
            };
            (r.id, piece)
        })
        .collect())
}
