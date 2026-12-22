//! Pets (Pet.json, Monster.json PetID, Weather.json): which monsters can be caught, what a
//! caught one is, the towers that catch them, and what releasing one gives.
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
struct IdRow {
    #[serde(rename = "ID")]
    id: u32,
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
        let ids = |table| -> Result<Vec<u32>> {
            let rows = rows::<IdRow>(dir, "Pet.json", table)?;
            Ok(rows.into_iter().map(|r| r.id).collect())
        };
        let mut grades = ids("Completeness")?;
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
            natures: ids("Nature")?,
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
