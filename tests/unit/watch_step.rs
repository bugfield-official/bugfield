//! Watch Step's missions: what a round adds to a player's tally, what the missions read from it,
//! and when a player fell through a Crumble Block.

use std::collections::HashMap;

use bugfield::game::watch_step::{BLOCK, HEIGHT, Round, Stood, Tally, is_block, kind};
use bugfield::gamedata::quests::Condition;

const ME: u32 = 1;
const B: u32 = 2;
const C: u32 = 3;

/// A round of the three on `map`: who fell when (ms), and how long the play lasted.
fn round(map: u32, fell: &[(u32, i64)], ended: i64) -> Round {
    Round {
        map,
        stars: 0,
        leader: B,
        players: vec![ME, B, C],
        fell: fell.iter().copied().collect::<HashMap<_, _>>(),
        ended,
    }
}

fn count(t: &Tally, kind: u32, over: u32) -> u32 {
    let c = Condition {
        id: 0,
        kind,
        params: vec![over],
        count: 1,
    };
    t.count(&c).expect("a mission's kind")
}

/// The tally after these rounds, all on one day as one character.
fn after(rounds: &[Round]) -> Tally {
    let mut t = Tally::default();
    for r in rounds {
        t.add(r, ME, 100, 401_001, false);
    }
    t
}

#[test]
fn nothing_is_counted_before_the_first_round() {
    let t = Tally::default();
    for k in (kind::DAYS..=kind::HUG_SLAM).filter(|&k| k != kind::BLOCKS_PLACED) {
        assert_eq!(count(&t, k, 20), 0, "kind {k}");
    }
}

#[test]
fn a_round_is_played_on_a_map_for_a_time() {
    let t = after(&[
        round(1, &[(ME, 25_900)], 60_000),
        round(1, &[(B, 5_000), (C, 6_000)], 6_000),
        round(2, &[(B, 3_000)], 40_000),
    ]);
    assert_eq!(count(&t, kind::ROUNDS, 0), 3);
    assert_eq!(count(&t, kind::LONGEST, 0), 40, "standing at the end");
    assert_eq!(count(&t, kind::TIME, 0), 25 + 6 + 40);
    assert_eq!(count(&t, kind::MAPS, 0), 2);
    assert_eq!(count(&t, kind::MAP_AGAIN, 0), 1);
    assert_eq!(count(&t, kind::STAY_ROUNDS, 25), 2);
    assert_eq!(count(&t, kind::STAY_ROUNDS, 26), 1);
    assert_eq!(count(&t, kind::STAY_MAPS, 25), 2);
    assert_eq!(count(&t, kind::STAY_MAPS, 30), 1);
    assert_eq!(
        count(&t, kind::COLOR_CHANGES, 0),
        2 + 1,
        "at 30 and 60 seconds"
    );
}

#[test]
fn a_fall_is_first_early_or_together_with_another() {
    let first = after(&[round(1, &[(ME, 14_999), (B, 17_000)], 30_000)]);
    assert_eq!(count(&first, kind::FALLS, 0), 1);
    assert_eq!(count(&first, kind::FIRST_TO_FALL, 0), 1);
    assert_eq!(count(&first, kind::NOT_FIRST, 0), 0);
    assert_eq!(count(&first, kind::EARLY_FALLS, 15), 1);
    assert_eq!(count(&first, kind::FALLS_TOGETHER, 2), 0, "2.001 s apart");
    assert_eq!(count(&first, kind::OUTLASTED, 0), 0);
    assert_eq!(
        count(&first, kind::LAST_STANDING, 0),
        0,
        "two lasted longer"
    );

    let second = after(&[round(1, &[(ME, 15_000), (B, 13_000)], 30_000)]);
    assert_eq!(count(&second, kind::FIRST_TO_FALL, 0), 0);
    assert_eq!(count(&second, kind::NOT_FIRST, 0), 1);
    assert_eq!(count(&second, kind::EARLY_FALLS, 15), 0, "not within them");
    assert_eq!(count(&second, kind::FALLS_TOGETHER, 2), 1, "2 s apart");
    assert_eq!(count(&second, kind::OUTLASTED, 0), 1);
    assert_eq!(count(&second, kind::LAST_STANDING, 0), 1);
}

#[test]
fn two_who_fall_at_once_are_both_the_first() {
    let t = after(&[round(1, &[(ME, 9_000), (B, 9_000)], 9_000)]);
    assert_eq!(count(&t, kind::FIRST_TO_FALL, 0), 1);
    assert_eq!(count(&t, kind::NOT_FIRST, 0), 0);
    assert_eq!(count(&t, kind::FALLS_TOGETHER, 2), 1);
    assert_eq!(count(&t, kind::OUTLASTED, 0), 0);
}

#[test]
fn who_stays_to_the_end_outlasts_all_who_fell() {
    let t = after(&[round(1, &[(B, 10_000), (C, 20_000)], 20_000)]);
    assert_eq!(count(&t, kind::FALLS, 0), 0);
    assert_eq!(count(&t, kind::OUTLASTED, 0), 1, "C fell as it ended");
    assert_eq!(count(&t, kind::NOT_FIRST, 0), 1);
    assert_eq!(count(&t, kind::LAST_STANDING, 0), 1);
    let nobody = after(&[round(1, &[], 120_000)]);
    assert_eq!(
        count(&nobody, kind::NOT_FIRST, 0),
        0,
        "nobody was the first"
    );
    assert_eq!(count(&nobody, kind::LAST_STANDING, 0), 1, "they share it");
}

