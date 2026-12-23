//! The collapsing floor, played: who is out and what the room is told, the results, the refusals.

use std::time::Duration;

use bugfield::game::game_hall::collapse::SETUP_MS;
use bugfield::gamedata::game_hall::Floor;
use bugfield::log::unix_ms;
use bugfield::proto::{Status, pb};

use super::play::{amounts, call_in, playing, ready_to_start, started};
use super::*;
use crate::common::game_data;

const COLLAPSE: (u32, u32) = (1006, 100_601);
const POINTS: u32 = 121;
/// Heights over the lowest that is still on the floor (cm).
const ON: i32 = 100;
const FALLEN: i32 = -50;
/// Into a play, with room for a slow machine.
const INTO_MS: i64 = SETUP_MS + 500;

/// The floor of the map a game opened with.
fn floor_of(enter: &[pb::MpRoomEnterNotice]) -> Floor {
    let id = enter[0].game_mode_info.unwrap().gameplay_id;
    game_data().game_hall.map(id).unwrap().floor.unwrap()
}

/// Player `i` moves to the middle of the floor, so high over its lowest.
async fn at_height(h: &mut Hall, floor: Floor, i: usize, over: i32) {
    let mut data = moving(floor.x);
    data.char_recorder_data_lst[0].data_lst[0].pos = Some(pb::Vector3 {
        x: floor.x,
        y: floor.lowest + over,
        z: floor.z,
        ..Default::default()
    });
    h.cs[i]
        .send(&pb::PlayerSceneRecordReq { data: Some(data) })
        .await;
}

async fn until(ms: i64) {
    let wait = (ms - unix_ms()).max(0) as u64;
    tokio::time::sleep(Duration::from_millis(wait)).await;
}

/// Who the room was told is out, in order.
fn out(got: &[Frame]) -> Vec<u32> {
    (notices::<pb::CollapseFailNotice>(got).iter())
        .map(|n| {
            assert_eq!(n.status, Status::Ok as i32);
            n.player_id as u32
        })
        .collect()
}

/// Everyone is told of each player who is out, once: beside the floor as the play begins, seen
/// below it, or told by their own game. Before the play nobody is out.
#[tokio::test]
async fn the_room_is_told_who_is_out() {
    let mut h = ready_to_start(&["leader", "b", "c", "d"], COLLAPSE).await;
    let enter = started(&mut h).await;
    assert_eq!(enter.len(), 4);
    let mode = enter[0].game_mode_info.unwrap();
    assert_eq!((mode.mode_id, mode.sub_mode_id), COLLAPSE);
    assert!((10_060_101..=10_060_110).contains(&mode.gameplay_id));
    let floor = floor_of(&enter);
    let (b, c, d) = (h.ids[1], h.ids[2], h.ids[3]);
    let start = playing(&mut h, &[0, 1, 2, 3]).await;
    at_height(&mut h, floor, 1, FALLEN).await;
    for i in [0, 2] {
        at_height(&mut h, floor, i, ON).await;
    }
    let early = h.act(2, &pb::CollapseFailReq::default()).await;
    let r: pb::CollapseFailRsp = reply(&early);
    assert_eq!(r.status, Status::Ok as i32);
    at_height(&mut h, floor, 1, ON).await;
    for got in h.heard().await.iter().chain([&early]) {
        assert!(out(got).is_empty(), "the floor is still whole");
    }
    until(start + INTO_MS).await;
    for got in h.heard().await {
        assert_eq!(out(&got), [d], "d never went on the floor");
    }
    at_height(&mut h, floor, 1, FALLEN).await;
    at_height(&mut h, floor, 1, FALLEN - 100).await;
    for got in h.heard().await {
        assert_eq!(out(&got), [b], "once");
    }
    h.cs[2].send(&pb::CollapseFailReq::default()).await;
    let heard = h.heard().await;
    assert_eq!(
        reply::<pb::CollapseFailRsp>(&heard[2]).status,
        Status::Ok as i32
    );
    for got in heard {
        assert_eq!(out(&got), [c], "as their game says");
    }
}

