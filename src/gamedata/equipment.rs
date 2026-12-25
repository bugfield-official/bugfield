//! Weapons and armor as the game rolls them (Weapon.json, Armor.json).
//!
//! An instance keeps rolls, not stats: the client scales each roll by the item's property
//! ranges for its level band:
//!   - level band: `propertyIndex` is the 1-based group of the item's property row
//!     (WeaponProperty / ArmorProperty), and `level` lies in that group's MinLevel..MaxLevel
//!   - weapon: attack, damage balance and critical ratio each 1-100
//!   - armor: a main property of a kind its slot and set allow (`armor_main`), value 1-100
//!   - both: random properties from the start, as many as the quality and level say
//!     (`random_count`), each drawn on its own, so a kind can come twice, value 1-100: a
//!     weapon's of the WeaponRandomProperty types alike, armor's as `ARMOR_RANDOM` weighs them;
//!     strengthening adds none
//!   - star 1
//!   - durability: the weapon's Durability (tools only: gathering tools 100, rods 1000 or
//!     1500; combat weapons none); a tool without it shows locked in the client's gathering
//!     menu
//!
//! A new item's level: any level of the ten-level stretch (1-9, 10-19 ... 80-89, 90-100)
//! holding the lower of the player level's and the world level's monster level
//! (Level.json PlayerLevel / WorldLevel MonsterLevel). The world level texts
//! (StringWorldLevel) say so: "gear up to Lv.39 / 49 / 59", at world level 3 "up to 69 for
//! Lv.35-38 players, up to 79 for Lv.39+" (their monster levels 60-69, 72+), at 4 "up to 79
//! for Lv.40-41, 89 for Lv.42+", at 5 "up to Lv.100".
//! A character's own weapon starts at level 1.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;

use anyhow::Result;
use serde::Deserialize;

use super::rows;
use crate::proto::pb::{self, EEquipType as Slot, EPropertyType as Prop};

/// The kinds of an armor piece's random properties, and how often each comes against the others.
pub const ARMOR_RANDOM: [(Prop, u32); 8] = [
    (Prop::Attack, 25),
    (Prop::AttackPercent, 20),
    (Prop::CriticalDamagePercent, 20),
    (Prop::MaxHp, 15),
    (Prop::MaxHpPercent, 15),
    (Prop::Defense, 15),
    (Prop::DefensePercent, 15),
    (Prop::RecoverPercent, 15),
];

/// The set (SuitIndex) whose pieces are all for attacking, and the one all for defending.
const ATTACK_SET: u32 = 4;
const DEFENSE_SET: u32 = 5;

/// The kinds an armor piece's main property can be, each as often, by its slot and its set.
fn armor_main(slot: Slot, set: u32) -> &'static [Prop] {
    use Prop::{
        AttackPercent, CriticalDamagePercent, CriticalRatio, DefensePercent, ExtHp, MaxHpPercent,
        RecoverPercent,
    };
    match (set, slot) {
        (ATTACK_SET, Slot::Head) => &[ExtHp, AttackPercent, CriticalRatio, CriticalDamagePercent],
        (ATTACK_SET, _) => &[AttackPercent, CriticalRatio, CriticalDamagePercent],
        (DEFENSE_SET, Slot::Head) => &[ExtHp, MaxHpPercent, DefensePercent, RecoverPercent],
        (DEFENSE_SET, _) => &[MaxHpPercent, DefensePercent, RecoverPercent],
        (_, Slot::Head) => &[ExtHp],
        (_, Slot::Chest) => &[MaxHpPercent, AttackPercent, DefensePercent, RecoverPercent],
        _ => &[
            MaxHpPercent,
            AttackPercent,
            DefensePercent,
            CriticalRatio,
            CriticalDamagePercent,
            RecoverPercent,
        ],
    }
}

#[derive(Deserialize)]
struct LevelGroup {
    #[serde(rename = "MinLevel")]
    min: u32,
    #[serde(rename = "MaxLevel")]
    max: u32,
}

