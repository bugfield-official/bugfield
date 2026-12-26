//! game::game_hall::room: the platforms, the balloons, the stars, the ranking and the room's
//! clock; gamedata::game_hall: the maps and settings.

use bugfield::game::game_hall::room::{
    Balloons, COUNTDOWN_MS, Course, Phase, Platforms, Room, Shown,
};
use bugfield::gamedata::game_hall::{BALLOONS, Map, PLATFORMS};
use bugfield::proto::pb::{self, MpPlayRoomEventType as Ev};

use crate::common::game_data;

fn map(pieces: u32, stars: &[u32], time_limit_s: i64) -> Map {
    Map {
        gameplay_id: 1,
        time_limit_s,
        stars: stars.to_vec(),
        pieces,
    }
}

/// (type, id) of events.
fn kinds(events: &[pb::MpPlayRoomEvent]) -> Vec<(Ev, i32)> {
    (events.iter())
        .map(|e| (Ev::try_from(e.event_type).unwrap(), e.id))
        .collect()
}

#[test]
fn every_offered_map_has_its_rules() {
    let hall = &game_data().game_hall;
    for (mode, sub) in [(1001, 100_101), (1002, 100_201)] {
        let s = hall.sub_mode(mode, sub).unwrap();
        assert_eq!(s.maps.len(), 10);
        for id in &s.maps {
            let m = hall.map(*id).unwrap_or_else(|| panic!("map {id}"));
            assert_eq!(m.stars.len(), 3, "map {id}");
            assert!(m.time_limit_s > 0 && m.pieces > 0, "map {id}");
            if s.play_mode == BALLOONS {
                assert_eq!(
                    *m.stars.last().unwrap(),
                    m.pieces,
                    "map {id}: 3 stars = every balloon"
                );
            } else {
                assert_eq!(m.stars, [20, 50, 100], "map {id}: percent finished");
            }
        }
    }
    let first = hall.map(10_010_101).unwrap();
    assert_eq!(
        (first.time_limit_s, first.pieces, first.stars.clone()),
        (180, 129, vec![13, 60, 129])
    );
    assert_eq!(hall.map(10_020_102).unwrap().pieces, 8);
    assert!(
        hall.map(10_030_101).is_none(),
        "spear fight: no Global mode"
    );
    assert_eq!(
        (
            hall.ready_timeout_s,
            hall.hide_wait_ms,
            hall.finish_delay_ms,
            hall.restrict_join_s
        ),
        (10, 5000, 600, 300)
    );
    let c = hall.credits.clone().unwrap();
    assert_eq!((c.item, c.week_max, c.day_bonus), (121, 300_000, 3000));
}

#[test]
fn stars_count_the_thresholds_reached() {
    let m = map(8, &[20, 50, 100], 60);
    for (got, stars) in [
        (0, 0),
        (19, 0),
        (20, 1),
        (49, 1),
        (50, 2),
        (99, 2),
        (100, 3),
        (150, 3),
    ] {
        assert_eq!(m.stars_for(got), stars, "{got}");
    }
}

// --- platforms ----------------------------------------------------------------------------------

#[test]
fn the_first_platform_and_the_goal_are_shown_at_the_start() {
    let p = Platforms::new(8);
    assert_eq!(p.shown(), [8, 1]);
    assert_eq!(
        (p.state(1), p.state(8)),
        (Some(Shown::Shown), Some(Shown::Shown))
    );
    for i in 2..8 {
        assert_eq!(p.state(i), Some(Shown::Hidden), "{i}");
    }
    assert_eq!((p.state(0), p.state(9)), (None, None));
}