/// A whole match: who fell stays out, the last one standing ends it, and the results pay.
#[tokio::test]
async fn a_match_from_start_to_results() {
    let mut h = ready_to_start(&["leader", "b", "c"], COLLAPSE).await;
    let enter = started(&mut h).await;
    let gameplay_id = enter[0].game_mode_info.unwrap().gameplay_id;
    let floor = floor_of(&enter);
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    let start = playing(&mut h, &[0, 1, 2]).await;
    for i in 0..3 {
        at_height(&mut h, floor, i, ON).await;
    }
    until(start + INTO_MS).await;
    at_height(&mut h, floor, 2, FALLEN).await;
    at_height(&mut h, floor, 2, ON).await;
    at_height(&mut h, floor, 2, FALLEN).await;
    until(start + SETUP_MS + 3_000).await;
    for got in h.heard().await {
        assert_eq!(out(&got), [c], "once, back on the floor or not");
        let none: Vec<pb::MpPlayRoomSettlementNotice> = notices(&got);
        assert!(none.is_empty(), "two are left");
    }
    at_height(&mut h, floor, 1, FALLEN).await;
    until(unix_ms() + 2_000).await;
    for (i, got) in h.heard().await.iter().enumerate() {
        assert_eq!(out(got), [b]);
        let s: Vec<pb::MpPlayRoomSettlementNotice> = notices(got);
        assert_eq!(s.len(), 1, "player {i}");
        assert_eq!(s[0].gameplay_id, gameplay_id);
        let rank = s[0].rank.clone().unwrap();
        let order: Vec<u32> = rank.collapse_object.iter().map(|r| r.player_id).collect();
        assert_eq!(order, [a, b, c]);
        let shown: Vec<u32> = rank.magic_platform.iter().map(|r| r.player_id).collect();
        assert_eq!(shown, order, "the ranking the client draws");
        assert!(rank.magic_platform[0].time > rank.magic_platform[1].time);
        assert_eq!(rank.collapse_object[2].count, 0, "seconds");
        assert!((3..=4).contains(&rank.collapse_object[0].count));
        assert_eq!(rank.star, 0, "a few seconds of 120");
        assert_eq!(amounts(&s[0].extra_rewards), [(POINTS, 3000)]);
        assert!((6_000..9_000).contains(&s[0].total_consume_time));
    }
    let info = pb::MpTeamInfoReq { team_id: a };
    let info: pb::MpTeamInfoRsp = reply(&h.act(1, &info).await);
    assert_eq!(
        member_ids(&info.team_detail.unwrap().members),
        sorted(vec![a, b, c]),
        "the party goes on"
    );
    h.cs[0].send(&pb::CollapseFailReq::default()).await;
    let got = drain(&mut h.cs[0]).await;
    assert_eq!(
        reply::<pb::CollapseFailRsp>(&got).status,
        Status::MpPlayerNotInRoom as i32,
        "after the results"
    );
}

/// Leaving in the middle of a match: the others play on, and the one gone is told nothing more.
#[tokio::test]
async fn the_others_play_on_when_someone_leaves() {
    let mut h = ready_to_start(&["leader", "b", "c", "d"], COLLAPSE).await;
    let floor = floor_of(&started(&mut h).await);
    let c = h.ids[2];
    let start = playing(&mut h, &[0, 1, 2, 3]).await;
    for i in 0..4 {
        at_height(&mut h, floor, i, ON).await;
    }
    until(start + INTO_MS).await;
    h.quiet().await;
    let got = h.act(1, &pb::MpPlayRoomExitReq::default()).await;
    assert_eq!(
        reply::<pb::MpPlayRoomExitRsp>(&got).status,
        Status::Ok as i32
    );
    h.quiet().await;
    at_height(&mut h, floor, 1, FALLEN).await;
    at_height(&mut h, floor, 2, FALLEN).await;
    let heard = h.heard().await;
    for i in [0, 2, 3] {
        assert_eq!(out(&heard[i]), [c], "player {i}");
    }
    assert!(out(&heard[1]).is_empty(), "b is gone");
}

/// Two parties in one plaza at the same time: each on a map of its own, and neither hears of the
/// other's falls, start or results.
#[tokio::test]
async fn two_parties_play_beside_each_other() {
    let names = ["leader", "b", "c", "second", "e", "f"];
    let mut h = hall(&names, true).await;
    let mut maps = vec![];
    for leader in [0, 3] {
        h.create(leader, COLLAPSE).await;
        for i in [leader + 1, leader + 2] {
            h.join(i, leader).await;
        }
        h.placed(leader, 100).await;
        let r = h.beacon(leader, pb::MpBeaconAction::CallIn, None).await;
        assert_eq!(r.status, Status::Ok as i32);
        for i in [leader + 1, leader + 2] {
            h.ready(i, leader).await;
        }
        h.quiet().await;
        h.confirm(leader, true).await;
        h.quiet().await;
        let got = h.act(leader, &pb::MpGameStartReq::default()).await;
        assert_eq!(reply::<pb::MpGameStartRsp>(&got).status, Status::Ok as i32);
        let mut heard = h.heard().await;
        heard[leader].splice(0..0, got);
        for (i, got) in heard.iter().enumerate() {
            let enter: Vec<pb::MpRoomEnterNotice> = notices(got);
            let own = (leader..leader + 3).contains(&i);
            assert_eq!(enter.len(), usize::from(own), "player {i}");
            if i == leader {
                maps.push(floor_of(&enter));
            }
        }
    }
    assert_ne!(maps[0], maps[1], "a map for each");
    let mut starts = vec![];
    for (party, room) in [[0, 1, 2], [3, 4, 5]].iter().enumerate() {
        starts.push(playing(&mut h, room).await);
        for &i in room {
            at_height(&mut h, maps[party], i, ON).await;
        }
    }
    assert!(starts[1] > starts[0], "a clock for each");
    until(starts[1] + INTO_MS).await;
    for (i, got) in h.heard().await.iter().enumerate() {
        assert!(out(got).is_empty(), "player {i}: all are on their floors");
    }
    for i in [1, 2] {
        at_height(&mut h, maps[0], i, FALLEN).await;
    }
    until(unix_ms() + 2_000).await;
    let results = |got: &[Frame]| notices::<pb::MpPlayRoomSettlementNotice>(got).len();
    for (i, got) in h.heard().await.iter().enumerate() {
        let (falls, ends) = if i < 3 { (2, 1) } else { (0, 0) };
        assert_eq!((out(got).len(), results(got)), (falls, ends), "player {i}");
    }
    for i in [3, 5] {
        at_height(&mut h, maps[1], i, FALLEN).await;
    }
    until(unix_ms() + 2_000).await;
    for (i, got) in h.heard().await.iter().enumerate() {
        let (falls, ends) = if i < 3 { (0, 0) } else { (2, 1) };
        assert_eq!((out(got).len(), results(got)), (falls, ends), "player {i}");
    }
}

