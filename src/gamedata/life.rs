//! Life skills: cooking, fishing, making, handicraft, sewing and gathering (LifeType 1-6).
//!
//! Every skill has the same three tables under its own names (Cooking.json, Fishing.json,
//! Make.json, Handicraft.json, Spin.json for sewing, LifeGather.json):
//!   - levels: the proficiency a level up needs (UpgradeLevelByProficiency), what it costs
//!     (NeedItemID / Count; fishing's UpLevelNeedItemID / Count, its NeedItemID being a cast's
//!     cost), and the level's proficiency quests: an achievement condition, the proficiency
//!     each completion pays and how many completions pay (CompleteLimit);
//!   - recipes (what can be made, caught or gathered): the level it needs, its cost, its
//!     ingredients, its chance, what it gives, and its handbook rewards (a condition and a
//!     RewardPool each);
//!   - skills (Spell): per skill level the life level it needs, the study time, its cost and
//!     its effect (NewLifeSpellEffectType, parameters).
//!
//! What a skill level gives once learned (a permanent stat item: ATK +5, DEF +5, Max HP +10) is
//! in no table, only in the level's text. LifeSkillRewards.json (read from those texts) holds it
//! by spell table, since cooking and fishing number their skills alike.
//!
//! The column names differ per skill (CookLevel / MakeLevel ..., CookFoodItems / MakeItems ...);
//! the rows below read them all.
//!
//! The conditions are Achieve rows: a kind (NewAchieveCondition), a parameter (an item, a
//! tool...) and a target count. Kinds, from their names (StringAchieve): cooking 20 cook X,
//! 21 cook with tool X, 22 cooked, 23 cooking failed, 24 learned a skill, 75 tasted; fishing 26
//! caught, 27 failed, 28 caught fish X, 29 learned a skill, 30 fished at day type X, 31 caught
//! size X; handicraft 46 made, 49 processed a material, 52 learned, 55 made X; making 47 made,
//! 53 learned, 56 made X; sewing 48 made, 51 processed, 54 learned, 57 made X; gathering 67-72
//! gathered item X (by gather type).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::rows;
use super::shop::parse_time;
use crate::proto::pb::LifeType;

/// An achievement condition: its kind, parameter and target count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Condition {
    pub kind: u32,
    pub param: Option<u32>,
    pub count: u32,
}

/// A level's proficiency quest: each completion of `condition` pays `proficiency`, `limit`
/// completions at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quest {
    pub condition: u32,
    pub proficiency: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    pub level: u32,
    /// The proficiency the next level needs.
    pub need: u32,
    /// What the level up costs (none on the last level).
    pub cost: Option<(u32, i64)>,
    pub quests: Vec<Quest>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub id: u32,
    pub level: u32,
    /// Seconds the making takes (the client waits; the server answers at once).
    pub seconds: u32,
    pub cost: Option<(u32, i64)>,
    pub ingredients: Vec<(u32, i64)>,
    pub chance: f64,
    /// The item it gives.
    pub result: u32,
    /// Handbook rewards: (condition, RewardPool).
    pub handbook: Vec<(u32, u32)>,
    /// It processes a material (New..Type 1) instead of making a thing: other skills count for it.
    pub processing: bool,
    /// Cooking: the tool it is cooked with (NewCookToolType; condition kind 21's parameter).
    pub tool: Option<u32>,
    /// The item that opens it once the player gets it (NeedFormulaItemID, else
    /// NeedShowbookItemID): the fish of a dish, the decoration or outfit part a copy is made of.
    pub needs: Option<u32>,
    /// When it can be made (unix seconds; event recipes).
    pub opens: Option<i64>,
    pub closes: Option<i64>,
}

