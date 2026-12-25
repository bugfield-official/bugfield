//! New weapons and armor: a level in the band of the asked level, rolls of 1-100, random
//! properties by quality and level, armor's main property by slot and set
//! (gamedata::equipment).

use std::collections::{BTreeMap, BTreeSet};

use bugfield::game::equipment;
use bugfield::gamedata::equipment::{ARMOR_RANDOM, band, random_count};
use bugfield::proto::pb::EPropertyType as Prop;

use crate::common::game_data;

const BAGUETTE: u32 = 1_101_305;
const QUALITY_4: u32 = 1_104_501;
const GLOVES: u32 = 1_001_001; // A tool
const ARMOR: u32 = 2_111_001;

#[test]
fn a_weapon_rolls_in_the_band_of_the_level() {
    let data = game_data();
    for level in [1, 37, 100] {
        for id in [BAGUETTE, QUALITY_4] {
            let w = equipment::weapon(data, id, level).unwrap();
            let (index, levels) = band(data.equipment.weapon_bands(id).unwrap(), level).unwrap();
            assert!(levels.contains(&level));
            assert_eq!(w.property_index, index);
            assert!(levels.contains(&w.level));
            for r in [w.attack, w.damage_balance, w.critical_ratio] {
                assert!((1..=100).contains(&r));
            }
            assert!(w.random_property.iter().all(|p| {
                data.equipment.weapon_random.contains(&p.property_type)
                    && (1..=100).contains(&p.value)
            }));
            assert_eq!((w.weapon_id, w.star, w.instance_id), (id, 1, 0));
        }
    }
    assert!(equipment::weapon(data, 1, 1).is_none(), "no such weapon");
}

/// New gear levels follow the world level texts (StringWorldLevel).
#[test]
fn new_gear_levels_follow_player_and_world_level() {
    let e = &game_data().equipment;
    let cases = [
        (8, 0, 1..=9),     // A level 8 player at world level 0
        (30, 0, 30..=39),  // World level 0: "gear up to Lv.39"
        (45, 1, 40..=49),  // World level 1: "up to Lv.49"
        (50, 2, 50..=59),  // World level 2: "up to Lv.59"
        (36, 3, 60..=69),  // World level 3: "up to 69 for Lv.35-38 players"
        (39, 3, 70..=79),  // "up to 79 for Lv.39+"
        (41, 4, 70..=79),  // World level 4: "up to 79 for Lv.40-41 players"
        (42, 4, 80..=89),  // "up to 89 for Lv.42+"
        (50, 5, 90..=100), // World level 5: "up to Lv.100"
    ];
    for (player, world, levels) in cases {
        assert_eq!(
            e.new_levels(player, world),
            levels,
            "player {player}, world {world}"
        );
    }
}

/// Rolled so often, a share is within three points of its chance.
const ROLLS: usize = 6000;

fn close(share: f64, percent: f64, what: &str) {
    assert!(
        (share - percent).abs() < 3.0,
        "{what}: {share:.1}%, not {percent}%"
    );
}

fn percent(n: usize, of: usize) -> f64 {
    n as f64 * 100.0 / of as f64
}

