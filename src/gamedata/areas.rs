//! Area missions: the achievements an area of a field asks for at each area level
//! (Area: AreaLevelData level -> MissionPoolID, AreaMissionData pool -> AchieveConditionIDs),
//! and what each area holds (AreaRelationData: its scenic spots, collectibles, speed challenges
//! and puzzles), which those achievements count. An area's level and relation rows share its
//! id (AreaData's AreaLevelID and RelevancePoolID, for all 81 areas).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::quests::{Condition, load_conditions};
use super::rows;

/// What an area mission (EAchieveCondition, Param = the area) counts, and where the field keeps
/// it: a collection (ECollectionType), its scenic spots (ScenicSpot missions), speed challenges
/// or puzzles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Holds {
    Scenic,
    Collection(u32),
    Challenge,
    Riddle,
}

impl Holds {
    /// The area mission kinds (EAchieveCondition 11-19) and the relation column each counts.
    const KINDS: [(u32, Holds, &'static str); 9] = [
        (11, Holds::Scenic, "ScenicID"),
        (12, Holds::Collection(1), "CollectFileID"),
        (13, Holds::Collection(2), "CollectItemID"),
        (14, Holds::Collection(3), "CollectBookID"),
        (15, Holds::Collection(4), "CollectTapeID"),
        (16, Holds::Collection(5), "CollectPortalID"),
        (17, Holds::Collection(6), "CollectDataID"),
        (18, Holds::Challenge, "ChallengeID"),
        (19, Holds::Riddle, "RiddleID"),
    ];

    pub fn of_kind(kind: u32) -> Option<Holds> {
        Self::KINDS.iter().find(|k| k.0 == kind).map(|k| k.1)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LevelRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    area_level_data_group: Vec<Level>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Level {
    #[serde(default)]
    level: u32,
    #[serde(rename = "MissionPoolID", default)]
    mission_pool_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct MissionRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    area_mission_data_group: Vec<Mission>,
}

#[derive(Deserialize)]
struct Mission {
    #[serde(rename = "AchieveConditionID", default)]
    achieve_id: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RelationRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    area_relation_data_group: Vec<HashMap<String, u32>>,
}

#[derive(Debug, Default)]
pub struct AreaMissions {
    /// Area id -> (area level -> mission pool).
    levels: HashMap<u32, HashMap<u32, u32>>,
    /// Mission pool -> achievement ids.
    pools: HashMap<u32, Vec<u32>>,
    /// (area, what) -> the ids of that kind the area holds.
    holds: HashMap<(u32, Holds), HashSet<u32>>,
    /// Collectible -> the area holding it.
    area_of_collectible: HashMap<u32, u32>,
    /// Puzzle -> the area holding it.
    area_of_puzzle: HashMap<u32, u32>,
    /// The missions' conditions.
    pub conditions: HashMap<u32, Condition>,
}

impl AreaMissions {
    pub fn load(dir: &Path) -> Result<Self> {
        let levels = rows::<LevelRow>(dir, "Area.json", "AreaLevelData")?
            .into_iter()
            .map(|r| {
                let by_level = r
                    .area_level_data_group
                    .into_iter()
                    .filter(|l| l.mission_pool_id != 0)
                    .map(|l| (l.level, l.mission_pool_id))
                    .collect();
                (r.id, by_level)
            })
            .collect();
        let pools = rows::<MissionRow>(dir, "Area.json", "AreaMissionData")?
            .into_iter()
            .map(|r| {
                let ids = r.area_mission_data_group.iter().map(|m| m.achieve_id);
                (r.id, ids.filter(|id| *id != 0).collect())
            })
            .collect::<HashMap<u32, Vec<u32>>>();
        let mut holds: HashMap<(u32, Holds), HashSet<u32>> = HashMap::new();
        for r in rows::<RelationRow>(dir, "Area.json", "AreaRelationData")? {
            for row in &r.area_relation_data_group {
                for (_, what, column) in Holds::KINDS {
                    if let Some(&id) = row.get(column).filter(|id| **id != 0) {
                        holds.entry((r.id, what)).or_default().insert(id);
                    }
                }
            }
        }
        let area_of = |held: fn(&Holds) -> bool| -> HashMap<u32, u32> {
            (holds.iter())
                .filter(|((_, what), _)| held(what))
                .flat_map(|((area, _), ids)| ids.iter().map(|id| (*id, *area)))
                .collect()
        };
        let area_of_collectible = area_of(|what| matches!(what, Holds::Collection(_)));
        let area_of_puzzle = area_of(|what| *what == Holds::Riddle);
        let used: HashSet<u32> = pools.values().flatten().copied().collect();
        let conditions = load_conditions(dir, &used)?;
        Ok(Self {
            levels,
            pools,
            holds,
            area_of_collectible,
            area_of_puzzle,
            conditions,
        })
    }

    /// The ids of one kind an area holds (its scenic spots, documents, ...).
    pub fn holds(&self, area_id: u32, what: Holds) -> Option<&HashSet<u32>> {
        self.holds.get(&(area_id, what))
    }

    /// The area holding a collectible (none for one outside every area, as the plaza's).
    pub fn area_of_collectible(&self, item_id: u32) -> Option<u32> {
        self.area_of_collectible.get(&item_id).copied()
    }

    /// The area holding a puzzle; every puzzle is in one.
    pub fn area_of_puzzle(&self, id: u32) -> Option<u32> {
        self.area_of_puzzle.get(&id).copied()
    }

    pub fn has_area(&self, area_id: u32) -> bool {
        self.levels.contains_key(&area_id)
    }

    /// The achievements an area asks for at a level (none past its last level).
    pub fn achieves(&self, area_id: u32, level: u32) -> &[u32] {
        self.levels
            .get(&area_id)
            .and_then(|l| l.get(&level))
            .and_then(|pool| self.pools.get(pool))
            .map_or(&[], Vec::as_slice)
    }
}
