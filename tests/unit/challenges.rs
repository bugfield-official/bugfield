//! Field challenges as the game's tables give them (gamedata::challenges).

use bugfield::gamedata::challenges::{FIRST_CHEST_BOX, FIRST_REWARD, REPEAT_CHEST_BOX};

use crate::common::game_data;

/// Every challenge with its field and limits; one is in no field.
#[test]
fn the_tables_challenges() {
    let c = &game_data().challenges;
    assert_eq!(c.len(), 94);
    let speed = c.get(100_001).unwrap();
    assert_eq!(
        (speed.scene, speed.star_ms),
        (Some(1), [90_000, 40_000, 35_000])
    );
    assert_eq!(c.scene_of(252_003), Some(1002));
    assert_eq!(c.scene_of(999_900_001), None, "in no field");
    assert!(c.get(12_345).is_none());
    assert_eq!(c.chests_a_day, 10, "RiddleTreasureLimitCountEveryDay");
    assert_eq!((FIRST_CHEST_BOX, REPEAT_CHEST_BOX), (1002, 2002));
}

/// A first finish's reward: 175 player EXP and 10 Starstones, whatever the player's level and
/// world level.
#[test]
fn a_first_finishs_reward_is_the_same_at_any_level() {
    let items = &game_data().items;
    for level in [1, 10, 50, 100] {
        for world in [0, 5] {
            assert_eq!(
                items.roll_reward(FIRST_REWARD, level, world, &|_| true),
                [(1, 175), (102, 10)],
                "level {level}, world level {world}"
            );
        }
    }
}

/// A star for each limit a time is within; a time on a limit is within it.
#[test]
fn stars_are_the_limits_a_time_is_within() {
    let c = &game_data().challenges;
    let speed = c.get(100_001).unwrap();
    for (ms, stars) in [
        (1, 3),
        (35_000, 3),
        (35_001, 2),
        (40_000, 2),
        (40_001, 1),
        (90_000, 1),
        (90_001, 0),
    ] {
        assert_eq!(speed.stars(ms), stars, "{ms} ms");
    }
    // 36546 ms in 252003 (90 / 60 / 35 s) is two stars.
    assert_eq!(c.get(252_003).unwrap().stars(36_546), 2);
}