/// How many random properties: none below level 10 or of the lowest quality; else so many, or
/// one more by chance. Weapons and armor alike; a tool never has any.
#[test]
fn random_properties_follow_quality_and_level() {
    let data = game_data();
    let cases = [
        (0, 100, 0, 0),
        (1, 9, 0, 0),
        (1, 10, 0, 75),
        (1, 100, 0, 75),
        (2, 9, 0, 0),
        (2, 10, 1, 25),
        (2, 79, 1, 25),
        (2, 80, 1, 50),
        (2, 100, 1, 50),
        (3, 9, 0, 0),
        (3, 10, 1, 75),
        (3, 100, 1, 75),
        (4, 9, 0, 0),
        (4, 10, 2, 75),
        (4, 100, 2, 75),
    ];
    // A weapon and a piece of armor of each quality.
    let gear = [
        (1_000_001, 2_111_001),
        (1_101_201, 2_112_001),
        (1_101_301, 2_113_001),
        (1_101_401, 2_114_001),
        (1_101_501, 2_115_001),
    ];
    for (quality, level, count, one_more) in cases {
        assert_eq!(
            random_count(quality, level),
            (count, one_more),
            "{quality}, {level}"
        );
        let (weapon, armor) = gear[quality as usize];
        for id in [weapon, armor] {
            assert_eq!(data.items.quality(id), quality, "{id}");
        }
        for made in ["weapon", "armor"] {
            let had: Vec<usize> = (0..ROLLS)
                .map(|_| match made {
                    "weapon" => {
                        equipment::weapon(data, weapon, level)
                            .unwrap()
                            .random_property
                    }
                    _ => {
                        equipment::armor(data, armor, level)
                            .unwrap()
                            .random_property
                    }
                })
                .map(|properties| properties.len())
                .collect();
            let what = format!("{made} of quality {quality}, level {level}");
            assert!(had.iter().all(|&n| n == count || n == count + 1), "{what}");
            let more = had.iter().filter(|&&n| n > count).count();
            close(percent(more, ROLLS), f64::from(one_more), &what);
            assert!(one_more > 0 || more == 0, "{what}");
        }
    }
    for _ in 0..200 {
        let tool = equipment::weapon(data, GLOVES, 100).unwrap();
        assert!(tool.random_property.is_empty());
    }
}

/// The kinds of armor's random properties come as often as they weigh, critical ratio never; a
/// weapon's five alike. Each is drawn on its own: a piece can have one twice.
#[test]
fn random_properties_are_drawn_by_weight_and_can_repeat() {
    let data = game_data();
    let mut armor: BTreeMap<i32, usize> = BTreeMap::new();
    let mut weapon: BTreeMap<i32, usize> = BTreeMap::new();
    let (mut armor_twice, mut weapon_twice) = (0, 0);
    let twice = |kinds: &[i32]| kinds.iter().collect::<BTreeSet<_>>().len() < kinds.len();
    for _ in 0..ROLLS {
        let a = equipment::armor(data, 2_115_004, 100).unwrap();
        let w = equipment::weapon(data, QUALITY_4, 100).unwrap();
        for (made, counts, repeats) in [
            (a.random_property, &mut armor, &mut armor_twice),
            (w.random_property, &mut weapon, &mut weapon_twice),
        ] {
            assert!(made.iter().all(|p| (1..=100).contains(&p.value)));
            let kinds: Vec<i32> = made.iter().map(|p| p.property_type).collect();
            *repeats += usize::from(twice(&kinds));
            for kind in kinds {
                *counts.entry(kind).or_default() += 1;
            }
        }
    }
    assert!(armor_twice > 0 && weapon_twice > 0);
    let all: usize = armor.values().sum();
    let weights: u32 = ARMOR_RANDOM.iter().map(|(_, w)| w).sum();
    assert_eq!(armor.len(), ARMOR_RANDOM.len());
    assert!(!armor.contains_key(&(Prop::CriticalRatio as i32)));
    for (kind, weight) in ARMOR_RANDOM {
        let want = f64::from(weight) * 100.0 / f64::from(weights);
        close(
            percent(armor[&(kind as i32)], all),
            want,
            kind.as_str_name(),
        );
    }
    let all: usize = weapon.values().sum();
    assert_eq!(weapon.len(), 5);
    for (kind, n) in weapon {
        assert!(data.equipment.weapon_random.contains(&kind));
        close(percent(n, all), 20.0, "a weapon's kind");
    }
}

