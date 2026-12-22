//! The collapsing floor, played: who is out and what the room is told, the results, the refusals.

use std::time::Duration;

use bugfield::game::game_hall::collapse::SETUP_MS;
use bugfield::log::unix_ms;
use bugfield::proto::{Status, pb};

use super::play::{amounts, playing, ready_to_start, started};
use super::*;

const COLLAPSE: (u32, u32) = (1006, 100_601);
const POINTS: u32 = 121;
/// Heights over the floor's middle (cm).
const ON: i32 = 1000;
const FALLEN: i32 = 850;
/// Into a play, with room for a slow machine.
const INTO_MS: i64 = SETUP_MS + 500;
const ROUND_MS: i64 = 15_000;

/// Player `i` moves to the middle of the floor, at height `y`.
async fn at_height(h: &mut Hall, i: usize, y: i32) {
    let mut data = moving(2000);
    data.char_recorder_data_lst[0].data_lst[0].pos = Some(pb::Vector3 {
        x: 2000,
        y,
        z: 4000,
        ..Default::default()
    });
    h.cs[i]
        .send(&pb::PlayerSceneRecordReq { data: Some(data) })
        .await;
}

/// Player `i` stands in the plaza, far from the floor.
async fn stand_by(h: &mut Hall, i: usize) {
    h.cs[i]
        .send(&pb::PlayerSceneRecordReq {
            data: Some(moving(0)),
        })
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

/// Everyone is told of each player who is out, once: seen below the floor, told by their own
/// game, or beside the floor as the play begins. Before the play nobody is out.
#[tokio::test]
async fn the_room_is_told_who_is_out() {
    let mut h = ready_to_start(&["leader", "b", "c", "d"], COLLAPSE).await;
    let enter = started(&mut h).await;
    assert_eq!(enter.len(), 4);
    let mode = enter[0].game_mode_info.unwrap();
    assert_eq!((mode.mode_id, mode.sub_mode_id), COLLAPSE);
    assert!([10_060_101, 10_060_102].contains(&mode.gameplay_id));
    let (b, c, d) = (h.ids[1], h.ids[2], h.ids[3]);
    let start = playing(&mut h, &[0, 1, 2, 3]).await;
    at_height(&mut h, 1, FALLEN).await;
    for i in [0, 2] {
        at_height(&mut h, i, ON).await;
    }
    let early = h.act(2, &pb::CollapseFailReq::default()).await;
    let r: pb::CollapseFailRsp = reply(&early);
    assert_eq!(r.status, Status::Ok as i32);
    at_height(&mut h, 1, ON).await;
    for got in h.heard().await.iter().chain([&early]) {
        assert!(out(got).is_empty(), "the floor is still whole");
    }
    until(start + INTO_MS).await;
    for got in h.heard().await {
        assert_eq!(out(&got), [d], "d never went on the floor");
    }
    at_height(&mut h, 1, FALLEN).await;
    at_height(&mut h, 1, FALLEN - 100).await;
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

/// A whole match: a point a round, the ranking, the stars of the team and what they pay.
#[tokio::test]
async fn a_match_from_start_to_results() {
    let mut h = ready_to_start(&["leader", "b", "c"], COLLAPSE).await;
    let gameplay_id = started(&mut h).await[0].game_mode_info.unwrap().gameplay_id;
    let (a, b, c) = (h.ids[0], h.ids[1], h.ids[2]);
    let start = playing(&mut h, &[0, 1, 2]).await;
    for i in [0, 1] {
        at_height(&mut h, i, ON).await;
    }
    until(start + INTO_MS).await;
    at_height(&mut h, 1, FALLEN).await;
    for round in 1..4 {
        until(start + round * ROUND_MS).await;
        for i in [0, 1] {
            at_height(&mut h, i, ON).await;
        }
        stand_by(&mut h, 2).await;
    }
    until(start + 4 * ROUND_MS + 1500).await;
    for (i, got) in h.heard().await.iter().enumerate() {
        let falls = out(got);
        assert_eq!(falls.iter().filter(|&&p| p == b).count(), 1);
        assert_eq!(
            falls.iter().filter(|&&p| p == c).count(),
            4,
            "c, beside the floor, in every round"
        );
        let s: Vec<pb::MpPlayRoomSettlementNotice> = notices(got);
        assert_eq!(s.len(), 1, "player {i}");
        assert_eq!(s[0].gameplay_id, gameplay_id);
        let rank = s[0].rank.clone().unwrap();
        let rows: Vec<(u32, u32)> = (rank.collapse_object.iter())
            .map(|r| (r.player_id, r.count))
            .collect();
        assert_eq!(rows, [(a, 4), (b, 3), (c, 0)]);
        assert_eq!(rank.star, 2, "7 of 12 points");
        assert_eq!(amounts(&s[0].rewards), [(POINTS, 100)], "50 a star");
        assert_eq!(amounts(&s[0].extra_rewards), [(POINTS, 3000)]);
        assert!((60_000..61_500).contains(&s[0].total_consume_time));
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

/// Leaving in the middle of a round: the others play on, and the one gone is told nothing more.
#[tokio::test]
async fn the_others_play_on_when_someone_leaves() {
    let mut h = ready_to_start(&["leader", "b", "c", "d"], COLLAPSE).await;
    started(&mut h).await;
    let c = h.ids[2];
    let start = playing(&mut h, &[0, 1, 2, 3]).await;
    for i in 0..4 {
        at_height(&mut h, i, ON).await;
    }
    until(start + INTO_MS).await;
    h.quiet().await;
    let got = h.act(1, &pb::MpPlayRoomExitReq::default()).await;
    assert_eq!(
        reply::<pb::MpPlayRoomExitRsp>(&got).status,
        Status::Ok as i32
    );
    h.quiet().await;
    at_height(&mut h, 1, FALLEN).await;
    at_height(&mut h, 2, FALLEN).await;
    let heard = h.heard().await;
    for i in [0, 2, 3] {
        assert_eq!(out(&heard[i]), [c], "player {i}");
    }
    assert!(out(&heard[1]).is_empty(), "b is gone");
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
    at_height(&mut h, 1, FALLEN).await;
    assert!(h.heard().await.iter().all(|got| out(got).is_empty()));

    let mut alone = hall(&["alone"], false).await;
    let got = alone.act(0, &pb::CollapseFailReq::default()).await;
    let n: Vec<pb::PlayerNotInMpTeamNotice> = notices(&got);
    assert_eq!(n[0].msg_id, pb::CollapseFailReq::ID);
}
