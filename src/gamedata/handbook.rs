//! The handbook's places (Manual.json) and the dungeon entrances the fields show (Flag.json).
//!
//! An entrance is a flag of a field or an event map (Flag.json: its scene and its missions)
//! whose missions are all dungeons entered from a field: Aberrant Fields (NewMissionType 5) or
//! resource stages (7) whose dungeon has a WorldID. The client builds an entrance's object only
//! while its flag is in the scene's SceneData.flagIds, so every entrance of a field is listed
//! there, found or not. Abyss stages and other dungeons without a WorldID are entered from menus
//! and have no entrance, and neither does the plaza, whose event stages are entered from an NPC
//! (gamedata::dungeons::Event).
//!
//! The handbook lists places (Manual: resource fields, ManualDungeon: Aberrant Fields), each by
//! its entrance flag, with the field it is in (TransferSceneID) and the reward for finding it
//! (UnLockRewardID, a reward pool). Walking into an entrance's trigger finds it; the handbook
//! then pays its reward once and teleports to it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

/// Scene.NewSceneType of the scenes with entrances.
const FIELD: u32 = 1;
const EVENT_MAP: u32 = 3;
const ABERRANT_FIELD: u32 = 5;
const RESOURCE_STAGE: u32 = 7;
/// Field 2 entrances that are never shown.
const NEVER_SHOWN: [u32; 4] = [25014, 25017, 25018, 25019];

/// A place in the handbook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// The field it is in.
    pub scene: u32,
    /// The reward pool paid once it is found.
    pub reward_pool: u32,
    /// The Aberrant Field it leads to (its objectives counted in the handbook), if any.
    pub aberrant: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Handbook {
    /// Entrance flag -> its place.
    places: HashMap<u32, Place>,
    /// Scene -> the entrance flags its field shows.
    entrances: HashMap<u32, BTreeSet<u32>>,
}

impl Handbook {
    pub fn load(dir: &Path) -> Result<Self> {
        let worlds: HashMap<u32, Option<u32>> = rows::<DungeonRow>(dir, "Dungeon.json", "Dungeon")?
            .into_iter()
            .map(|r| (r.id, r.world_id))
            .collect();
        let from_field = |m: &Mission| {
            matches!(m.kind, ABERRANT_FIELD | RESOURCE_STAGE)
                && worlds.get(&m.relation_id).copied().flatten().is_some()
        };
        let outdoors: HashSet<u32> = rows::<SceneRow>(dir, "Scene.json", "Scene")?
            .into_iter()
            .filter(|s| matches!(s.kind, FIELD | EVENT_MAP))
            .map(|s| s.id)
            .collect();
        let flags = rows::<FlagRow>(dir, "Flag.json", "Flag")?;
        let mut entrances: HashMap<u32, BTreeSet<u32>> = HashMap::new();
        let mut aberrant = HashMap::new();
        for f in &flags {
            if f.missions.is_empty() || !f.missions.iter().all(from_field) {
                continue;
            }
            if let [m] = f.missions.as_slice()
                && m.kind == ABERRANT_FIELD
            {
                aberrant.insert(f.id, m.relation_id);
            }
            if outdoors.contains(&f.scene_id) && !NEVER_SHOWN.contains(&f.id) {
                entrances.entry(f.scene_id).or_default().insert(f.id);
            }
        }
        let mut places = HashMap::new();
        let mut add = |flag: u32, scene: u32, reward_pool: u32| {
            let aberrant = aberrant.get(&flag).copied();
            places.insert(
                flag,
                Place {
                    scene,
                    reward_pool,
                    aberrant,
                },
            );
        };
        for r in rows::<ManualRow>(dir, "Manual.json", "Manual")? {
            for i in r.items {
                add(i.flag_id, i.transfer_scene_id, i.unlock_reward_id);
            }
        }
        for r in rows::<ManualDungeonRow>(dir, "Manual.json", "ManualDungeon")? {
            for i in r.items {
                add(i.flag_id, i.transfer_scene_id, i.unlock_reward_id);
            }
        }
        Ok(Self { places, entrances })
    }

    /// The handbook's place of an entrance flag.
    pub fn place(&self, flag: u32) -> Option<&Place> {
        self.places.get(&flag)
    }

    /// The entrance flags a field shows, in id order.
    pub fn entrances(&self, scene_id: u32) -> impl Iterator<Item = u32> + '_ {
        self.entrances.get(&scene_id).into_iter().flatten().copied()
    }
}

#[derive(Deserialize)]
struct SceneRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "NewSceneType", default)]
    kind: u32,
}

#[derive(Deserialize)]
struct DungeonRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "WorldID", default)]
    world_id: Option<u32>,
}

#[derive(Deserialize)]
struct FlagRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "SceneID", default)]
    scene_id: u32,
    #[serde(rename = "FlagGroupInfo", default)]
    missions: Vec<Mission>,
}

#[derive(Deserialize)]
struct Mission {
    #[serde(rename = "NewMissionType", default)]
    kind: u32,
    #[serde(rename = "RelationID", default)]
    relation_id: u32,
}

#[derive(Deserialize)]
struct ManualRow {
    #[serde(rename = "ManualItems", default)]
    items: Vec<ManualItem>,
}

#[derive(Deserialize)]
struct ManualDungeonRow {
    #[serde(rename = "ManualDungeonItems", default)]
    items: Vec<ManualItem>,
}

#[derive(Deserialize)]
struct ManualItem {
    #[serde(rename = "FlagID")]
    flag_id: u32,
    #[serde(rename = "TransferSceneID")]
    transfer_scene_id: u32,
    #[serde(rename = "UnLockRewardID")]
    unlock_reward_id: u32,
}
