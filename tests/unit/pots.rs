//! Pots and leaves (game::pots): the maps of each weekday and the pots standing on them.

use std::collections::{BTreeSet, HashSet};

use bugfield::game::periods::day_number;
use bugfield::game::pots::{maps, of_map, turned};
use bugfield::gamedata::shop::parse_time;

use crate::common::game_data;

const TZ: i64 = 28_800;
const EVERY_MAP: [u32; 7] = [1, 2, 3, 5, 1001, 1002, 1003];

fn day(at: &str) -> i64 {
    day_number(parse_time(at, TZ).unwrap(), TZ)
}

/// (map, its fixed pots, its others), as the game's table has them.
#[test]
fn the_table_gives_each_map_its_pots() {
    let pots = &game_data().pots;
    let count: Vec<_> = (pots.iter())
        .map(|(&map, s)| (map, s.fixed.len(), s.drawn.len()))
        .collect();
    assert_eq!(
        count,
        [
            (1, 3, 17),
            (2, 3, 20),
            (3, 3, 14),
            (4, 3, 20),
            (5, 3, 15),
            (1000, 6, 0),
            (1001, 3, 10),
            (1002, 3, 9),
            (1003, 3, 0),
        ]
    );
    assert_eq!(pots[&3].fixed, [11_103_001, 11_103_002, 11_103_003]);
    assert_eq!(pots[&1002].drawn[0], 11_252_001);
}

#[test]
fn the_maps_go_by_the_weekday() {
    let week: [(&str, &[u32]); 7] = [
        ("2026-11-23", &[1003]),
        ("2026-11-24", &[1]),
        ("2026-11-25", &[3]),
        ("2026-11-26", &[2, 5]),
        ("2026-11-27", &[1, 3]),
        ("2026-11-28", &[1001, 1002]),
        ("2026-11-29", &[1001, 1002]),
    ];
    for (date, due) in week {
        let today = day(&format!("{date} 12:00:00"));
        assert_eq!(maps(today), due, "{date}");
        assert_eq!(maps(today + 7), due, "a week after {date}");
        assert_eq!(maps(today - 70), due, "ten weeks before {date}");
    }
}

#[test]
fn the_maps_change_at_four() {
    assert_eq!(maps(day("2026-11-24 03:59:59")), [1003], "still Monday's");
    assert_eq!(maps(day("2026-11-24 04:00:00")), [1], "Tuesday's");
    assert_eq!(maps(day("2026-11-23 03:59:59")), [1001, 1002], "Sunday's");
}

#[test]
fn a_map_has_its_fixed_pots_and_three_of_the_others() {
    let pots = &game_data().pots;
    let first = day("2026-12-25 12:00:00");
    for today in first..first + 28 {
        for map in EVERY_MAP {
            let here = of_map(pots, map, today);
            if !maps(today).contains(&map) {
                assert_eq!(here, [0u32; 0], "map {map} is not of day {today}");
                continue;
            }
            let spots = &pots[&map];
            let (fixed, drawn) = here.split_at(spots.fixed.len());
            assert_eq!(fixed, spots.fixed, "map {map}");
            assert_eq!(drawn.len(), spots.drawn.len().min(3), "map {map}");
            assert!(drawn.iter().all(|id| spots.drawn.contains(id)));
            let once: HashSet<_> = drawn.iter().collect();
            assert_eq!(once.len(), drawn.len(), "map {map}: a pot drawn twice");
            assert_eq!(here, of_map(pots, map, today), "the same for everyone");
        }
    }
}

#[test]
fn every_pot_is_drawn_sooner_or_later() {
    let pots = &game_data().pots;
    let first = day("2026-12-25 12:00:00");
    for map in EVERY_MAP {
        let seen: BTreeSet<u32> = (first..first + 730)
            .flat_map(|today| of_map(pots, map, today))
            .collect();
        let spots = &pots[&map];
        let all: BTreeSet<u32> = spots.fixed.iter().chain(&spots.drawn).copied().collect();
        assert_eq!(seen, all, "map {map}");
    }
}

#[test]
fn the_draw_changes_with_the_day() {
    let pots = &game_data().pots;
    let first = day("2026-11-28 12:00:00"); // A Saturday
    let weekends = (0..8).flat_map(|week| [first + 7 * week, first + 7 * week + 1]);
    let draws: HashSet<_> = weekends.map(|today| of_map(pots, 1001, today)).collect();
    assert!(draws.len() > 8, "{} draws in 16 days", draws.len());
}

#[test]
fn other_maps_have_none() {
    let pots = &game_data().pots;
    let first = day("2026-12-25 12:00:00");
    for today in first..first + 7 {
        for map in [0, 4, 6, 100, 1000, 9999] {
            assert_eq!(of_map(pots, map, today), [0u32; 0], "map {map}");
        }
    }
}

#[test]
fn only_a_new_day_is_told() {
    let mut seen = None;
    assert!(!turned(&mut seen, 20_000), "the login's own day");
    assert!(!turned(&mut seen, 20_000), "the same day");
    assert!(turned(&mut seen, 20_001), "the day turned");
    assert!(!turned(&mut seen, 20_001), "told once");
    assert!(turned(&mut seen, 20_005), "days later");
}