impl Recipe {
    /// Whether it can be made at `now` (unix seconds).
    pub fn open_at(&self, now: i64) -> bool {
        self.opens.is_none_or(|o| now >= o) && self.closes.is_none_or(|c| now <= c)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SkillLevel {
    pub level: u32,
    /// The life level it needs.
    pub need_level: u32,
    pub study_s: i64,
    pub cost: Option<(u32, i64)>,
    /// The other items it costs (CookNeedItem / MakeNeedItem / ...: from level 2).
    pub items: Vec<(u32, i64)>,
    pub effect: u32,
    pub params: [f64; 2],
    /// What learning it gives (LifeSkillRewards.json).
    pub gives: Vec<(u32, i64)>,
}

/// One life skill's tables.
#[derive(Debug, Clone, Default)]
pub struct Skill {
    pub levels: Vec<Level>,
    pub recipes: HashMap<u32, Recipe>,
    /// Skill id -> its levels, from 1.
    pub skills: HashMap<u32, Vec<SkillLevel>>,
}

impl Skill {
    pub fn level(&self, level: u32) -> Option<&Level> {
        self.levels.iter().find(|l| l.level == level)
    }

    pub fn max_level(&self) -> u32 {
        self.levels.iter().map(|l| l.level).max().unwrap_or(1)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Life {
    pub skills: HashMap<i32, Skill>,
    /// The conditions the skills name, by id.
    pub conditions: HashMap<u32, Condition>,
}

impl Life {
    pub fn skill(&self, t: LifeType) -> Option<&Skill> {
        self.skills.get(&(t as i32))
    }

    /// `tz`: the server time zone (seconds east of UTC), which the tables' dates are in.
    pub fn load(dir: &Path, tz: i64) -> Result<Self> {
        let path = dir.join("LifeSkillRewards.json");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("{} (game data in data/cfg, see README)", path.display()))?;
        let mut rewards: RewardsFile =
            serde_json::from_str(&text).context("LifeSkillRewards.json")?;
        let mut skills = HashMap::new();
        for s in SKILLS {
            let mut gives = rewards.skills.remove(s.spells).unwrap_or_default();
            let levels = rows::<LevelRow>(dir, s.file, s.levels)?
                .into_iter()
                .map(LevelRow::level)
                .collect();
            let recipes = rows::<RecipeRow>(dir, s.file, s.recipes)?
                .into_iter()
                .map(|r| (r.id, r.recipe(tz)))
                .collect();
            let skill_rows = rows::<SpellRow>(dir, s.file, s.spells)?
                .into_iter()
                .map(|r| {
                    let mut given = gives.remove(&r.id).unwrap_or_default();
                    let levels = r
                        .items
                        .into_iter()
                        .map(|l| {
                            let g = given.remove(&l.level).unwrap_or_default();
                            l.level(g)
                        })
                        .collect();
                    (r.id, levels)
                })
                .collect();
            skills.insert(
                s.life as i32,
                Skill {
                    levels,
                    recipes,
                    skills: skill_rows,
                },
            );
        }
        let wanted: std::collections::HashSet<u32> = skills
            .values()
            .flat_map(|s: &Skill| {
                let quests = s
                    .levels
                    .iter()
                    .flat_map(|l| l.quests.iter().map(|q| q.condition));
                let book = s
                    .recipes
                    .values()
                    .flat_map(|r| r.handbook.iter().map(|h| h.0));
                quests.chain(book).collect::<Vec<_>>()
            })
            .collect();
        let conditions = rows::<AchieveRow>(dir, "Achieve.json", "Achieve")?
            .into_iter()
            .filter(|r| wanted.contains(&r.id))
            .map(|r| {
                let c = Condition {
                    kind: r.new_achieve_condition,
                    param: r.param.first().copied(),
                    count: r.count_param.max(1),
                };
                (r.id, c)
            })
            .collect();
        Ok(Self { skills, conditions })
    }
}

/// Where a skill's three tables are.
struct Tables {
    life: LifeType,
    file: &'static str,
    levels: &'static str,
    recipes: &'static str,
    spells: &'static str,
}

const SKILLS: [Tables; 6] = [
    Tables {
        life: LifeType::Cooking,
        file: "Cooking.json",
        levels: "CookLevel",
        recipes: "CookFood",
        spells: "CookSpell",
    },
    Tables {
        life: LifeType::Fishing,
        file: "Fishing.json",
        levels: "FishingLevel",
        recipes: "FishingInfo",
        spells: "FishingSpell",
    },
    Tables {
        life: LifeType::Making,
        file: "Make.json",
        levels: "MakeLevel",
        recipes: "MakeItem",
        spells: "MakeSpell",
    },
    Tables {
        life: LifeType::Handicraft,
        file: "Handicraft.json",
        levels: "HandicraftLevel",
        recipes: "HandicraftItem",
        spells: "HandicraftSpell",
    },
    Tables {
        life: LifeType::Sewing,
        file: "Spin.json",
        levels: "SpinLevel",
        recipes: "SpinItem",
        spells: "SpinSpell",
    },
    Tables {
        life: LifeType::Gathering,
        file: "LifeGather.json",
        levels: "LifeGather",
        recipes: "LifeGatherItem",
        spells: "LifeGatherSpell",
    },
];

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    upgrade_level_by_proficiency: u32,
    #[serde(rename = "NeedItemID")]
    need_item_id: Option<u32>,
    #[serde(default)]
    need_item_count: i64,
    #[serde(rename = "UpLevelNeedItemID")]
    up_level_need_item_id: Option<u32>,
    #[serde(default)]
    up_level_need_item_count: i64,
    #[serde(
        default,
        alias = "CookLevelQuest",
        alias = "FishingLevelQuest",
        alias = "MakeLevelAchieve",
        alias = "HandicraftLevelAchieve",
        alias = "SpinLevelAchieve"
    )]
    quests: Vec<QuestRow>,
}