#[derive(Deserialize)]
struct WeaponRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "WeaponPropertyID")]
    property: u32,
    #[serde(rename = "Durability", default)]
    durability: u32,
    #[serde(rename = "NewWeaponType", default)]
    weapon_type: i32,
}

#[derive(Deserialize)]
struct WeaponPropertyRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "WeaponPropertyGroupInfo")]
    groups: Vec<LevelGroup>,
}

#[derive(Deserialize)]
struct RandomType {
    #[serde(rename = "NewPropertyType", default)]
    kind: i32,
}

#[derive(Deserialize)]
struct WeaponRandomRow {
    #[serde(rename = "WeaponRandomPropertyGroupInfo")]
    groups: Vec<RandomType>,
}

#[derive(Deserialize)]
struct ArmorRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ArmorPropertyID")]
    property: u32,
    /// EEquipType; the export leaves out 0 (head).
    #[serde(rename = "NewEquipType", default)]
    slot: i32,
    #[serde(rename = "SuitIndex", default)]
    set: u32,
}

#[derive(Deserialize)]
struct ArmorPropertyRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(rename = "ArmorPropertyGroupInfo")]
    groups: Vec<LevelGroup>,
}

#[derive(Deserialize)]
struct PlayerLevelRow {
    #[serde(rename = "ID")]
    level: u32,
    #[serde(rename = "MonsterLevel", default)]
    monster_level: u32,
}

#[derive(Deserialize)]
struct WorldLevelRow {
    /// World level 0 has no Level.
    #[serde(rename = "Level", default)]
    level: u32,
    #[serde(rename = "MonsterLevel", default)]
    monster_level: u32,
}

/// An item's level bands, in order (band n is propertyIndex n + 1).
pub type Bands = Vec<RangeInclusive<u32>>;

#[derive(Debug, Default)]
pub struct Equipment {
    weapons: HashMap<u32, Bands>,
    /// Weapon id -> its Durability (tools only).
    durability: HashMap<u32, u32>,
    /// Weapon id -> its EWeaponType (NewWeaponType).
    weapon_types: HashMap<u32, i32>,
    armor: HashMap<u32, Bands>,
    /// Armor id -> the slot it is worn in (EEquipType: head, chest, hand).
    armor_slots: HashMap<u32, i32>,
    /// Armor id -> its set (SuitIndex).
    armor_sets: HashMap<u32, u32>,
    /// The property types a weapon's random properties are drawn from.
    pub weapon_random: Vec<i32>,
    /// (player level, monster level), by level.
    by_player: Vec<(u32, u32)>,
    /// (world level, monster level), by level.
    by_world: Vec<(u32, u32)>,
}

impl Equipment {
    pub fn load(dir: &Path) -> Result<Self> {
        let bands = |groups: Vec<LevelGroup>| -> Bands {
            groups.into_iter().map(|g| g.min..=g.max).collect()
        };
        let weapon_bands: HashMap<u32, Bands> =
            rows::<WeaponPropertyRow>(dir, "Weapon.json", "WeaponProperty")?
                .into_iter()
                .map(|r| (r.id, bands(r.groups)))
                .collect();
        let armor_bands: HashMap<u32, Bands> =
            rows::<ArmorPropertyRow>(dir, "Armor.json", "ArmorProperty")?
                .into_iter()
                .map(|r| (r.id, bands(r.groups)))
                .collect();
        let weapon_rows = rows::<WeaponRow>(dir, "Weapon.json", "Weapon")?;
        let durability = weapon_rows
            .iter()
            .filter(|r| r.durability > 0)
            .map(|r| (r.id, r.durability))
            .collect();
        let weapon_types = weapon_rows.iter().map(|r| (r.id, r.weapon_type)).collect();
        let weapons = weapon_rows
            .into_iter()
            .filter_map(|r| Some((r.id, weapon_bands.get(&r.property)?.clone())))
            .collect();
        let armor_rows = rows::<ArmorRow>(dir, "Armor.json", "Armor")?;
        let armor_slots = armor_rows.iter().map(|r| (r.id, r.slot)).collect();
        let armor_sets = armor_rows.iter().map(|r| (r.id, r.set)).collect();
        let armor = armor_rows
            .into_iter()
            .filter_map(|r| Some((r.id, armor_bands.get(&r.property)?.clone())))
            .collect();
        // The groups (one per quality) all list the same types; their union, in table order.
        let mut weapon_random: Vec<i32> = Vec::new();
        for g in rows::<WeaponRandomRow>(dir, "Weapon.json", "WeaponRandomProperty")?
            .into_iter()
            .flat_map(|r| r.groups)
        {
            if !weapon_random.contains(&g.kind) {
                weapon_random.push(g.kind);
            }
        }
        let mut by_player: Vec<(u32, u32)> =
            rows::<PlayerLevelRow>(dir, "Level.json", "PlayerLevel")?
                .into_iter()
                .map(|r| (r.level, r.monster_level))
                .collect();
        by_player.sort_unstable();
        let mut by_world: Vec<(u32, u32)> = rows::<WorldLevelRow>(dir, "Level.json", "WorldLevel")?
            .into_iter()
            .map(|r| (r.level, r.monster_level))
            .collect();
        by_world.sort_unstable();
        Ok(Self {
            weapons,
            durability,
            weapon_types,
            armor,
            armor_slots,
            armor_sets,
            weapon_random,
            by_player,
            by_world,
        })
    }

