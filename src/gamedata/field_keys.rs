//! The keys of the Resource Fields (TeleportKey.json): gathering dungeons (EMissionType
//! GatherDungeon) entered with a key from the bag.
//!
//! A key's row names the scene that must be open for it, but not its field: the keys (711-716)
//! follow the order of the dungeons' ids. The row of a key to any of the fields (700) is left
//! out: nothing in the game gives one.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, ensure};
use serde::Deserialize;

use super::dungeons::Dungeon;
use super::rows;

/// The layouts of things to gather that the levels of all four seasons' fields have, by their
/// GatherRule (gamedata::gathering): much wood, plants, stone, insects, or some of all. The levels
/// have none for the rule with much water (5).
pub const LAYOUTS: [u32; 5] = [1, 2, 3, 4, 6];

/// The Resource Field a key leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub dungeon: u32,
    /// NeedUnlockSceneID: the field that must be open for it.
    pub needs: u32,
}

/// Key item -> the field it leads to.
#[derive(Debug, Default)]
pub struct FieldKeys(HashMap<u32, Place>);

impl FieldKeys {
    pub fn place(&self, key: u32) -> Option<Place> {
        self.0.get(&key).copied()
    }

    pub fn load(dir: &Path, dungeons: &HashMap<u32, Dungeon>) -> Result<Self> {
        let mut fields: Vec<u32> = (dungeons.values())
            .filter(|d| d.is_key_field())
            .map(|d| d.id)
            .collect();
        fields.sort_unstable();
        let mut keys: Vec<(u32, u32)> = rows::<KeyRow>(dir, "TeleportKey.json", "TeleportKey")?
            .into_iter()
            .filter_map(|k| match k.places[..] {
                [PlaceRow { scene }] => Some((k.id, scene)),
                _ => None,
            })
            .collect();
        keys.sort_unstable();
        ensure!(
            keys.len() == fields.len(),
            "TeleportKey.json: {} keys for {} Resource Fields",
            keys.len(),
            fields.len()
        );
        let places = (keys.into_iter().zip(fields))
            .map(|((key, needs), dungeon)| (key, Place { dungeon, needs }));
        Ok(Self(places.collect()))
    }
}

#[derive(Deserialize)]
struct KeyRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "TeleportKeyItem", default)]
    places: Vec<PlaceRow>,
}

#[derive(Deserialize)]
struct PlaceRow {
    #[serde(rename = "NeedUnlockSceneID", default)]
    scene: u32,
}
