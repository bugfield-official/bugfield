//! game::game_hall::collapse: who is out, when the match is over, the ranking and the stars; and
//! the room that plays it.

use bugfield::game::game_hall::collapse::{Collapse, SETUP_MS};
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
const LIMIT_S: i64 = 123;
const END: i64 = LIMIT_S * 1000;
const ALL: [u32; 3] = [1, 2, 3];

fn floor(players: &[u32]) -> Collapse {
    Collapse::new(FLOOR, LIMIT_S, players)
}

#[test]
fn ten_maps_are_played_by_three_to_sixteen() {
    let hall = &game_data().game_hall;
    let sub = hall.sub_mode(1006, 100_601).unwrap();
    assert_eq!(
        (sub.play_mode, sub.min_players, sub.max_players, sub.cost),
        (COLLAPSE, 3, 16, Some((117, 1)))
    );
    assert_eq!(sub.maps, (10_060_101..=10_060_110).collect::<Vec<u32>>());
    let mut places = std::collections::HashSet::new();
    for id in &sub.maps {
        let map = hall.map(*id).unwrap();
        assert_eq!(map.time_limit_s, LIMIT_S, "map {id}");
        assert!((60..=100).contains(&map.pieces), "map {id}: its tiles");
        assert_eq!(map.stars, [15, 40, 70], "percent of the longest play");
        let floor = map.floor.unwrap();
        assert_eq!(floor.reach, 1200, "map {id}: ten tiles, and a jump beyond");
        places.insert((floor.x, floor.z));
    }
    assert_eq!(places.len(), 10, "each has a place of its own in the plaza");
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
        ((473, -580, 4708), false), // The ground, where Return leads after a fall
    ] {
        assert_eq!(FLOOR.holds(at), on, "{at:?}");
    }
}

#[test]
fn only_the_play_puts_someone_out() {
    for (at_ms, out) in [
        (-1, false),
        (0, false),
        (SETUP_MS - 1, false),
        (SETUP_MS, true),
        (60_000, true),
        (END - 1, true),
        (END, false),
        (END + 5_000, false),
    ] {
        assert_eq!(floor(&ALL).seen(&ALL, 1, FALLEN, at_ms), out, "{at_ms} ms");
        assert!(!floor(&ALL).seen(&ALL, 1, ON, at_ms), "on it, {at_ms} ms");
    }
}

#[test]
fn a_fall_is_for_good() {
    let mut c = floor(&ALL);
    assert!(c.fell(&ALL, 1, 5_000));
    assert!(!c.fell(&ALL, 1, 5_100) && !c.seen(&ALL, 1, FALLEN, 90_000));
    assert!(!c.over(&ALL, 100_000), "two are left");
    assert!(c.over(&ALL, END));
    assert_eq!(c.ranking(&ALL), [(2, 120_000), (3, 120_000), (1, 2_000)]);
}

#[test]
fn the_match_ends_when_one_is_left() {
    let mut c = floor(&ALL);
    assert!(!c.over(&ALL, 0) && !c.over(&ALL, 10_000) && !c.ended());
    c.fell(&ALL, 3, 13_000);
    assert!(!c.over(&ALL, 13_000));
    c.fell(&ALL, 1, 33_500);
    assert!(c.over(&ALL, 33_600) && c.ended());
    assert!(!c.fell(&ALL, 2, 34_000), "the winner cannot fall any more");
    assert!(c.over(&ALL, 90_000), "it stays over");
    assert_eq!(c.ranking(&ALL), [(2, 30_600), (1, 30_500), (3, 10_000)]);
}

#[test]
fn everyone_can_fall_at_once() {
    let mut c = floor(&ALL);
    for p in ALL {
        assert!(c.fell(&ALL, p, 6_000));
    }
    assert!(c.over(&ALL, 6_000));
    assert_eq!(c.ranking(&ALL), [(1, 3_000), (2, 3_000), (3, 3_000)]);
    assert_eq!(c.percent(&ALL), 2, "3 of 120 s");
}

#[test]
fn a_stranger_is_never_out() {
    assert!(!floor(&ALL).fell(&ALL, 9, 5_000));
}

#[test]
fn who_left_lowers_the_stars_and_can_end_the_match() {
    let all = [1, 2, 3, 4];
    let mut c = floor(&all);
    assert!(!c.over(&[1, 2], 20_000));
    assert!(c.over(&[1], 63_000), "nobody else is there");
    assert_eq!(c.ranking(&[1]), [(1, 60_000)]);
    assert_eq!(c.percent(&[1]), 12, "60 of 480 s");
}

#[test]
fn who_fell_and_left_still_counts_for_the_team() {
    let mut c = floor(&ALL);
    c.fell(&ALL, 1, 63_000);
    assert!(c.over(&[2, 3], END));
    assert_eq!(c.percent(&[2, 3]), 83, "300 of 360 s");
}

#[test]
fn a_map_without_time_is_over_at_once() {
    let mut c = Collapse::new(FLOOR, 0, &ALL);
    assert!(c.over(&ALL, SETUP_MS));
    assert_eq!(c.percent(&ALL), 0);
}

// --- the room -----------------------------------------------------------------------------------

fn room(players: Vec<u32>) -> Room {
    let map = Map {
        gameplay_id: 10_060_101,
        time_limit_s: LIMIT_S,
        stars: vec![15, 40, 70],
        pieces: 100,
        floor: Some(FLOOR),
    };
    Room::new(map, COLLAPSE, players, 0)
}

