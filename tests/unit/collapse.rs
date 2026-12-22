//! game::game_hall::collapse: the rounds, who is out, the points, the ranking and the stars; and
//! the room that plays it.

use bugfield::game::game_hall::collapse::{Collapse, REST_MS, ROUNDS, SETUP_MS, Score};
use bugfield::game::game_hall::room::{COUNTDOWN_MS, Phase, Room};
use bugfield::gamedata::game_hall::{COLLAPSE, Floor, Map};

use crate::common::game_data;

const FLOOR: Floor = Floor {
    x: 2000,
    z: 4000,
    lowest: 900,
    reach: 1000,
};
const ON: (i32, i32, i32) = (2000, 1000, 4000);
const FALLEN: (i32, i32, i32) = (2000, 850, 4000);
/// A round of the 60 s maps: 3 s, 9 s of play, 3 s.
const ROUND: i64 = 15_000;
const PLAY: i64 = 9_000;

fn floor(players: &[u32]) -> Collapse {
    Collapse::new(FLOOR, 60, players)
}

fn score(c: &Collapse, player: u32) -> (u32, i64) {
    let Score { rounds, stayed_ms } = c.ranking(&[player])[0].1;
    (rounds, stayed_ms)
}

#[test]
fn both_maps_are_played_by_three_to_sixteen() {
    let hall = &game_data().game_hall;
    let sub = hall.sub_mode(1006, 100_601).unwrap();
    assert_eq!(
        (sub.play_mode, sub.min_players, sub.max_players, sub.cost),
        (COLLAPSE, 3, 16, Some((117, 1)))
    );
    assert_eq!(sub.maps, [10_060_101, 10_060_102]);
    for id in &sub.maps {
        let map = hall.map(*id).unwrap();
        assert_eq!((map.time_limit_s, map.pieces), (60, 100));
        assert_eq!(map.stars, [1, 50, 80], "percent of the points");
        assert_eq!(map.floor, Some(FLOOR));
    }
}

#[test]
fn a_floor_ends_at_its_sides_and_below() {
    for (at, on) in [
        (ON, true),
        ((1000, 900, 3000), true),
        ((3000, 900, 5000), true),
        ((2000, 5000, 4000), true), // Jumping
        ((2000, 899, 4000), false),
        ((999, 1000, 4000), false),
        ((3001, 1000, 4000), false),
        ((2000, 1000, 2999), false),
        ((2000, 1000, 5001), false),
        ((473, 994, 8958), false), // The place beside it
    ] {
        assert_eq!(FLOOR.holds(at), on, "{at:?}");
    }
}

#[test]
fn the_plays_share_the_time_left_beside_countdowns_and_rests() {
    for (limit_s, play_ms) in [
        (60, 9_000),
        (44, 5_000),
        (43, 5_000), // The shortest
        (0, 5_000),
        (264, 60_000),
        (600, 60_000), // The longest
    ] {
        assert_eq!(Collapse::new(FLOOR, limit_s, &[1]).play_ms(), play_ms);
    }
    assert_eq!(SETUP_MS + PLAY + REST_MS, ROUND);
    assert_eq!(i64::from(ROUNDS) * ROUND, 60_000, "the whole match");
}

#[test]
fn only_a_play_puts_someone_out() {
    for (at_ms, out) in [
        (0, false),
        (2_999, false),
        (3_000, true),
        (11_999, true),
        (12_000, false),
        (14_999, false),
        (18_000, true),
        (56_999, true),
        (57_000, false),
        (63_000, false), // After the last round
        (-1, false),
    ] {
        let mut c = floor(&[1, 2, 3]);
        assert_eq!(c.seen(&[1, 2, 3], 1, FALLEN, at_ms), out, "at {at_ms} ms");
    }
}

#[test]
fn on_the_floor_nobody_is_out() {
    let mut c = floor(&[1, 2, 3]);
    assert!(!c.seen(&[1, 2, 3], 1, ON, 5_000));
    c.count(&[1, 2, 3], 12_000);
    assert_eq!(score(&c, 1), (1, PLAY));
}

#[test]
fn a_fall_counts_once_a_round_and_the_next_round_is_open_again() {
    let all = [1, 2, 3];
    let mut c = floor(&all);
    assert!(c.fell(&all, 1, 5_000));
    assert!(!c.fell(&all, 1, 5_100), "out already");
    assert!(!c.seen(&all, 1, FALLEN, 9_000), "out already");
    c.count(&all, 12_000);
    assert_eq!(score(&c, 1), (0, 2_000), "2 s of the play");
    assert_eq!(score(&c, 2), (1, PLAY));
    c.count(&all, ROUND + 12_000);
    assert_eq!(score(&c, 1), (1, 2_000 + PLAY), "in again");
    assert!(c.fell(&all, 1, 2 * ROUND + 3_000));
    assert_eq!(
        score(&c, 1),
        (1, 2_000 + PLAY),
        "at the first moment: no time"
    );
}

#[test]
fn a_round_ended_unseen_is_counted_before_a_later_fall() {
    let all = [1, 2, 3];
    let mut c = floor(&all);
    assert!(c.fell(&all, 2, ROUND + 4_000), "in the second round");
    assert_eq!(score(&c, 2), (1, PLAY + 1_000));
    c.count(&all, 60_000);
    assert!(c.over());
    assert_eq!(score(&c, 2), (3, 3 * PLAY + 1_000));
    assert_eq!(score(&c, 1), (4, 4 * PLAY));
    c.count(&all, 600_000);
    assert_eq!(score(&c, 1), (4, 4 * PLAY), "no fifth round");
}