impl LevelRow {
    fn level(self) -> Level {
        // Fishing's NeedItemID is a cast's cost; its level up costs UpLevelNeedItemID.
        let cost = match self.up_level_need_item_id {
            Some(item) => Some((item, self.up_level_need_item_count)),
            None => self.need_item_id.map(|item| (item, self.need_item_count)),
        };
        Level {
            level: self.id,
            need: self.upgrade_level_by_proficiency,
            cost: cost.filter(|(_, n)| *n > 0),
            quests: self.quests.into_iter().map(QuestRow::quest).collect(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct QuestRow {
    #[serde(rename = "AchieveConditionID")]
    achieve_condition_id: u32,
    #[serde(default)]
    proficiency: u32,
    #[serde(default)]
    complete_limit: u32,
}

impl QuestRow {
    fn quest(self) -> Quest {
        Quest {
            condition: self.achieve_condition_id,
            proficiency: self.proficiency,
            limit: self.complete_limit.max(1),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RecipeRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(
        default,
        alias = "CookLevel",
        alias = "NeedLevel",
        alias = "MakeLevel",
        alias = "HandicraftLevel",
        alias = "SpinLevel",
        alias = "GatherLevel"
    )]
    level: u32,
    #[serde(default)]
    need_time: u32,
    #[serde(rename = "NeedItemID")]
    need_item_id: Option<u32>,
    #[serde(default)]
    need_item_count: i64,
    #[serde(
        default,
        alias = "CookFoodItems",
        alias = "MakeItems",
        alias = "HandicraftItems",
        alias = "SpinItems"
    )]
    ingredients: Vec<IngredientRow>,
    #[serde(default = "always")]
    successful_probability: f64,
    /// Crafted things' GetItemID; caught and gathered ones' ItemID.
    #[serde(rename = "GetItemID", alias = "ItemID", default)]
    get_item_id: u32,
    #[serde(
        default,
        alias = "NewCookFoodType",
        alias = "NewHandicraftType",
        alias = "NewSpinType"
    )]
    kind: u32,
    #[serde(rename = "NewCookToolType")]
    new_cook_tool_type: Option<u32>,
    #[serde(rename = "NeedFormulaItemID")]
    need_formula_item_id: Option<u32>,
    #[serde(rename = "NeedShowbookItemID")]
    need_showbook_item_id: Option<u32>,
    opening_time: Option<String>,
    closing_time: Option<String>,
    #[serde(
        default,
        alias = "CookFoodQuestRewards",
        alias = "FishAchieveRewards",
        alias = "MakeAchieveRewards",
        alias = "HandicraftAchieveRewards",
        alias = "SpinAchieveRewards",
        alias = "LifeGatherAchieveRewards"
    )]
    handbook: Vec<HandbookRow>,
}

/// The recipe type of the processed materials (ECookFoodType CookingMaterial, ESpinType Process,
/// EHandicraftType Progress).
const PROCESSING: u32 = 1;

