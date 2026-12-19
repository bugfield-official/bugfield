//! What a chest gives (gamedata::chests): the gold of a field chest follows the player level's
//! tier and the world level's 25% steps.

use bugfield::gamedata::chests::{self, DROP_BOX};

use crate::common::game_data;

/// Scene 1's first field chest pool (its gold group is every field chest's).
const FIELD_POOL: u32 = 1_012_010;

fn gold(level: u32, world_level: u32) -> i64 {
    let items = &game_data().items;
    let got = chests::roll(items, FIELD_POOL, level, world_level, |_| true, &|_| true);
    got.iter().find(|(id, _)| *id == 101).map_or(0, |(_, n)| *n)
}

#[test]
fn field_chest_gold_follows_player_and_world_level() {
    let cases = [
        (1, 0, 10),  // Levels 1-10
        (12, 0, 20), // 11-15
        (18, 0, 30), // 16-20
        (30, 0, 40), // 21+
        (45, 1, 50), // World level 1: 25% more
        (50, 2, 60),
        (60, 3, 70),
        (70, 4, 80),
        (50, 5, 90), // World level 5: 125% more
    ];
    for (level, world, want) in cases {
        assert_eq!(gold(level, world), want, "level {level}, world {world}");
    }
}

/// A chest an encounter drops holds what its map's field chests hold, on event maps as on
/// fields.
#[test]
fn a_dropped_chest_has_its_maps_pool_on_every_map_with_encounters() {
    let items = &game_data().items;
    for (scene, field_chest) in [
        (1, 10_101),
        (2, 10_201),
        (3, 10_301),
        (5, 10_501),
        (1001, 15_101),
        (1002, 15_201),
    ] {
        let pools = chests::pools(items, DROP_BOX, scene);
        assert_eq!(pools.len(), 1, "map {scene}");
        assert_eq!(
            pools,
            chests::pools(items, field_chest, scene),
            "map {scene}"
        );
        let got = chests::roll(items, pools[0], 50, 0, |_| true, &|_| true);
        assert!(!got.is_empty(), "map {scene}");
    }
}

#[test]
fn tutorial_chests_give_gold_then_starstones() {
    let items = &game_data().items;
    for (chest, want) in [(30_001, (101, 10)), (30_002, (102, 10))] {
        let pools = chests::pools(items, chest, 100);
        assert_eq!(pools.len(), 1, "chest {chest}");
        let got = chests::roll(items, pools[0], 1, 0, |_| true, &|_| true);
        assert_eq!(got, [want], "chest {chest}");
    }
}

/// A field chest's pool built for the test: gold, then a group of items 900 and 902, then one
/// holding 900 and 901.
fn chest_with_a_locked_group() -> bugfield::gamedata::items::Items {
    use bugfield::gamedata::items::{Items, RewardItem};
    let one = |item_id| RewardItem {
        item_id,
        min: 1,
        max: 1,
        min_level: 1,
        max_level: 100,
    };
    let mut items = Items::default();
    items.reward_pools.insert(77, vec![1, 2, 3]);
    items.reward_items.insert(
        1,
        vec![RewardItem {
            min: 10,
            max: 10,
            ..one(101)
        }],
    );
    items.reward_items.insert(2, vec![one(900), one(902)]);
    items.reward_items.insert(3, vec![one(900), one(901)]);
    items
}

/// With items 900 and 902 left out, a field chest draws its extra group only among groups that
/// still hold something (never the 900/902 one) and from it only 901; a big chest's 900/902 group
/// gives nothing.
#[test]
fn a_chest_skips_groups_with_nothing_allowed() {
    let items = chest_with_a_locked_group();
    let allowed = |i: u32| i != 900 && i != 902;
    for _ in 0..200 {
        let got = chests::roll(&items, 77, 1, 0, |_| true, &allowed);
        assert_eq!(got, [(101, 10), (901, 1)]);
        assert_eq!(
            chests::fixed(&items, 77, 1, 0, |_| true, &allowed),
            [(101, 10), (901, 1)]
        );
    }
    let open = |_: u32| true;
    let drawn: std::collections::HashSet<u32> = (0..200)
        .flat_map(|_| chests::roll(&items, 77, 1, 0, |_| true, &open))
        .map(|(id, _)| id)
        .collect();
    assert!(drawn.contains(&900), "with nothing left out: {drawn:?}");
}
