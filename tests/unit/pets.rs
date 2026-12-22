//! Pets: the tables (gamedata::pets) and the chance to catch (game::pets).

use std::collections::HashSet;

use bugfield::config::PetSettings;
use bugfield::game::pets::chance;
use bugfield::gamedata::pets::{Tower, tower};
use bugfield::proto::pb::EBagItemTag;
use bugfield::proto::pb::ESeasonType as Season;

use crate::common::game_data;

const DAY: i64 = 86_400;
/// Monday 2026-11-23, 00:00 UTC.
const MONDAY: i64 = 1_795_392_000;

/// Every item of the catchers' bag tab is a tower, each a kind of its own.
#[test]
fn every_catcher_is_a_tower() {
    let items = game_data().items.of_tag(EBagItemTag::Catcher as i32);
    let kinds: Vec<Tower> = items.iter().filter_map(|i| tower(i.id)).collect();
    assert_eq!((items.len(), kinds.len()), (7, 7));
    for (at, kind) in kinds.iter().enumerate() {
        assert!(!kinds[..at].contains(kind), "{kind:?} twice");
    }
    assert_eq!(
        (tower(0), tower(200_100_000), tower(200_100_008)),
        (None, None, None)
    );
}

#[test]
fn the_season_is_the_weekday() {
    use Season::{Autumn, Spring, Summer, Winter};
    let pets = &game_data().pets;
    let week = [Spring, Spring, Summer, Summer, Autumn, Winter, Winter];
    for (day, season) in (0..).zip(week) {
        for at in [0, DAY / 2, DAY - 1] {
            assert_eq!(pets.season(MONDAY + day * DAY + at, 0), season, "day {day}");
        }
    }
    assert_eq!(pets.season(MONDAY - 1, 0), Winter, "Sunday's last second");
    assert_eq!(
        pets.season(MONDAY - 1, 8 * 3600),
        Spring,
        "Monday on the server's clock"
    );
}

#[test]
fn thirteen_pets_can_be_caught() {
    let pets = &game_data().pets;
    let caught: HashSet<u32> = (0..10_000).filter_map(|m| pets.of_monster(m)).collect();
    assert_eq!(caught.len(), 13);
    assert_eq!(pets.of_monster(1205), Some(200_001_205));
    assert_eq!((pets.of_monster(1001), pets.of_monster(0)), (None, None));
    for pet in caught {
        let gives = pets.materials(pet);
        assert!((2..=4).contains(&gives.len()), "pet {pet}: {gives:?}");
        assert!(gives.iter().all(|m| m.count == (1..=4)), "pet {pet}");
        let known = |id| game_data().items.item(id).is_some();
        assert!(gives.iter().all(|m| known(m.item_id)), "pet {pet}");
    }
    assert!(
        pets.materials(200_002_051).is_empty(),
        "a pet whose row says 0"
    );
    assert!(pets.materials(0).is_empty());
}

/// A better grade has a stat more, and higher values; a pet's stats are all different.
#[test]
fn a_grade_sets_the_stats() {
    let pets = &game_data().pets;
    assert_eq!(
        pets.grades,
        [100_000, 100_010, 100_020, 100_030, 100_040, 100_050]
    );
    let want = [
        (6, 33..=40),
        (5, 25..=32),
        (4, 17..=24),
        (3, 9..=16),
        (2, 1..=8),
        (1, 1..=8),
    ];
    for (place, (count, values)) in want.into_iter().enumerate() {
        assert_eq!(pets.grade_stats(place), (count, values.clone()));
        for _ in 0..200 {
            let stats = pets.roll_stats(place);
            let kinds: HashSet<i32> = stats.iter().map(|s| s.attr).collect();
            assert_eq!((stats.len(), kinds.len()), (count, count));
            assert!(stats.iter().all(|s| values.contains(&s.value)));
        }
    }
}

#[test]
fn the_chance_rises_as_the_health_falls() {
    let odds = PetSettings::default();
    let spring = Tower::Seasonal(Season::Spring);
    for (tower, in_season, full, half, none) in [
        (Tower::Basic, false, 10.0, 25.0, 40.0),
        (spring, true, 30.0, 55.0, 80.0),
        (spring, false, 10.0, 25.0, 40.0),
        (Tower::Standard, false, 25.0, 47.5, 70.0),
        (Tower::Quantum, false, 100.0, 100.0, 100.0),
    ] {
        let at = |left| chance(&odds, tower, in_season, left);
        assert_eq!((at(1.0), at(0.5), at(0.0)), (full, half, none), "{tower:?}");
        assert_eq!(
            (at(2.0), at(-1.0)),
            (full, none),
            "{tower:?}: kept in bounds"
        );
    }
}
