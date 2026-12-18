//! The daily wishing tasks' draw (game::wishing::draw_slots), with the random choices scripted:
//! per slot a pool among those still open, then a quest of it.

use std::collections::{BTreeMap, BTreeSet};

use bugfield::game::wishing::draw_slots;
use bugfield::gamedata::wishing::SLOTS;

use crate::common::game_data;

/// Pools of the four slots' kinds (521-524) with a few quests each.
fn small() -> BTreeMap<u32, Vec<u32>> {
    BTreeMap::from([
        (521, vec![1, 2]),
        (522, vec![10, 11]),
        (523, vec![20]),
        (524, vec![30, 31]),
    ])
}

/// A pick that always takes this index (the last one when fewer).
fn always(i: usize) -> impl FnMut(usize) -> usize {
    move |n| i.min(n - 1)
}

/// The choices in this order, then the first.
fn script(picks: &[usize]) -> impl FnMut(usize) -> usize + '_ {
    let mut it = picks.iter();
    move |n| it.next().copied().unwrap_or(0).min(n - 1)
}

#[test]
fn each_slot_takes_a_pool_then_a_quest_of_it() {
    let pools = small();
    // Slot 1: 521; slot 2: 522, 523 or 524; slot 3: 523 or 524; slot 4: 522.
    assert_eq!(draw_slots(&pools, |_| true, always(0)), [1, 10, 20, 11]);
    // Slot 2 the last pool (524), slot 3 then the last one open (524, its other quest).
    assert_eq!(draw_slots(&pools, |_| true, always(9)), [2, 31, 30, 11]);
}

#[test]
fn every_pool_of_a_slot_can_be_drawn() {
    let pools = small();
    // Slot 3 picks pool 0 (523) or pool 1 (524) of its two, when both are open.
    let first = draw_slots(&pools, |_| true, script(&[0, 0, 0, 0, 0, 0]));
    let second = draw_slots(&pools, |_| true, script(&[0, 0, 0, 0, 1, 0]));
    assert_eq!((first[2], second[2]), (20, 30));
    // And slot 2 each of its three.
    let slot2: BTreeSet<u32> = (0..3)
        .map(|p| draw_slots(&pools, |_| true, script(&[0, 0, p, 0]))[1])
        .collect();
    assert_eq!(slot2, BTreeSet::from([10, 20, 30]));
}

#[test]
fn a_pool_with_nothing_to_give_is_passed_over() {
    let pools = small();
    // 523's only quest taken by slot 2: slot 3 has only 524 left, whatever the pick.
    let d = draw_slots(&pools, |_| true, script(&[0, 0, 1, 0, 0, 0]));
    assert_eq!(d[1], 20, "slot 2 took 523's quest");
    assert_eq!(d[2] / 10, 3, "slot 3 from 524: {d:?}");
    // A quest not offered is never drawn, and its pool is closed if nothing else is left.
    let d = draw_slots(&pools, |q| q != 20, always(0));
    assert!(!d.contains(&20), "{d:?}");
    assert_eq!(d[2] / 10, 3, "slot 3 only from 524: {d:?}");
}

#[test]
fn a_slot_with_no_open_pool_stays_empty() {
    let pools = BTreeMap::from([(521, vec![1])]);
    assert_eq!(draw_slots(&pools, |_| true, always(0)), [1, 0, 0, 0]);
    assert_eq!(draw_slots(&small(), |_| false, always(0)), [0; 4]);
    // Slot 4's only pool (522) emptied by slot 2: nothing for slot 4.
    let pools = BTreeMap::from([(521, vec![1]), (522, vec![10]), (524, vec![30])]);
    assert_eq!(
        draw_slots(&pools, |_| true, script(&[0, 0, 0, 0, 0, 0])),
        [1, 10, 30, 0]
    );
}

#[test]
fn the_four_are_always_different() {
    let pools = small();
    for p in 0..4 {
        let d = draw_slots(&pools, |_| true, always(p));
        let set: BTreeSet<u32> = d.iter().copied().filter(|q| *q != 0).collect();
        assert_eq!(set.len(), d.iter().filter(|q| **q != 0).count(), "{d:?}");
    }
}

/// With the game's own pools: every choice draws each slot from its pools, and slots 2 and 3
/// reach every pool they have.
#[test]
fn the_games_pools_fill_each_slot_from_its_own() {
    let pools = &game_data().wishing.pools;
    let mut seen: [BTreeSet<u32>; 4] = Default::default();
    for a in 0..3 {
        for b in 0..2 {
            let d = draw_slots(pools, |_| true, script(&[0, 0, a, 0, b, 0, 0, 0]));
            for (slot, q) in d.iter().enumerate() {
                let pool = q / 1000;
                assert!(SLOTS[slot].contains(&pool), "slot {}: {q}", slot + 1);
                seen[slot].insert(pool);
            }
        }
    }
    assert_eq!(
        seen.map(|s| s.into_iter().collect::<Vec<_>>()),
        [vec![521], vec![522, 523, 524], vec![523, 524], vec![522]]
    );
}