/// Someone who fell and left is no longer in the room, and still was outlasted.
#[test]
fn who_left_after_falling_counts() {
    let mut r = round(1, &[(C, 4_000), (ME, 5_000)], 9_000);
    r.players = vec![ME, B];
    let t = after(&[r]);
    assert_eq!(count(&t, kind::OUTLASTED, 0), 1);
    assert_eq!(count(&t, kind::FALLS_TOGETHER, 2), 1);
}

/// Who lasted longer did so whether they stay for the results or not.
#[test]
fn who_left_after_lasting_longer_counts() {
    let last_standing = |fell: &[(u32, i64)], players: &[u32]| {
        let mut r = round(1, fell, 9_000);
        r.players = players.to_vec();
        count(&after(&[r]), kind::LAST_STANDING, 0)
    };
    let fell = [(ME, 5_000), (B, 8_000), (C, 9_000)];
    assert_eq!(last_standing(&fell, &[ME, B, C]), 0, "both lasted longer");
    assert_eq!(last_standing(&fell, &[ME]), 0, "and left");
    assert_eq!(
        last_standing(&fell[..2], &[ME, C]),
        0,
        "one left, one stands"
    );
    assert_eq!(last_standing(&fell[..2], &[ME]), 1, "one of the last two");
}

#[test]
fn stars_are_added_up_and_counted_by_round() {
    let with = |stars| Round {
        stars,
        ..round(1, &[], 1_000)
    };
    let t = after(&[with(0), with(1), with(2), with(3), with(3)]);
    assert_eq!(count(&t, kind::STARS, 0), 9);
    assert_eq!(count(&t, kind::STAR_ROUNDS, 2), 3);
    assert_eq!(count(&t, kind::STAR_ROUNDS, 1), 4);
}

#[test]
fn days_characters_friends_and_the_leader() {
    let mut t = Tally::default();
    let mine = Round {
        leader: ME,
        ..round(1, &[], 1_000)
    };
    t.add(&mine, ME, 7, 401_001, true);
    t.add(&round(1, &[], 1_000), ME, 7, 401_002, false);
    t.add(&round(1, &[], 1_000), ME, 9, 401_001, true);
    assert_eq!(count(&t, kind::DAYS, 0), 2);
    assert_eq!(count(&t, kind::CHARACTERS, 0), 2);
    assert_eq!(count(&t, kind::WITH_FRIEND, 0), 2);
    assert_eq!(count(&t, kind::LED, 0), 1);
}

/// The longest row stays when the party changes; the order in the room does not matter.
#[test]
fn rounds_in_a_row_with_the_same_party() {
    let of = |players: &[u32]| Round {
        players: players.to_vec(),
        ..round(1, &[], 1_000)
    };
    let t = after(&[
        of(&[ME, B, C]),
        of(&[C, ME, B]),
        of(&[ME, B, 9]),
        of(&[ME, B, C]),
    ]);
    assert_eq!(count(&t, kind::SAME_PARTY, 0), 2);
}

#[test]
fn every_color_is_a_crumble_block() {
    assert!(is_block(BLOCK) && is_block(5_049_006) && is_block(5_049_063));
    assert!(!is_block(5_040_007) && !is_block(5_049_002) && !is_block(5_049_064));
}

const FOOT: (i32, i32, i32) = (1000, 50, -300);
const TOP: i32 = 50 + HEIGHT;

/// A player's steps over a block: whether they fell through it at each (place, ms).
fn steps(over: &[((i32, i32, i32), i64)]) -> Vec<bool> {
    let mut stood = Stood::default();
    (over.iter())
        .map(|&(at, now)| stood.moved(at, now, [(0, 0, 0), FOOT].into_iter()))
        .collect()
}

#[test]
fn falling_through_a_block_counts_once() {
    let fell = steps(&[
        ((1020, TOP + 10, -310), 1_000), // on it
        ((1020, TOP - 20, -310), 1_700), // it gives way
        ((1020, 60, -310), 2_000),
        ((1020, 50, -310), 2_250), // lying there
    ]);
    assert_eq!(fell, [false, false, true, false]);
}

#[test]
fn stepping_down_beside_a_block_or_much_later_is_no_fall() {
    let on = ((1020, TOP, -310), 1_000);
    for (then, why) in [
        (((1100, 50, -310), 1_400), "jumped off to the side"),
        (((1020, 50, -310), 4_100), "another way down"),
    ] {
        assert_eq!(steps(&[on, then]), [false, false], "{why}");
    }
    assert_eq!(steps(&[((1020, 50, -310), 1_000)]), [false], "never on it");
}

#[test]
fn a_block_taken_away_under_the_player_is_forgotten() {
    let mut stood = Stood::default();
    assert!(!stood.moved((1020, TOP, -310), 1_000, [FOOT].into_iter()));
    assert!(stood.moved((1020, 50, -310), 1_500, std::iter::empty()));
    assert!(!stood.moved((1020, TOP, -310), 2_000, std::iter::empty()));
    assert!(!stood.moved((1020, 50, -310), 2_500, std::iter::empty()));
}