/// Armor's main property: the kinds its slot and set allow, each as often. Flat attack and
/// defense are never one.
#[test]
fn armors_main_property_follows_its_slot_and_set() {
    use Prop::{
        AttackPercent as Attack, CriticalDamagePercent as CritDamage, CriticalRatio as Crit,
        DefensePercent as Defense, ExtHp, MaxHpPercent as Hp, RecoverPercent as Recover,
    };
    let data = game_data();
    let attack = [Attack, Crit, CritDamage];
    let defense = [Hp, Defense, Recover];
    for set in 1..=10 {
        for (slot, kinds) in [
            (
                1,
                match set {
                    4 => [&[ExtHp][..], &attack].concat(),
                    5 => [&[ExtHp][..], &defense].concat(),
                    _ => vec![ExtHp],
                },
            ),
            (
                2,
                match set {
                    4 => attack.to_vec(),
                    5 => defense.to_vec(),
                    _ => vec![Hp, Attack, Defense, Recover],
                },
            ),
            (
                3,
                match set {
                    4 => attack.to_vec(),
                    5 => defense.to_vec(),
                    _ => [attack, defense].concat(),
                },
            ),
        ] {
            let id = 2_105_000 + slot * 10_000 + set;
            let mut got: BTreeMap<i32, usize> = BTreeMap::new();
            for _ in 0..ROLLS {
                let a = equipment::armor(data, id, 100).unwrap();
                assert!((1..=100).contains(&a.main_property_val));
                *got.entry(a.main_property_type).or_default() += 1;
            }
            let want: BTreeSet<i32> = kinds.iter().map(|k| *k as i32).collect();
            assert_eq!(got.keys().copied().collect::<BTreeSet<_>>(), want, "{id}");
            for n in got.into_values() {
                close(
                    percent(n, ROLLS),
                    100.0 / want.len() as f64,
                    &id.to_string(),
                );
            }
        }
    }
}

#[test]
fn armor_rolls_in_the_band_of_the_level() {
    let data = game_data();
    for level in [1, 55, 100] {
        let a = equipment::armor(data, ARMOR, level).unwrap();
        let (index, levels) = band(data.equipment.armor_bands(ARMOR).unwrap(), level).unwrap();
        assert_eq!((a.armor_id, a.property_index), (ARMOR, index));
        assert!(levels.contains(&a.level));
        assert_eq!((a.instance_id, a.strength_level), (0, 0));
    }
    assert!(equipment::armor(data, 1, 1).is_none(), "no such piece");
}

/// Every tool comes with its durability: gloves, axes, hammers, nets, bottles and scooters 100,
/// rods 1000 or 1500. Combat weapons have none. A tool at 0 shows locked in the
/// client's gathering menu.
#[test]
fn a_tool_comes_with_its_durability() {
    let data = game_data();
    let expected = [
        (1_001_000, 100), // Gloves
        (1_001_001, 100),
        (1_001_002, 100),
        (1_001_003, 100),
        (1_002_001, 100), // Axes
        (1_002_003, 100),
        (1_003_001, 100), // Hammers
        (1_003_004, 100),
        (1_003_006, 100),
        (1_004_001, 100), // Nets
        (1_004_004, 100),
        (1_005_001, 100), // Bottles
        (1_005_005, 100),
        (1_006_001, 1000), // Rods
        (1_006_002, 1000),
        (1_006_003, 1000),
        (1_006_005, 1500),
        (1_006_006, 1500),
        (1_006_009, 1500),
        (1_006_010, 1500),
        (1_009_001, 100), // Scooters
        (1_009_004, 100),
        (1_019_001, 0), // Combat weapons
        (1_402_502, 0),
        (BAGUETTE, 0),
    ];
    for (id, durability) in expected {
        let w = equipment::weapon(data, id, 1).unwrap();
        assert_eq!(w.durability, durability, "weapon {id}");
    }
}

/// Every weapon, armor piece and attachment of the tables can be given, at any level.
#[test]
fn every_piece_of_equipment_can_be_given() {
    use bugfield::game::inventory::grantable;
    use bugfield::proto::pb::EBagItemTag as Tag;

    let data = game_data();
    let ids = |tag: Tag| -> Vec<u32> {
        let ids: Vec<u32> = (data.items.of_tag(tag as i32).iter())
            .map(|i| i.id)
            .collect();
        assert!(!ids.is_empty(), "{tag:?}");
        assert!(ids.iter().all(|&id| grantable(data, id)), "{tag:?}");
        ids
    };
    let (weapons, armor) = (ids(Tag::Weapon), ids(Tag::Armor));
    ids(Tag::Inscription);
    for level in [1, 50, 100] {
        for &id in &weapons {
            assert!(equipment::weapon(data, id, level).is_some(), "weapon {id}");
        }
        for &id in &armor {
            assert!(equipment::armor(data, id, level).is_some(), "armor {id}");
        }
    }
}