#[test]
fn everyone_can_fall_at_once() {
    let all = [1, 2, 3];
    let mut c = floor(&all);
    for p in all {
        assert!(c.fell(&all, p, 6_000));
    }
    c.count(&all, 12_000);
    assert!(all.iter().all(|&p| score(&c, p) == (0, 3_000)));
    assert_eq!(c.percent(), 0);
    assert!(!c.over(), "three rounds to go");
}

#[test]
fn a_stranger_is_never_out() {
    let mut c = floor(&[1, 2, 3]);
    assert!(!c.fell(&[1, 2, 3], 9, 5_000));
    assert_eq!(c.ranking(&[1, 2, 3]).len(), 3);
}

#[test]
fn the_ranking_is_by_rounds_then_time_then_id() {
    let all = [1, 2, 3, 4];
    let mut c = floor(&all);
    c.fell(&all, 1, 5_000);
    c.fell(&all, 2, 8_000);
    c.fell(&all, 4, 8_000);
    c.count(&all, 60_000);
    let order: Vec<(u32, u32)> = (c.ranking(&all).iter())
        .map(|(id, s)| (*id, s.rounds))
        .collect();
    assert_eq!(order, [(3, 4), (2, 3), (4, 3), (1, 3)]);
}

#[test]
fn who_left_is_not_ranked_but_their_points_still_count() {
    let mut c = floor(&[1, 2, 3, 4]);
    c.count(&[1, 2, 3, 4], 12_000);
    assert_eq!(c.percent(), 25, "4 of 16");
    c.count(&[1, 2, 3], 60_000);
    assert_eq!(c.percent(), 13 * 100 / 16);
    assert_eq!(c.ranking(&[1, 2, 3]).len(), 3);
    assert_eq!(score(&c, 4), (1, PLAY), "nothing after leaving");
}

// --- the room -----------------------------------------------------------------------------------

fn room(players: Vec<u32>) -> Room {
    let map = Map {
        gameplay_id: 10_060_101,
        time_limit_s: 60,
        stars: vec![1, 50, 80],
        pieces: 100,
        floor: Some(FLOOR),
    };
    Room::new(map, COLLAPSE, players, 0)
}

/// A room whose game started at 5000 ms.
fn playing(players: Vec<u32>) -> Room {
    let hall = &game_data().game_hall;
    let mut r = room(players);
    r.ready = r.players.iter().copied().collect();
    r.tick(hall, 0);
    r.tick(hall, COUNTDOWN_MS);
    assert!(r.playing());
    r
}

#[test]
fn a_room_without_players_of_the_floor_shows_nothing_of_it() {
    let info = room(vec![1, 2, 3]).info();
    assert!(info.magic_platform.is_none() && info.destroy_object.is_none());
    assert!(room(vec![1, 2, 3]).collapsing());
}

#[test]
fn nobody_is_out_before_the_game_starts() {
    let mut r = room(vec![1, 2, 3]);
    assert!(!r.seen(1, FALLEN, 4_000) && !r.fell(1, 4_000), "loading");
    let mut r = playing(vec![1, 2, 3]);
    assert!(!r.seen(1, FALLEN, COUNTDOWN_MS + 2_000), "the setup");
    assert!(r.seen(1, FALLEN, COUNTDOWN_MS + 3_000), "the play");
}

#[test]
fn stars_go_by_the_share_of_all_the_points() {
    let hall = &game_data().game_hall;
    // Falls a round, of three players: 12 points in all.
    for (falls, stars) in [
        ([3, 3, 3, 3], 0),
        ([3, 3, 3, 2], 1),
        ([1, 2, 2, 2], 1), // 5 of 12
        ([1, 1, 2, 2], 2), // Half
        ([1, 1, 1, 0], 2), // 9 of 12
        ([1, 1, 0, 0], 3), // 10 of 12
        ([0, 0, 0, 0], 3),
    ] {
        let mut r = playing(vec![1, 2, 3]);
        for (round, fallen) in falls.into_iter().enumerate() {
            let at = COUNTDOWN_MS + round as i64 * ROUND + 4_000;
            for p in 1..=fallen {
                assert!(r.fell(p, at));
            }
            r.tick(hall, at);
        }
        r.tick(hall, COUNTDOWN_MS + 60_000);
        assert_eq!(r.stars(), stars, "{falls:?}");
    }
}

#[test]
fn a_match_lasts_its_time_and_ranks_everyone() {
    let hall = &game_data().game_hall;
    let players: Vec<u32> = (1..=16).collect();
    let mut r = playing(players);
    assert!(r.fell(16, COUNTDOWN_MS + 3_500));
    let (events, due) = r.tick(hall, COUNTDOWN_MS + 59_999);
    assert!(events.is_empty() && !due && r.playing(), "the last rest");
    r.tick(hall, COUNTDOWN_MS + 60_000);
    assert!(matches!(r.phase, Phase::Ending { .. }));
    assert!(r.tick(hall, COUNTDOWN_MS + 60_000).1, "the results are due");
    let rank = r.rank();
    let rows: Vec<(u32, u32)> = (rank.collapse_object.iter())
        .map(|o| (o.player_id, o.count))
        .collect();
    assert_eq!((rows.len(), rows[0], rows[15]), (16, (1, 4), (16, 3)));
    assert!(rank.destroy_object.is_empty() && rank.magic_platform.is_empty());
}

#[test]
fn a_late_clock_still_counts_every_round() {
    let hall = &game_data().game_hall;
    let mut r = playing(vec![1, 2, 3]);
    r.tick(hall, COUNTDOWN_MS + 90_000);
    assert_eq!(r.stars(), 3);
    assert!(r.all_done());
}