/// A room whose game started at COUNTDOWN_MS.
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
fn a_room_shows_nothing_of_the_floor_at_the_start() {
    let info = room(vec![1, 2, 3]).info();
    assert!(info.magic_platform.is_none() && info.destroy_object.is_none());
    assert!(room(vec![1, 2, 3]).collapsing());
}

/// The clients' clock counts down from what GameReady says: in every game of the hall.
#[test]
fn the_ready_event_says_how_long_every_map_lasts() {
    let hall = &game_data().game_hall;
    let mut seen = 0;
    for (mode, sub_mode) in [(1001, 100_101), (1002, 100_201), (1006, 100_601)] {
        let sub = hall.sub_mode(mode, sub_mode).unwrap();
        for id in &sub.maps {
            let map = hall.map(*id).unwrap();
            let mut r = Room::new(map.clone(), sub.play_mode, vec![1, 2, 3], 0);
            r.ready = r.players.iter().copied().collect();
            let (events, _) = r.tick(hall, 0);
            assert_eq!(
                (events.len(), events[0].time),
                (1, map.time_limit_s),
                "{id}"
            );
            assert!(events[0].time >= 60, "{id}");
            seen += 1;
        }
    }
    assert_eq!(seen, 30, "ten maps each");
}

#[test]
fn nobody_is_out_before_the_game_starts() {
    let mut r = room(vec![1, 2, 3]);
    assert!(!r.seen(1, FALLEN, 4_000) && !r.fell(1, 4_000), "loading");
    let mut r = playing(vec![1, 2, 3]);
    assert!(!r.seen(1, FALLEN, COUNTDOWN_MS + 2_000), "the setup");
    assert!(r.seen(1, FALLEN, COUNTDOWN_MS + SETUP_MS), "the play");
}

#[test]
fn stars_go_by_how_long_all_lasted() {
    let hall = &game_data().game_hall;
    // When the first two of three fall, in seconds of the play; the third lasts as long.
    for (falls, stars) in [
        ([10, 20], 0), // 50 of 360
        ([10, 22], 1), // 54
        ([30, 56], 1), // 142
        ([40, 52], 2), // 144
        ([60, 95], 2), // 250
        ([60, 96], 3), // 252
    ] {
        let mut r = playing(vec![1, 2, 3]);
        for (p, s) in [(1, falls[0]), (2, falls[1])] {
            let at = COUNTDOWN_MS + SETUP_MS + s * 1000;
            assert!(r.fell(p, at));
            r.tick(hall, at);
        }
        assert!(r.all_done());
        assert_eq!(r.stars(), stars, "{falls:?}");
    }
}

#[test]
fn the_results_follow_the_last_fall_shortly() {
    let hall = &game_data().game_hall;
    let mut r = playing(vec![1, 2, 3]);
    let at = COUNTDOWN_MS + 30_000;
    assert!(r.fell(1, at) && r.fell(3, at));
    assert!(!r.tick(hall, at).1 && matches!(r.phase, Phase::Ending { .. }));
    assert!(!r.seen(2, FALLEN, at + 100), "the winner has won");
    assert!(!r.tick(hall, at + hall.finish_delay_ms - 1).1);
    assert!(r.tick(hall, at + hall.finish_delay_ms).1);
    let rank = r.rank();
    let rows: Vec<(u32, u32)> = (rank.collapse_object.iter())
        .map(|o| (o.player_id, o.count))
        .collect();
    assert_eq!(rows, [(1, 27), (2, 27), (3, 27)]);
    assert!(rank.destroy_object.is_empty());
}

/// The ranking the client draws: how long everyone still in the room lasted, the longest first.
#[test]
fn the_ranking_shown_has_the_times_on_the_floor() {
    let mut r = playing(vec![1, 2, 3, 4]);
    let start = COUNTDOWN_MS + SETUP_MS;
    assert!(r.fell(2, start + 1_500) && r.fell(4, start + 8_250) && r.fell(3, start + 9_999));
    r.players.retain(|p| *p != 4);
    r.tick(&game_data().game_hall, start + 10_000);
    let rank = r.rank();
    let shown: Vec<(u32, i64)> = (rank.magic_platform.iter())
        .map(|o| (o.player_id, o.time))
        .collect();
    assert_eq!(shown, [(1, 10_000), (3, 9_999), (2, 1_500)]);
    let same: Vec<u32> = rank.collapse_object.iter().map(|o| o.player_id).collect();
    assert_eq!(same, [1, 3, 2]);
}

#[test]
fn a_match_ends_with_its_time_and_ranks_everyone() {
    let hall = &game_data().game_hall;
    let mut r = playing((1..=16).collect());
    assert!(r.fell(4, COUNTDOWN_MS + 3_500));
    let (events, due) = r.tick(hall, COUNTDOWN_MS + END - 1);
    assert!(events.is_empty() && !due && r.playing());
    r.tick(hall, COUNTDOWN_MS + END);
    assert!(matches!(r.phase, Phase::Ending { .. }));
    let rows = r.rank().collapse_object;
    assert_eq!(
        (rows.len(), rows[0].count, rows[15].player_id),
        (16, 120, 4)
    );
    assert_eq!(r.stars(), 3);
}
