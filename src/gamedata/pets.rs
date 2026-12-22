//! Pets (Pet.json, Monster.json PetID, Weather.json): which monsters can be caught, what a
//! caught one is, the towers that catch them, and what releasing one gives.
//!
//! A pet helps the player it follows by its nature (Nature): one trait is better by
//! SkilledBuffValue, another worse by LackBuffValue (in 1/10000). Its grade (Completeness) makes
//! the better one up to twice as strong (1 + PositiveEffect) and the worse one up to twice as
//! bad (2 - ReverseEffect).
//!
//! The season is the day of the week on the server's clock: Weather.json has a row for each,
//! 1 = Monday (spring on the first two, summer, summer, autumn, winter on the last two).

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use super::{rows, weekday};
use crate::proto::pb::{ESeasonType as Season, PetAttribute, PetIntegrityData};

/// The six stats a pet can have.
pub const STATS: [PetAttribute; 6] = [
    PetAttribute::Hp,
    PetAttribute::Pow,
    PetAttribute::Str,
    PetAttribute::Int,
    PetAttribute::Dex,
    PetAttribute::Luc,
];

/// How far the values of one grade's stats reach.
const GRADE_VALUES: u32 = 8;

/// The tables' shares are in parts of this.
const WHOLE: f32 = 10_000.0;

/// An Ashen Creatures Tower, by what its text promises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tower {
    Basic,
    /// Better in its season.
    Seasonal(Season),
    Standard,
    /// Catches every time.
    Quantum,
}

/// The tower an item is.
pub fn tower(item_id: u32) -> Option<Tower> {
    Some(match item_id {
        200_100_001 => Tower::Basic,
        200_100_002 => Tower::Seasonal(Season::Spring),
        200_100_003 => Tower::Seasonal(Season::Summer),
        200_100_004 => Tower::Seasonal(Season::Autumn),
        200_100_005 => Tower::Seasonal(Season::Winter),
        200_100_006 => Tower::Standard,
        200_100_007 => Tower::Quantum,
        _ => return None,
    })
}

/// What a pet's nature can make better or worse for its player (EPetSpellType). The client itself
/// sees to action points (9); tools never wear, so neither does a fishing rod (6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trait {
    /// The exploration bag's slots; the client counts them the same way.
    BagSlots = 5,
    /// The chance of making something with the Handicraft skill.
    HandicraftChance = 7,
    /// The gold in a chest.
    ChestGold = 8,
}

/// A trait and how much it changes, as a share of 1.
#[derive(Debug, Clone, Copy)]
struct Change {
    of: i32,
    by: f32,
}

#[derive(Debug)]
struct Nature {
    better: Change,
    worse: Change,
}

/// How strong a grade makes the two changes of a nature.
#[derive(Debug)]
struct Strength {
    better: f32,
    worse: f32,
}

/// What releasing a pet gives of one material: from the least to the most.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Material {
    pub item_id: u32,
    pub count: RangeInclusive<i64>,
}

#[derive(Debug, Default)]
pub struct Pets {
    /// Monster id -> the pet it becomes, for those that can be caught (DecisionCapture).
    by_monster: HashMap<u32, u32>,
    /// Pet item id -> its materials.
    release: HashMap<u32, Vec<Material>>,
    pub natures: Vec<u32>,
    by_nature: HashMap<u32, Nature>,
    by_grade: HashMap<u32, Strength>,
    /// Completeness ids, the best (Flawless) first.
    pub grades: Vec<u32>,
    /// The season of each weekday, Monday first.
    seasons: Vec<Season>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PetRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    decision_capture: bool,
    #[serde(default)]
    release_reward: Vec<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct NatureRow {
    #[serde(rename = "ID")]
    id: u32,
    new_skilled_buff_type: i32,
    skilled_buff_value: [f32; 1],
    new_lack_buff_type: i32,
    lack_buff_value: [f32; 1],
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GradeRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    positive_effect: f32,
    #[serde(default)]
    reverse_effect: f32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ReleaseRow {
    #[serde(rename = "ID")]
    id: u32,
    release_reward_item: Vec<ReleaseItem>,
}

#[derive(Deserialize)]
struct ReleaseItem {
    #[serde(rename = "ReleaseRewardID")]
    id: u32,
    #[serde(rename = "ReleaseRewardCount")]
    count: i64,
}

#[derive(Deserialize)]
struct MonsterRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "PetID", default)]
    pet: u32,
}

#[derive(Deserialize)]
struct WeatherRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "NewSeasonType", default)]
    season: i32,
}

