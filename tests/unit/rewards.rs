//! Reward pools as the game's tables give them (gamedata::items): each item pool group of a
//! pool is one draw of one of its items.

use std::collections::HashSet;

use crate::common::game_data;

const DRAWS: usize = 300;

/// Every item may be drawn.
fn any(_: u32) -> bool {
    true
}

/// Every item a group holds at any level.
fn group_ids(group: u32) -> HashSet<u32> {
    let items = &game_data().items;
    (items.reward_items[&group].iter())
        .map(|i| i.item_id)
        .collect()
}

/// An Aberrant Field's normal chest pool (3010151): one group of 180 armor pieces gives one of
/// them, and not always the same one.
#[test]
fn a_group_of_many_items_gives_one_of_them() {
    let items = &game_data().items;
    let armor = group_ids(1_020_002);
    assert_eq!(armor.len(), 180);
    let mut seen = HashSet::new();
    for _ in 0..DRAWS {
        let gains = items.roll_reward(3_010_151, 1, 0, &any);
        let [(id, n)] = gains[..] else {
            panic!("one item: {gains:?}");
        };
        assert!(armor.contains(&id), "{id}");
        assert_eq!(n, 1);
        seen.insert(id);
    }
    assert!(seen.len() > 1, "drawn at random");
}

/// The boss chest pool (3010121) lists the weapon group twice and the armor group three times:
/// 750 gold, a skill manual, a Recruit Ticket, 2 weapons, 3 armor pieces and one of two foods.
#[test]
fn a_group_listed_again_is_drawn_again() {
    let items = &game_data().items;
    let (weapons, armor, foods) = (
        group_ids(1_010_103),
        group_ids(1_020_002),
        group_ids(1_000_082),
    );
    assert_eq!(foods, HashSet::from([6027, 6028]));
    for _ in 0..DRAWS {
        let gains = items.roll_reward(3_010_121, 1, 0, &any);
        assert_eq!(gains.len(), 9, "{gains:?}");
        assert_eq!(gains[..3], [(101, 750), (1010, 1), (104, 1)]);
        assert!(
            gains[3..5]
                .iter()
                .all(|(id, n)| weapons.contains(id) && *n == 1)
        );
        assert!(
            gains[5..8]
                .iter()
                .all(|(id, n)| armor.contains(id) && *n == 1)
        );
        let (food, n) = gains[8];
        let counts = if food == 6027 { 3..=5 } else { 1..=2 };
        assert!(foods.contains(&food) && counts.contains(&n), "{food} x{n}");
    }
}

/// A group of one item gives it at a count between its min and max (a Sequence Field box: 13-15
/// EXP books and 300 player EXP).
#[test]
fn a_one_item_group_gives_it_at_a_count_in_its_range() {
    let items = &game_data().items;
    let mut counts = HashSet::new();
    for _ in 0..DRAWS {
        let gains = items.roll_reward(4_010_007, 1, 0, &any);
        let [(192, books), (1, 300)] = gains[..] else {
            panic!("{gains:?}");
        };
        assert!((13..=15).contains(&books), "{books}");
        counts.insert(books);
    }
    assert_eq!(counts, HashSet::from([13, 14, 15]), "every count drawn");
}

/// Only the items for the player's level are drawn (group 1000011: the small EXP book 190 at
/// 1-2 to level 10, 2-5 at levels 26-30, never past 30; books 191 and 192 at every level).
#[test]
fn a_group_draws_only_the_items_for_the_players_level() {
    let items = &game_data().items;
    let book_190 = |level| {
        let counts: HashSet<i64> = (0..DRAWS * 2)
            .filter_map(|_| items.roll_group(1_000_011, level, &any))
            .filter(|(id, _)| *id == 190)
            .map(|(_, n)| n)
            .collect();
        counts
    };
    assert!(book_190(3).iter().all(|n| (1..=2).contains(n)));
    assert!(book_190(30).iter().all(|n| (2..=5).contains(n)));
    assert!(!book_190(30).is_empty());
    assert!(book_190(31).is_empty(), "no 190 past level 30");
    for _ in 0..DRAWS {
        let (id, _) = items.roll_group(1_000_011, 31, &any).unwrap();
        assert!([191, 192].contains(&id), "{id}");
    }
}

