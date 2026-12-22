//! Investigations and gaps: the tables (gamedata::investigations).

use bugfield::gamedata::investigations::{Area, Gap};

use crate::common::game_data;

const STARSTONES: u32 = 102;
const STAMINA: u32 = 10;

/// Five areas in three fields: their times, what opens them, what they can give (each item once)
/// and the gap each uncovers by its difficulty. One investigation runs at a time.
#[test]
fn areas_have_their_time_items_and_gap() {
    let area = |id: u32| &game_data().investigations.areas[&id];
    let brief = |a: &Area| (a.seconds, a.scene, a.needs, a.difficulty, a.gap);
    let want = [
        (10101, (600, 1, None, 0, 101)),
        (10102, (1800, 1, None, 0, 101)),
        (10201, (7200, 2, Some(100_001_502), 1, 102)),
        (10202, (14400, 2, Some(100_001_502), 1, 102)),
        (10301, (36000, 3, Some(100_001_503), 2, 103)),
    ];
    assert_eq!(game_data().investigations.areas.len(), want.len());
    for (id, want) in want {
        assert_eq!(brief(area(id)), want, "area {id}");
        assert_eq!(area(id).hurry, (STARSTONES, 1), "area {id}");
    }
    assert_eq!(area(10101).items, [(101, 100), (109, 20)]);
    let items: Vec<u32> = area(10102).items.iter().map(|i| i.0).collect();
    assert_eq!(items, [2070, 10, 2020, 101]);
    assert_eq!(area(10102).items[3], (101, 300));
    assert_eq!(area(10201).items[0], (401, 1), "one dye bottle");
    assert_eq!(game_data().investigations.at_once, 1);
}

/// The gaps: two days to open one, their time, Stamina for the opener and who joins, and reward
/// pools of their own. Who joins takes a tenth off.
#[test]
fn gaps_have_their_time_cost_and_reward() {
    let gap = |id: u32| &game_data().investigations.gaps[&id];
    let brief = |g: &Gap| (g.seconds, g.cost, g.reward(true), g.reward(false));
    let want = [
        (101, (14400, (STAMINA, 20, 10), 3011, 3012)),
        (102, (21600, (STAMINA, 25, 12), 3021, 3022)),
        (103, (28800, (STAMINA, 30, 15), 3031, 3032)),
    ];
    assert_eq!(game_data().investigations.gaps.len(), want.len());
    for (id, want) in want {
        assert_eq!(brief(gap(id)), want, "gap {id}");
        assert_eq!((gap(id).stays, gap(id).hurry), (172_800, (STARSTONES, 10)));
    }
    assert_eq!(game_data().investigations.join_percent, 10);
}