fn always() -> f64 {
    1.0
}

impl RecipeRow {
    fn recipe(self, tz: i64) -> Recipe {
        let when = |s: &Option<String>| s.as_deref().and_then(|s| parse_time(s, tz));
        Recipe {
            id: self.id,
            level: self.level.max(1),
            seconds: self.need_time,
            cost: self
                .need_item_id
                .map(|item| (item, self.need_item_count))
                .filter(|(_, n)| *n > 0),
            ingredients: self
                .ingredients
                .into_iter()
                .map(|i| (i.item_id, i.item_count))
                .collect(),
            chance: self.successful_probability,
            result: if self.get_item_id == 0 {
                self.id
            } else {
                self.get_item_id
            },
            handbook: self
                .handbook
                .into_iter()
                .map(|h| (h.achieve_condition_id, h.reward_id))
                .collect(),
            processing: self.kind == PROCESSING,
            tool: self.new_cook_tool_type,
            needs: self.need_formula_item_id.or(self.need_showbook_item_id),
            opens: when(&self.opening_time),
            closes: when(&self.closing_time),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct IngredientRow {
    #[serde(rename = "ItemID", alias = "FoodItemID")]
    item_id: u32,
    #[serde(alias = "FoodItemCount", default)]
    item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct HandbookRow {
    #[serde(rename = "AchieveConditionID")]
    achieve_condition_id: u32,
    #[serde(rename = "RewardID", default)]
    reward_id: u32,
}

/// A skill's levels -> what each gives.
type LevelGives = HashMap<u32, Vec<(u32, i64)>>;

/// LifeSkillRewards.json: spell table -> skill -> level -> items.
#[derive(Deserialize)]
struct RewardsFile {
    skills: HashMap<String, HashMap<u32, LevelGives>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SpellRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(
        default,
        alias = "CookSpellItems",
        alias = "FishingSpellItems",
        alias = "MakeSpellItems",
        alias = "HandicraftSpellItems",
        alias = "SpinSpellItems",
        alias = "LifeGatherSpellItems"
    )]
    items: Vec<SpellItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SpellItem {
    #[serde(default)]
    level: u32,
    #[serde(
        default,
        alias = "NeedCookLevel",
        alias = "NeedFishLevel",
        alias = "NeedMakeLevel",
        alias = "NeedHandicraftLevel",
        alias = "NeedSpinLevel",
        alias = "NeedGatherLevel"
    )]
    need_level: u32,
    #[serde(default)]
    need_time: i64,
    #[serde(rename = "NeedCurrencyID")]
    need_currency_id: Option<u32>,
    #[serde(default)]
    need_currency_count: i64,
    #[serde(
        default,
        alias = "CookNeedItem",
        alias = "FishingNeedItem",
        alias = "MakeNeedItem",
        alias = "HandicraftNeedItem",
        alias = "SpinNeedItem"
    )]
    need_items: Vec<NeedItemRow>,
    #[serde(default)]
    new_life_spell_effect_type: u32,
    #[serde(alias = "Param1", default)]
    spell_param1: f64,
    #[serde(alias = "Param2", default)]
    spell_param2: f64,
}

impl SpellItem {
    fn level(self, gives: Vec<(u32, i64)>) -> SkillLevel {
        SkillLevel {
            level: self.level,
            need_level: self.need_level.max(1),
            study_s: self.need_time,
            cost: self
                .need_currency_id
                .map(|item| (item, self.need_currency_count))
                .filter(|(_, n)| *n > 0),
            items: self
                .need_items
                .into_iter()
                .map(|i| (i.need_item_id, i.need_item_count))
                .collect(),
            effect: self.new_life_spell_effect_type,
            params: [self.spell_param1, self.spell_param2],
            gives,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NeedItemRow {
    #[serde(rename = "NeedItemID")]
    need_item_id: u32,
    #[serde(default)]
    need_item_count: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AchieveRow {
    #[serde(rename = "ID", default)]
    id: u32,
    #[serde(default)]
    param: Vec<u32>,
    #[serde(default)]
    count_param: u32,
    #[serde(default)]
    new_achieve_condition: u32,
}
