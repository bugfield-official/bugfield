//! New weapons and armor: a level in the band of the asked level, rolls of 1-100, random
//! properties by quality (gamedata::equipment).

use bugfield::game::equipment;
use bugfield::gamedata::equipment::{ARMOR_MAIN, band, weapon_random_count};

use crate::common::game_data;

const BAGUETTE: u32 = 1_101_305; // Quality 2: no random properties
const QUALITY_4: u32 = 1_104_501; // Rolls three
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
            let n = w.random_property.len();
            assert!(weapon_random_count(data.items.quality(id)).contains(&n));
            let mut kinds: Vec<i32> = w.random_property.iter().map(|p| p.property_type).collect();
            kinds.sort_unstable();
            kinds.dedup();
            assert_eq!(kinds.len(), n, "distinct kinds");
            assert!(w.random_property.iter().all(|p| {
                data.equipment.weapon_random.contains(&p.property_type)
                    && (1..=100).contains(&p.value)
            }));
            assert_eq!((w.weapon_id, w.star, w.instance_id), (id, 1, 0));
        }
    }
    assert_eq!(weapon_random_count(4), 2..=3);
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

#[test]
fn armor_rolls_a_main_property_and_no_random_ones() {
    let data = game_data();
    for level in [1, 55, 100] {
        let a = equipment::armor(data, ARMOR, level).unwrap();
        let (index, levels) = band(data.equipment.armor_bands(ARMOR).unwrap(), level).unwrap();
        assert_eq!(a.property_index, index);
        assert!(levels.contains(&a.level));
        assert!(ARMOR_MAIN.contains(&a.main_property_type));
        assert!((1..=100).contains(&a.main_property_val));
        assert!(a.random_property.is_empty(), "they come with strengthening");
    }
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