impl Pets {
    pub fn load(dir: &Path) -> Result<Self> {
        let materials: HashMap<u32, Material> =
            rows::<ReleaseRow>(dir, "Pet.json", "ReleaseReward")?
                .into_iter()
                .map(|r| {
                    let (first, last) = (r.release_reward_item.first())
                        .zip(r.release_reward_item.last())
                        .with_context(|| format!("Pet.json ReleaseReward {}: empty", r.id))?;
                    let count = first.count..=last.count;
                    anyhow::ensure!(
                        *count.start() > 0 && !count.is_empty(),
                        "Pet.json ReleaseReward {}: {count:?}",
                        r.id
                    );
                    let item_id = first.id;
                    Ok((r.id, Material { item_id, count }))
                })
                .collect::<Result<_>>()?;
        let mut release = HashMap::new();
        let mut caught = Vec::new();
        for p in rows::<PetRow>(dir, "Pet.json", "Pet")? {
            let gives = (p.release_reward.iter())
                .filter(|&&r| r != 0) // 0: nothing
                .map(|r| {
                    let found = materials.get(r).cloned();
                    found.with_context(|| format!("Pet.json Pet {}: no ReleaseReward {r}", p.id))
                })
                .collect::<Result<_>>()?;
            release.insert(p.id, gives);
            if p.decision_capture {
                caught.push(p.id);
            }
        }
        let by_monster = rows::<MonsterRow>(dir, "Monster.json", "MonsterCharacterData")?
            .into_iter()
            .filter(|m| caught.contains(&m.pet))
            .map(|m| (m.id, m.pet))
            .collect();
        let natures = rows::<NatureRow>(dir, "Pet.json", "Nature")?;
        let strengths = rows::<GradeRow>(dir, "Pet.json", "Completeness")?;
        let mut grades: Vec<u32> = strengths.iter().map(|g| g.id).collect();
        grades.sort_unstable();
        let mut weather = rows::<WeatherRow>(dir, "Weather.json", "Weather")?;
        weather.sort_unstable_by_key(|w| w.id);
        let seasons: Vec<Season> = (weather.iter())
            .map(|w| Season::try_from(w.season).context("Weather.json: an unknown season"))
            .collect::<Result<_>>()?;
        anyhow::ensure!(seasons.len() == 7, "Weather.json: not a row a weekday");
        Ok(Self {
            by_monster,
            release,
            natures: natures.iter().map(|n| n.id).collect(),
            by_nature: (natures.into_iter())
                .map(|n| {
                    let change = |of, [by]: [f32; 1]| Change { of, by };
                    let nature = Nature {
                        better: change(n.new_skilled_buff_type, n.skilled_buff_value),
                        worse: change(n.new_lack_buff_type, n.lack_buff_value),
                    };
                    (n.id, nature)
                })
                .collect(),
            by_grade: (strengths.into_iter())
                .map(|g| {
                    let strength = Strength {
                        better: g.positive_effect / WHOLE + 1.0,
                        worse: (WHOLE - g.reverse_effect) / WHOLE + 1.0,
                    };
                    (g.id, strength)
                })
                .collect(),
            grades,
            seasons,
        })
    }

    /// The pet a monster becomes, if it can be caught.
    pub fn of_monster(&self, monster_id: u32) -> Option<u32> {
        self.by_monster.get(&monster_id).copied()
    }

    /// What releasing a pet gives.
    pub fn materials(&self, pet_id: u32) -> &[Material] {
        self.release.get(&pet_id).map_or(&[], Vec::as_slice)
    }

    /// How much a pet of this nature and grade changes a trait, as a share of 1: 0.1 a tenth
    /// better, -0.1 a tenth worse, 0 not at all.
    pub fn change(&self, nature: u32, grade: u32, what: Trait) -> f32 {
        let known = (self.by_nature.get(&nature)).zip(self.by_grade.get(&grade));
        let Some((nature, strength)) = known else {
            return 0.0;
        };
        let what = what as i32;
        if nature.better.of == what {
            strength.better * nature.better.by / WHOLE
        } else if nature.worse.of == what {
            -(strength.worse * nature.worse.by / WHOLE)
        } else {
            0.0
        }
    }

    /// The season at unix time `now` (server time zone `tz`).
    pub fn season(&self, now: i64, tz: i64) -> Season {
        self.seasons[weekday(now, tz) as usize - 1]
    }

    /// How many stats a pet of the grade at `place` in `grades` has, and their values: the
    /// worst grade one, each better one a stat more. The two worst share the lowest values;
    /// each grade above them has the next eight.
    pub fn grade_stats(&self, place: usize) -> (usize, RangeInclusive<u32>) {
        let above_worst = self.grades.len().saturating_sub(place + 1);
        let band = u32::try_from(above_worst.saturating_sub(1)).unwrap_or(0);
        let low = band * GRADE_VALUES + 1;
        (
            (above_worst + 1).min(STATS.len()),
            low..=low + GRADE_VALUES - 1,
        )
    }

    /// A pet's stats, rolled for its grade: different ones, in the order they were drawn.
    pub fn roll_stats(&self, place: usize) -> Vec<PetIntegrityData> {
        let (count, values) = self.grade_stats(place);
        rand::seq::index::sample(&mut rand::rng(), STATS.len(), count)
            .into_iter()
            .map(|i| PetIntegrityData {
                attr: STATS[i] as i32,
                value: rand::random_range(values.clone()),
            })
            .collect()
    }
}