/// A group with no item for the level, or no such group, gives nothing.
#[test]
fn nothing_fits_nothing_is_drawn() {
    let items = &game_data().items;
    assert_eq!(
        items.roll_group(1_000_011, 0, &any),
        None,
        "every item from level 1"
    );
    assert_eq!(items.roll_group(12_345_678, 1, &any), None);
    assert!(items.roll_reward(3_010_121, 0, 0, &any).is_empty());
    assert!(items.roll_reward(12_345_678, 1, 0, &any).is_empty());
}

/// "Permanent Recruitment SSR Random Chest" (6000090): one of its five characters.
#[test]
fn a_random_chest_gives_one_of_its_list() {
    let items = &game_data().items;
    let list = HashSet::from([101_002, 302_002, 401_001, 402_003, 403_001]);
    assert_eq!(group_ids(6_000_090), list);
    let mut seen = HashSet::new();
    for _ in 0..DRAWS {
        let gains = items.roll_reward(6_000_090, 1, 0, &any);
        let [(id, 1)] = gains[..] else {
            panic!("{gains:?}");
        };
        assert!(list.contains(&id));
        seen.insert(id);
    }
    assert_eq!(seen, list, "each can be drawn");
}

/// A draw picks only among the items allowed for the player: the boss chest's weapon group
/// (1010103, mostly locked weapons) with the locked ones left out never gives one, and still
/// gives a spread of the others.
#[test]
fn a_draw_picks_only_among_the_allowed_items() {
    let data = game_data();
    let (items, locks) = (&data.items, &data.weapon_locks);
    let open = |i: u32| locks.family(i).is_none();
    let group: HashSet<u32> = group_ids(1_010_103);
    let locked = group.iter().filter(|&&i| !open(i)).count();
    assert!(locked > group.len() / 2, "{locked} of {}", group.len());
    let mut seen = HashSet::new();
    for _ in 0..DRAWS {
        let (id, _) = items.roll_group(1_010_103, 1, &open).unwrap();
        assert!(open(id), "{id} is locked");
        seen.insert(id);
    }
    assert!(seen.len() > 1);
    let any_locked = (0..DRAWS)
        .filter_map(|_| items.roll_group(1_010_103, 1, &any))
        .any(|(id, _)| !open(id));
    assert!(any_locked, "with nothing left out, locked ones are drawn");
}

/// A group whose items are all left out gives nothing; the reward's other groups still draw
/// (the boss chest pool without its weapon and armor groups: gold, manual, ticket, food).
#[test]
fn a_group_with_nothing_allowed_gives_nothing() {
    let items = &game_data().items;
    assert_eq!(
        items.roll_group(1_000_082, 1, &|_| false),
        None,
        "6027 and 6028 left out"
    );

    let gear: HashSet<u32> = group_ids(1_010_103)
        .union(&group_ids(1_020_002))
        .copied()
        .collect();
    let gains = items.roll_reward(3_010_121, 1, 0, &|i| !gear.contains(&i));
    let ids: Vec<u32> = gains.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids.len(), 4, "{gains:?}");
    assert_eq!(ids[..3], [101, 1010, 104]);
}

/// A group of one item is no draw: it gives that item even when it is locked (a hidden chest's
/// own weapon: pool 3000001, Big Baguette; group 1010001, a locked weapon alone).
#[test]
fn a_lone_item_is_given_whatever_is_left_out() {
    let data = game_data();
    let items = &data.items;
    let nothing = |_: u32| false;
    assert_eq!(
        items.roll_reward(3_000_001, 1, 0, &nothing),
        [(1_101_305, 1)]
    );
    let lone = group_ids(1_010_001);
    let weapon = *lone.iter().next().unwrap();
    assert_eq!(lone.len(), 1);
    assert!(
        data.weapon_locks.family(weapon).is_some(),
        "a locked weapon"
    );
    assert_eq!(items.roll_group(1_010_001, 1, &nothing), Some((weapon, 1)));
    // One item at several level tiers is one item too (the fields' gold group).
    assert!(items.roll_group(1_000_001, 30, &nothing).is_some());
}

/// An item left out moves its share to the group's others: the food group (6027 or 6028)
/// without 6027 always gives 6028.
#[test]
fn what_is_left_out_leaves_the_others() {
    let items = &game_data().items;
    for _ in 0..DRAWS {
        let (id, _) = items.roll_group(1_000_082, 1, &|i| i != 6027).unwrap();
        assert_eq!(id, 6028);
    }
}