#[tokio::test]
async fn two_are_too_few() {
    let mut h = hall(&["leader", "b"], true).await;
    h.create(0, COLLAPSE).await;
    h.join(1, 0).await;
    h.placed(0, 100).await;
    let r = h.beacon(0, pb::MpBeaconAction::CallIn, None).await;
    assert_eq!(r.status, Status::MpMembersNotEnough as i32);
}

/// A fall outside a match on the floor: without a party no reply, in a party its refusal; in
/// another game too, where falling puts nobody out.
#[tokio::test]
async fn a_fall_without_a_floor() {
    let mut h = ready_to_start(&["leader", "b", "c"], BALLOONS).await;
    let refused = Status::MpPlayerNotInRoom as i32;
    let got = h.act(1, &pb::CollapseFailReq::default()).await;
    assert_eq!(reply::<pb::CollapseFailRsp>(&got).status, refused);
    started(&mut h).await;
    let start = playing(&mut h, &[0, 1, 2]).await;
    until(start + INTO_MS).await;
    let got = h.act(1, &pb::CollapseFailReq::default()).await;
    assert_eq!(reply::<pb::CollapseFailRsp>(&got).status, refused);
    let floor = game_data()
        .game_hall
        .map(10_060_101)
        .unwrap()
        .floor
        .unwrap();
    at_height(&mut h, floor, 1, FALLEN).await;
    assert!(h.heard().await.iter().all(|got| out(got).is_empty()));

    let mut alone = hall(&["alone"], false).await;
    let got = alone.act(0, &pb::CollapseFailReq::default()).await;
    let n: Vec<pb::PlayerNotInMpTeamNotice> = notices(&got);
    assert_eq!(n[0].msg_id, pb::CollapseFailReq::ID);
}

/// Furniture stands where nine of the ten floors would hang: the match is on the tenth.
#[tokio::test]
async fn a_match_keeps_clear_of_the_plazas_furniture() {
    const STOOL: u32 = 5_040_007;
    let hall = &game_data().game_hall;
    let floors: Vec<(u32, Floor)> = (10_060_101..=10_060_110)
        .map(|id| (id, hall.map(id).unwrap().floor.unwrap()))
        .collect();
    let (clear, taken) = floors.split_last().unwrap();
    let mut h = hall_with(&["leader", "b", "c"], true, |db, rows| {
        give(db, rows[0].player_id, STOOL, taken.len() as i64);
    })
    .await;
    for (id, floor) in taken {
        let item_id = STOOL;
        let held: pb::HandingFurnitureRsp =
            reply(&h.act(0, &pb::HandingFurnitureReq { item_id }).await);
        let req = pb::PlaceFurnitureReq {
            furniture_id: held.furniture_id,
            furniture_item_id: item_id,
            pos: Some(pb::Vector3 {
                x: floor.x + floor.reach,
                y: floor.lowest,
                z: floor.z,
                ..Default::default()
            }),
            ..Default::default()
        };
        let r: pb::PlaceFurnitureRsp = reply(&h.act(0, &req).await);
        assert_eq!(r.status, Status::Ok as i32, "at map {id}");
    }
    h.quiet().await;
    call_in(&mut h, 3, COLLAPSE).await;
    let enter = started(&mut h).await;
    assert_eq!(enter[0].game_mode_info.unwrap().gameplay_id, clear.0);
}
