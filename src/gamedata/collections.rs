//! Things a player collects in the fields (CollectionItem): documents, collectibles, books,
//! tapes, photos, portals, crystals... Each has a collection type (NewCollectionType; 8 =
//! crystals) and, for some types, a reward (RewardID in the type's own sheet:
//! CollectionItemFile, CollectionItemItem, ...; crystals have none). Books and photos come in
//! pairs: a book's CollectionItem row names its photo (ItemID), and the photo's
//! CollectionPhotoData row names its book (CollectItem); the two agree for all 168.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Collectable {
    pub kind: u32,
    /// The RewardPool id a CollectionRewardReq pays, if the item has one.
    pub reward: Option<u32>,
    /// A book's photo, or a photo's book.
    pub pair: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ItemRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    new_collection_type: u32,
    #[serde(rename = "ItemID", default)]
    item_id: u32,
}

#[derive(Deserialize)]
struct PhotoRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "CollectItem", default)]
    book: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RewardRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "RewardID", default)]
    reward_id: u32,
}

/// The per-type sheets of CollectionItem.json that can carry a RewardID.
const REWARD_SHEETS: &[&str] = &[
    "CollectionItemFile",
    "CollectionItemItem",
    "CollectionItemBook",
    "CollectionItemTape",
    "CollectionItemData",
    "CollectionItemPortal",
    "CollectItemPhotoItem",
];

/// Each collection type's level sheet in Level.json (ECollectionType -> sheet; the rows' list
/// is the sheet's name + "Info").
const LEVEL_SHEETS: &[(u32, &str)] = &[
    (1, "FileLevel"),
    (2, "CollectItemLevel"),
    (3, "BookLevel"),
    (4, "TapeLevel"),
    (5, "PortalLevel"),
    (6, "DataLevel"),
    (7, "PhotoLevel"),
    (8, "CrystalLevel"),
    (9, "PhotoItemLevel"),
];

/// A scene's collection level and exp (CollectionData level/exp), from how many items it holds.
///
/// Level.json has a curve per collection type and scene (row ID = the scene). Starting at level
/// 1, each item found is 1 exp, and a level's NeedExp of exp makes the next level (exp goes back
/// to 0). At the last level (no NeedExp), or in a scene without a curve, exp keeps counting (571
/// crystals in scene 2 = level 44, exp 7; 2 in scene 100 = level 3, exp 0; a scene without a
/// curve shows level 1, exp = the count).
#[derive(Debug, Default)]
pub struct Levels {
    /// (collection type, scene) -> NeedExp per level, from level 1.
    curves: HashMap<(u32, u32), Vec<u32>>,
}

#[derive(Deserialize)]
struct LevelStep {
    #[serde(rename = "NeedExp", default)]
    need_exp: u32,
}

impl Levels {
    pub fn load(dir: &Path) -> Result<Self> {
        let mut curves = HashMap::new();
        for &(kind, sheet) in LEVEL_SHEETS {
            let list = format!("{sheet}Info");
            for row in rows::<HashMap<String, serde_json::Value>>(dir, "Level.json", sheet)? {
                let Some(scene) = row.get("ID").and_then(|v| v.as_u64()) else {
                    continue;
                };
                let steps: Vec<LevelStep> = match row.get(&list) {
                    Some(v) => serde_json::from_value(v.clone())?,
                    None => Vec::new(),
                };
                curves.insert(
                    (kind, scene as u32),
                    steps.into_iter().map(|s| s.need_exp).collect(),
                );
            }
        }
        Ok(Self { curves })
    }

    /// (level, exp) of a collection of this type in this scene holding `found` items.
    pub fn level(&self, kind: u32, scene: u32, found: usize) -> (u32, u32) {
        let curve = self
            .curves
            .get(&(kind, scene))
            .map_or(&[][..], Vec::as_slice);
        let (mut level, mut exp) = (1u32, 0u32);
        for _ in 0..found {
            exp += 1;
            match curve.get(level as usize - 1) {
                Some(&need) if need > 0 && exp >= need => {
                    level += 1;
                    exp = 0;
                }
                _ => {}
            }
        }
        (level, exp)
    }

    /// Set every collection's level and exp in a scene's data from what it holds.
    pub fn dress(&self, scene: u32, collections: &mut [crate::proto::pb::CollectionData]) {
        for c in collections {
            (c.level, c.exp) = self.level(c.r#type, scene, c.item_map.len());
        }
    }
}

pub fn load(dir: &Path) -> Result<HashMap<u32, Collectable>> {
    let mut out: HashMap<u32, Collectable> =
        rows::<ItemRow>(dir, "CollectionItem.json", "CollectionItem")?
            .into_iter()
            .map(|r| {
                (
                    r.id,
                    Collectable {
                        kind: r.new_collection_type,
                        reward: None,
                        pair: (r.item_id != 0).then_some(r.item_id),
                    },
                )
            })
            .collect();
    for sheet in REWARD_SHEETS {
        for r in rows::<RewardRow>(dir, "CollectionItem.json", sheet)? {
            if r.reward_id != 0
                && let Some(c) = out.get_mut(&r.id)
            {
                c.reward = Some(r.reward_id);
            }
        }
    }
    for r in rows::<PhotoRow>(dir, "CollectionItem.json", "CollectionPhotoData")? {
        if r.book != 0
            && let Some(c) = out.get_mut(&r.id)
        {
            c.pair = Some(r.book);
        }
    }
    Ok(out)
}