#[test]
fn a_magic_area_holds_the_platforms_before_and_after_it() {
    let mut p = Platforms::new(8);
    let shown = p.moved(1, Ev::MpPlayRoomEventEnterMagicArea, 3, 0).unwrap();
    assert_eq!(
        kinds(&shown),
        [
            (Ev::MpPlayRoomEventShowPlatform, 2),
            (Ev::MpPlayRoomEventShowPlatform, 4)
        ]
    );
    // A second player in the same area: nothing new; one leaving: still held by the other.
    assert!(
        p.moved(2, Ev::MpPlayRoomEventEnterMagicArea, 3, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        p.moved(1, Ev::MpPlayRoomEventLeaveMagicArea, 3, 20)
            .unwrap()
            .is_empty()
    );
    let hiding = p
        .moved(2, Ev::MpPlayRoomEventLeaveMagicArea, 3, 30)
        .unwrap();
    assert_eq!(
        kinds(&hiding),
        [
            (Ev::MpPlayRoomEventStartHidePlatform, 2),
            (Ev::MpPlayRoomEventStartHidePlatform, 4)
        ]
    );
    assert_eq!(p.state(2), Some(Shown::Hiding(30)));
}

#[test]
fn standing_on_a_platform_holds_it() {
    let mut p = Platforms::new(8);
    p.moved(1, Ev::MpPlayRoomEventEnterMagicArea, 1, 0);
    p.moved(1, Ev::MpPlayRoomEventLeaveMagicArea, 1, 10);
    let back = p.moved(2, Ev::MpPlayRoomEventEnterPlatform, 2, 20).unwrap();
    assert_eq!(kinds(&back), [(Ev::MpPlayRoomEventShowPlatform, 2)]);
    let off = p.moved(2, Ev::MpPlayRoomEventLeavePlatform, 2, 30).unwrap();
    assert_eq!(kinds(&off), [(Ev::MpPlayRoomEventStartHidePlatform, 2)]);
    // Stepping onto the first platform changes nothing: shown already.
    assert!(
        p.moved(3, Ev::MpPlayRoomEventEnterPlatform, 1, 40)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn the_goal_never_hides_and_other_ids_are_no_moves() {
    let mut p = Platforms::new(8);
    p.moved(1, Ev::MpPlayRoomEventEnterMagicArea, 7, 0);
    let out = p
        .moved(1, Ev::MpPlayRoomEventLeaveMagicArea, 7, 10)
        .unwrap();
    assert_eq!(kinds(&out), [(Ev::MpPlayRoomEventStartHidePlatform, 6)]);
    assert_eq!(p.state(8), Some(Shown::Shown));
    assert!(p.moved(1, Ev::MpPlayRoomEventEnterPlatform, 0, 0).is_none());
    assert!(p.moved(1, Ev::MpPlayRoomEventEnterPlatform, 9, 0).is_none());
}

#[test]
fn an_unheld_platform_goes_after_the_wait() {
    let mut p = Platforms::new(8);
    p.moved(1, Ev::MpPlayRoomEventEnterMagicArea, 1, 0);
    p.moved(1, Ev::MpPlayRoomEventLeaveMagicArea, 1, 1000);
    assert_eq!(p.next_hide(5000), Some(6000));
    assert!(p.hide_due(5999, 5000).is_empty(), "not yet");
    assert_eq!(
        kinds(&p.hide_due(6000, 5000)),
        [(Ev::MpPlayRoomEventHidePlatform, 2)]
    );
    assert_eq!(p.state(2), Some(Shown::Hidden));
    assert!(p.hide_due(9000, 5000).is_empty(), "once");
    assert_eq!(p.next_hide(5000), None);
    // Held again, a hidden platform comes back.
    let back = p
        .moved(2, Ev::MpPlayRoomEventEnterMagicArea, 1, 9000)
        .unwrap();
    assert_eq!(kinds(&back), [(Ev::MpPlayRoomEventShowPlatform, 2)]);
}

#[test]
fn reaching_the_goal_finishes_once_in_tenths_of_a_second() {
    let mut p = Platforms::new(8);
    let area = Ev::MpPlayRoomEventEnterMagicArea;
    assert_eq!(p.finish(1, area, 7, 1000), None, "not the goal");
    assert_eq!(
        p.finish(1, Ev::MpPlayRoomEventEnterPlatform, 8, 1000),
        None,
        "not its area"
    );
    assert_eq!(p.finish(1, area, 8, 14_749), Some(14_700));
    assert_eq!(p.finish(1, area, 8, 20_000), None, "once");
    assert_eq!(p.finish(2, area, 8, 15_750), Some(15_800));
    assert!(p.finished(1) && p.finished(2) && !p.finished(3));
    assert_eq!(p.finishes, [(1, 14_700), (2, 15_800)]);
}

#[test]
fn a_player_who_leaves_holds_nothing() {
    let mut p = Platforms::new(8);
    p.moved(1, Ev::MpPlayRoomEventEnterMagicArea, 3, 0);
    p.moved(1, Ev::MpPlayRoomEventEnterPlatform, 3, 0);
    let out = p.left(1, 100);
    let mut k = kinds(&out);
    k.sort_by_key(|e| e.1);
    assert_eq!(
        k,
        [
            (Ev::MpPlayRoomEventStartHidePlatform, 2),
            (Ev::MpPlayRoomEventStartHidePlatform, 3),
            (Ev::MpPlayRoomEventStartHidePlatform, 4)
        ]
    );
    assert!(p.left(1, 200).is_empty(), "nothing left to let go");
}

// --- balloons -----------------------------------------------------------------------------------

#[test]
fn each_balloon_bursts_once_for_whoever_burst_it() {
    let mut b = Balloons::new(3);
    assert!(b.burst(1, 0));
    assert!(!b.burst(2, 0), "gone");
    assert!(!b.burst(2, 3) && !b.burst(2, -1), "no such balloon");
    assert!(b.burst(2, 2));
    assert!(b.burst(1, 1));
    assert!(b.left.is_empty());
    assert_eq!((b.burst[&1], b.burst[&2]), (2, 1));
}

// --- the room -----------------------------------------------------------------------------------

#[test]
fn a_room_shows_its_course() {
    let platforms = Room::new(map(9, &[20, 50, 100], 60), PLATFORMS, vec![1, 2], 0);
    let info = platforms.info();
    assert_eq!(info.magic_platform.unwrap().show_platform_list, [9, 1]);
    assert!(info.destroy_object.is_none());
    let balloons = Room::new(map(4, &[1, 2, 4], 60), BALLOONS, vec![1], 0);
    let info = balloons.info();
    assert_eq!(
        info.destroy_object.unwrap().remain_object_list,
        [0, 1, 2, 3]
    );
    assert!(matches!(balloons.course, Course::Balloons(_)));
}

#[test]
fn platform_stars_and_ranking_count_who_began() {
    let mut room = Room::new(
        map(8, &[20, 50, 100], 60),
        PLATFORMS,
        vec![1, 2, 3, 4, 5],
        0,
    );
    let Course::Platforms(p) = &mut room.course else {
        unreachable!()
    };
    p.finish(3, Ev::MpPlayRoomEventEnterMagicArea, 8, 9_000);
    assert_eq!(room.stars(), 1, "1 of 5: 20%");
    let Course::Platforms(p) = &mut room.course else {
        unreachable!()
    };
    p.finish(1, Ev::MpPlayRoomEventEnterMagicArea, 8, 12_000);
    p.finish(2, Ev::MpPlayRoomEventEnterMagicArea, 8, 13_000);
    assert_eq!(room.stars(), 2, "3 of 5: 60%");
    room.players.retain(|p| *p <= 3);
    assert!(room.all_done(), "everyone still in the room finished");
    assert_eq!(room.stars(), 2, "the two who left still count");
    let rank = room.rank();
    let rows: Vec<(u32, i64)> = rank
        .magic_platform
        .iter()
        .map(|r| (r.player_id, r.time))
        .collect();
    assert_eq!(rows, [(3, 9_000), (1, 12_000), (2, 13_000)]);
    assert_eq!(rank.star, 2);
}

#[test]
fn balloon_stars_and_ranking() {
    let mut room = Room::new(map(4, &[1, 3, 4], 60), BALLOONS, vec![7, 8, 9], 0);
    assert_eq!(room.stars(), 0);
    let Course::Balloons(b) = &mut room.course else {
        unreachable!()
    };
    b.burst(8, 0);
    b.burst(8, 1);
    b.burst(7, 2);
    assert_eq!(room.stars(), 2);
    assert!(!room.all_done());
    let Course::Balloons(b) = &mut room.course else {
        unreachable!()
    };
    b.burst(7, 3);
    assert!(room.all_done());
    let rank = room.rank();
    assert_eq!(rank.star, 3);
    let rows: Vec<(u32, u32)> = rank
        .destroy_object
        .iter()
        .map(|r| (r.player_id, r.count))
        .collect();
    assert_eq!(rows, [(7, 2), (8, 2), (9, 0)], "most first, then by id");
}

#[test]
fn the_room_clock_from_loading_to_the_results() {
    let hall = &game_data().game_hall;
    let mut room = Room::new(map(8, &[20, 50, 100], 60), PLATFORMS, vec![1, 2], 1_000);
    assert_eq!(room.tick(hall, 2_000), (vec![], false), "loading");
    room.ready.insert(1);
    assert_eq!(room.tick(hall, 3_000), (vec![], false), "one still loading");
    room.ready.insert(2);
    let (out, settle) = room.tick(hall, 3_100);
    assert_eq!(
        (kinds(&out), settle),
        (vec![(Ev::MpPlayRoomEventGameReady, 0)], false)
    );
    assert_eq!(
        room.phase,
        Phase::Counting {
            start_ms: 3_100 + COUNTDOWN_MS
        }
    );
    assert_eq!(room.tick(hall, 3_100 + COUNTDOWN_MS - 1), (vec![], false));
    let start = 3_100 + COUNTDOWN_MS;
    let (out, _) = room.tick(hall, start);
    assert_eq!(kinds(&out), [(Ev::MpPlayRoomEventGameStart, 0)]);
    assert_eq!(out[0].game_start_time, start);
    assert!(room.playing() && room.started_ms() == Some(start));
    // A platform no one holds goes on the clock.
    let Course::Platforms(p) = &mut room.course else {
        unreachable!()
    };
    p.moved(1, Ev::MpPlayRoomEventEnterMagicArea, 1, start);
    p.moved(1, Ev::MpPlayRoomEventLeaveMagicArea, 1, start + 10);
    let (out, _) = room.tick(hall, start + 10 + hall.hide_wait_ms);
    assert_eq!(kinds(&out), [(Ev::MpPlayRoomEventHidePlatform, 2)]);
    // The map's time limit ends it; the results are due at once.
    assert!(!room.tick(hall, start + 59_999).1);
    room.tick(hall, start + 60_000);
    assert!(matches!(room.phase, Phase::Ending { .. }));
    assert_eq!(room.tick(hall, start + 60_000), (vec![], true));
}

#[test]
fn players_who_never_load_are_waited_for_only_so_long() {
    let hall = &game_data().game_hall;
    let mut room = Room::new(map(8, &[20, 50, 100], 60), PLATFORMS, vec![1, 2], 0);
    let wait = hall.ready_timeout_s * 1000;
    assert_eq!(room.tick(hall, wait - 1).0, vec![]);
    assert_eq!(
        kinds(&room.tick(hall, wait).0),
        [(Ev::MpPlayRoomEventGameReady, 0)]
    );
}

/// A player who went offline mid-game is kept out until their time out ends; ended ones are
/// forgotten.
#[test]
fn ended_time_outs_are_forgotten() {
    use bugfield::game::game_hall::{Lock, Parties};
    let mut p = Parties::default();
    p.left_game(7, 1, Some(500));
    p.left_game(8, 1, Some(900));
    p.game_over(1);
    assert_eq!(p.lock(7, 499), Some(Lock::Until(500)));
    p.prune(499);
    assert_eq!(p.restricted(), 2, "both still running");
    p.prune(500);
    assert_eq!((p.restricted(), p.lock(7, 500)), (1, None), "7's ended");
    assert_eq!(p.lock(8, 500), Some(Lock::Until(900)));
    p.prune(900);
    assert_eq!(p.restricted(), 0);
}

/// Parties in one channel see each other, but only the course of their own: each gets a map that
/// nobody plays on beside them, as long as there is one.
#[test]
fn a_party_gets_a_map_nobody_plays_on_beside_it() {
    use bugfield::game::game_hall::room::maps_left;
    let maps = [1, 2, 3];
    assert_eq!(maps_left(&maps, &[]), maps);
    assert_eq!(
        maps_left(&maps, &[2, 9]),
        [1, 3],
        "another mode's map is none of ours"
    );
    assert_eq!(maps_left(&maps, &[3, 1]), [2]);
    assert_eq!(maps_left(&maps, &[1, 2, 3]), maps, "all taken: any again");
}

/// The clients' clock counts down from what GameReady says: in every game of the hall.
#[test]
fn the_ready_event_says_how_long_every_map_lasts() {
    let hall = &game_data().game_hall;
    let mut seen = 0;
    for (mode, sub_mode) in [(1001, 100_101), (1002, 100_201)] {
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
    assert_eq!(seen, 20, "ten maps each");
}

/// The game hall's other games are in the tables, but no mode offers them.
#[test]
fn only_platforms_and_balloons_are_offered() {
    let hall = &game_data().game_hall;
    assert!(hall.sub_mode(1001, 100_101).is_some());
    assert!(hall.sub_mode(1002, 100_201).is_some());
    for n in 3..=6 {
        assert!(hall.sub_mode(1000 + n, 100_001 + n * 100).is_none(), "{n}");
    }
}