    /// The levels a new weapon or armor piece can have for a player (see the module notes).
    pub fn new_levels(&self, player_level: u32, world_level: u32) -> RangeInclusive<u32> {
        // The row of the level, or the last one below it.
        let at = |rows: &[(u32, u32)], level: u32| {
            rows.iter()
                .rev()
                .find(|(l, _)| *l <= level)
                .or(rows.first())
                .map_or(1, |(_, m)| *m)
        };
        let monster = at(&self.by_player, player_level).min(at(&self.by_world, world_level));
        match monster {
            0..=9 => 1..=9,
            90.. => 90..=100,
            m => (m / 10 * 10)..=(m / 10 * 10 + 9),
        }
    }

    /// A weapon's durability when new (0: it has none).
    pub fn durability(&self, weapon_id: u32) -> u32 {
        self.durability.get(&weapon_id).copied().unwrap_or(0)
    }

    /// A weapon's EWeaponType (None: no such weapon).
    pub fn weapon_type(&self, weapon_id: u32) -> Option<pb::EWeaponType> {
        pb::EWeaponType::try_from(*self.weapon_types.get(&weapon_id)?).ok()
    }

    pub fn armor_slot(&self, armor_id: u32) -> Option<pb::EEquipType> {
        pb::EEquipType::try_from(*self.armor_slots.get(&armor_id)?).ok()
    }

    /// The kinds a piece's main property can be; none for an unknown piece.
    pub fn armor_main(&self, armor_id: u32) -> &'static [Prop] {
        match (self.armor_slot(armor_id), self.armor_sets.get(&armor_id)) {
            (Some(slot), Some(&set)) => armor_main(slot, set),
            _ => &[],
        }
    }

    pub fn weapon_bands(&self, weapon_id: u32) -> Option<&Bands> {
        self.weapons.get(&weapon_id)
    }

    pub fn armor_bands(&self, armor_id: u32) -> Option<&Bands> {
        self.armor.get(&armor_id)
    }
}

/// The band holding `level`, kept within the table's levels: (propertyIndex, its levels).
pub fn band(bands: &Bands, level: u32) -> Option<(u32, &RangeInclusive<u32>)> {
    let level = level.clamp(*bands.first()?.start(), *bands.last()?.end());
    let i = bands.iter().position(|b| b.contains(&level))?;
    Some((i as u32 + 1, &bands[i]))
}

/// How many random properties a weapon or armor piece of this quality and level has: so many,
/// and the chance in percent of one more. None below level 10.
pub fn random_count(quality: u32, level: u32) -> (usize, u32) {
    match (quality, level) {
        (0, _) | (_, 0..10) => (0, 0),
        (1, _) => (0, 75),
        (2, 10..80) => (1, 25),
        (2, _) => (1, 50),
        (3, _) => (1, 75),
        _ => (2, 75),
    }
}
