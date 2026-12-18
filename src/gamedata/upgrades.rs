//! Strengthening and dismantling weapons and armor (game::strengthen, game::dismantle).
//!
//!   WeaponProperty / ArmorProperty  per level band (an instance's propertyIndex, 1-based):
//!                     StrengthenID, DisassembleID
//!   WeaponStrengthen / ArmorStrengthen  per level the items it takes to reach it
//!                     (WeaponStrengthNeedItem / ArmorStrengthNeedItem; the stats it adds are the
//!                     client's to show); the last level is the highest: 3, 4 or 5
//!   WeaponDisassemble / ArmorDisassemble  what dismantling gives: per item a count from
//!                     ItemMinCount to ItemMaxCount, with chance ItemRate
//!   GlobalConfig Equip_Disassemble_MaxCount  the most pieces one dismantling takes (100)

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// The most pieces one dismantling takes if GlobalConfig lacks it.
const MAX_DISMANTLE: usize = 100;

#[derive(Deserialize)]
struct PropertyRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(alias = "WeaponPropertyGroupInfo", alias = "ArmorPropertyGroupInfo")]
    groups: Vec<BandRow>,
}

#[derive(Deserialize)]
struct BandRow {
    #[serde(rename = "StrengthenID", default)]
    strengthen: u32,
    #[serde(rename = "DisassembleID", default)]
    dismantle: u32,
}

#[derive(Deserialize)]
struct StrengthenRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(
        alias = "WeaponStrengthenGroupInfo",
        alias = "ArmorStrengthenGroupInfo"
    )]
    levels: Vec<LevelRow>,
}

#[derive(Deserialize)]
struct LevelRow {
    #[serde(rename = "Level")]
    level: u32,
    #[serde(
        alias = "WeaponStrengthNeedItem",
        alias = "ArmorStrengthNeedItem",
        default
    )]
    needs: Vec<NeedRow>,
}

#[derive(Deserialize)]
struct NeedRow {
    #[serde(rename = "NeedItemID")]
    item: u32,
    #[serde(rename = "NeedItemCount")]
    count: i64,
}

#[derive(Deserialize)]
struct DismantleRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(
        alias = "WeaponDisassembleItem",
        alias = "ArmorDisassembleItem",
        default
    )]
    items: Vec<Yield>,
}

#[derive(Deserialize)]
struct PieceRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(alias = "WeaponPropertyID", alias = "ArmorPropertyID")]
    property: u32,
}

/// An item dismantling may give: `min..=max` of it, with chance `rate`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Yield {
    #[serde(rename = "ItemID")]
    pub item: u32,
    #[serde(rename = "ItemMinCount")]
    pub min: i64,
    #[serde(rename = "ItemMaxCount")]
    pub max: i64,
    #[serde(rename = "ItemRate")]
    pub rate: f64,
}

/// One level band's rules.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Band {
    /// The items it takes to reach each level: [0] level 1, [1] level 2 ...
    pub costs: Vec<Vec<(u32, i64)>>,
    pub dismantle: Vec<Yield>,
}

impl Band {
    /// The highest level a piece of this band can be strengthened to.
    pub fn max_level(&self) -> u32 {
        self.costs.len() as u32
    }

    /// The items it takes to reach `level` (None past the last level, or for level 0).
    pub fn cost(&self, level: u32) -> Option<&[(u32, i64)]> {
        let i = usize::try_from(level.checked_sub(1)?).ok()?;
        self.costs.get(i).map(Vec::as_slice)
    }
}

/// Weapons or armor: item id -> its bands, by propertyIndex - 1.
type Pieces = HashMap<u32, Vec<Band>>;

#[derive(Debug, Default)]
pub struct Upgrades {
    weapons: Pieces,
    armor: Pieces,
    /// The most pieces one dismantling takes.
    pub max_dismantle: usize,
}

impl Upgrades {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let weapons = pieces(
            dir,
            "Weapon.json",
            [
                "Weapon",
                "WeaponProperty",
                "WeaponStrengthen",
                "WeaponDisassemble",
            ],
            items,
        )?;
        let armor = pieces(
            dir,
            "Armor.json",
            [
                "Armor",
                "ArmorProperty",
                "ArmorStrengthen",
                "ArmorDisassemble",
            ],
            items,
        )?;
        let max_dismantle = (items.global_number("Equip_Disassemble_MaxCount"))
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(MAX_DISMANTLE);
        Ok(Self {
            weapons,
            armor,
            max_dismantle,
        })
    }

    /// A weapon's rules at its propertyIndex.
    pub fn weapon(&self, weapon_id: u32, property_index: u32) -> Option<&Band> {
        band(&self.weapons, weapon_id, property_index)
    }

    /// An armor piece's rules at its propertyIndex.
    pub fn armor(&self, armor_id: u32, property_index: u32) -> Option<&Band> {
        band(&self.armor, armor_id, property_index)
    }
}

fn band(pieces: &Pieces, id: u32, property_index: u32) -> Option<&Band> {
    let i = usize::try_from(property_index.checked_sub(1)?).ok()?;
    pieces.get(&id)?.get(i)
}

/// One file's pieces: [piece, property, strengthen, dismantle] sheet names.
fn pieces(dir: &Path, file: &str, sheets: [&str; 4], items: &Items) -> Result<Pieces> {
    let [
        piece_sheet,
        property_sheet,
        strengthen_sheet,
        dismantle_sheet,
    ] = sheets;
    let known = |what: &str, item: u32| -> Result<()> {
        if items.item(item).is_none() {
            bail!("{file} {what}: no item {item}");
        }
        Ok(())
    };
    let mut costs: HashMap<u32, Vec<Vec<(u32, i64)>>> = HashMap::new();
    for r in rows::<StrengthenRow>(dir, file, strengthen_sheet)? {
        let mut levels = r.levels;
        levels.sort_by_key(|l| l.level);
        let numbered = levels
            .iter()
            .enumerate()
            .all(|(i, l)| l.level == i as u32 + 1);
        if !numbered {
            bail!("{file} {strengthen_sheet} {}: levels not 1, 2, 3 ...", r.id);
        }
        let mut by_level = Vec::new();
        for l in levels {
            for n in &l.needs {
                known(&format!("{strengthen_sheet} {}", r.id), n.item)?;
            }
            by_level.push(l.needs.iter().map(|n| (n.item, n.count)).collect());
        }
        costs.insert(r.id, by_level);
    }
    let mut dismantle: HashMap<u32, Vec<Yield>> = HashMap::new();
    for r in rows::<DismantleRow>(dir, file, dismantle_sheet)? {
        for y in &r.items {
            known(&format!("{dismantle_sheet} {}", r.id), y.item)?;
        }
        dismantle.insert(r.id, r.items);
    }
    let bands: HashMap<u32, Vec<Band>> = rows::<PropertyRow>(dir, file, property_sheet)?
        .into_iter()
        .map(|p| {
            let bands = (p.groups.iter())
                .map(|g| Band {
                    costs: costs.get(&g.strengthen).cloned().unwrap_or_default(),
                    dismantle: dismantle.get(&g.dismantle).cloned().unwrap_or_default(),
                })
                .collect();
            (p.id, bands)
        })
        .collect();
    Ok(rows::<PieceRow>(dir, file, piece_sheet)?
        .into_iter()
        .filter_map(|r| Some((r.id, bands.get(&r.property)?.clone())))
        .collect())
}
