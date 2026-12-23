//! Watch Step's missions move with a round, and its days are claimed.

use std::collections::HashMap;
use std::time::Duration;

use bugfield::game::game_hall::collapse::SETUP_MS;
use bugfield::game::watch_step::{ACTIVITY, kind};
use bugfield::log::{unix_ms, unix_now};
use bugfield::proto::{Status, pb};

use super::play::{amounts, call_in, playing, started};
use super::*;
use crate::common::{game_data, no_event_quests};

const COLLAPSE: (u32, u32) = (1006, 100_601);
/// The event's points, one for each mission.
const POINT: u32 = 6101;

/// Outside the event's dates its missions rest, and there is nothing to see here.
fn runs() -> bool {
    let e = game_data().activity_quests.get(ACTIVITY).unwrap();
    e.open_at(unix_now())
}

/// A party of three ready to start this game, none of whom has done a mission.
async fn ready(mode: (u32, u32)) -> Hall {
    let mut h = hall_with(&["leader", "b", "c"], true, |db, rows| {
        for r in rows {
            no_event_quests(db, r.player_id);
        }
    })
    .await;
    call_in(&mut h, 3, mode).await;
    h
}

async fn at(h: &mut Hall, i: usize, x: i32, y: i32, z: i32) {
    let mut data = moving(x);
    data.char_recorder_data_lst[0].data_lst[0].pos = Some(pb::Vector3 {
        x,
        y,
        z,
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

/// How far the event's missions are in what a player was told: (kind, parameter) -> the furthest.
fn missions(got: &[Frame]) -> HashMap<(u32, u32), u32> {
    let mut all = HashMap::new();
    for n in notices::<pb::QuestNotice>(got) {
        for q in n.quests.iter().filter(|q| q.activity_id == ACTIVITY) {
            let c = &game_data().activity_quests.conditions[&q.conditions[0].condition_id];
            let over = c.params.first().copied().unwrap_or(0);
            let now = all.entry((c.kind, over)).or_insert(0);
            *now = q.conditions[0].progress.max(*now);
        }
    }
    all
}

/// The leader outlasts the two others, who fall one shortly after the other: each has their own
/// part of the round, and the leader claims the first day.
#[tokio::test]
async fn a_round_moves_the_missions_of_all_three() {
    if !runs() {
        return;
    }
    let mut h = ready(COLLAPSE).await;
    let enter = started(&mut h).await;
    let id = enter[0].game_mode_info.unwrap().gameplay_id;
    let floor = game_data().game_hall.map(id).unwrap().floor.unwrap();
    let start = playing(&mut h, &[0, 1, 2]).await;
    let (on, off) = (floor.lowest + 100, floor.lowest - 50);
    for i in 0..3 {
        at(&mut h, i, floor.x, on, floor.z).await;
    }
    until(start + SETUP_MS + 1_200).await;
    at(&mut h, 2, floor.x, off, floor.z).await;
    until(start + SETUP_MS + 2_200).await;
    at(&mut h, 1, floor.x, off, floor.z).await;
    until(unix_ms() + 2_500).await;
    let heard = h.heard().await;
    let told: Vec<_> = heard.iter().map(|got| missions(got)).collect();
    let of = |k: u32| -> Vec<u32> {
        (told.iter())
            .map(|m| {
                (m.iter()
                    .filter(|((kind, _), _)| *kind == k)
                    .map(|(_, n)| *n))
                .max()
            })
            .map(Option::unwrap_or_default)
            .collect()
    };
    for k in [kind::DAYS, kind::ROUNDS, kind::MAPS, kind::CHARACTERS] {
        assert_eq!(of(k), [1, 1, 1], "kind {k}: {told:?}");
    }
    assert_eq!(of(kind::OUTLASTED), [2, 1, 0]);
    assert_eq!(of(kind::LED), [1, 0, 0]);
    assert_eq!(of(kind::FALLS), [0, 1, 1]);
    assert_eq!(of(kind::FIRST_TO_FALL), [0, 0, 1]);
    assert_eq!(of(kind::EARLY_FALLS), [0, 1, 1]);
    assert_eq!(of(kind::FALLS_TOGETHER), [0, 1, 1]);
    assert_eq!(of(kind::LAST_STANDING), [1, 1, 0]);

    // The leader claims what day 1 has ready: a block's color and a point for each.
    let claim = pb::ActivityQuestRewardReq {
        activity_id: ACTIVITY,
        param: 1,
        is_progress: false,
    };
    let r: pb::ActivityQuestRewardRsp = reply(&h.act(0, &claim).await);
    assert_eq!(r.status, Status::Ok as i32);
    let got = amounts(&r.rewards);
    let points: i64 = got
        .iter()
        .filter(|(i, _)| *i == POINT)
        .map(|(_, n)| n)
        .sum();
    assert!(points >= 2, "{got:?}");
    let colors: Vec<i64> = (got.iter())
        .filter(|(i, _)| (5_049_006..=5_049_063).contains(i))
        .map(|(_, n)| *n)
        .collect();
    assert!(
        !colors.is_empty() && colors.iter().all(|n| *n == 10),
        "{got:?}"
    );
}

/// The leader leaves and the lead passes on: who has it at the end started no round.
#[tokio::test]
async fn the_lead_passed_on_is_no_round_started() {
    if !runs() {
        return;
    }
    let mut h = ready(COLLAPSE).await;
    let enter = started(&mut h).await;
    let id = enter[0].game_mode_info.unwrap().gameplay_id;
    let floor = game_data().game_hall.map(id).unwrap().floor.unwrap();
    let start = playing(&mut h, &[0, 1, 2]).await;
    for i in 0..3 {
        at(&mut h, i, floor.x, floor.lowest + 100, floor.z).await;
    }
    until(start + SETUP_MS + 1_200).await;
    let r: pb::MpPlayRoomExitRsp = reply(&h.act(0, &pb::MpPlayRoomExitReq::default()).await);
    assert_eq!(r.status, Status::Ok as i32);
    at(&mut h, 2, floor.x, floor.lowest - 50, floor.z).await;
    until(unix_ms() + 2_500).await;
    let told: Vec<_> = (h.heard().await.iter()).map(|got| missions(got)).collect();
    for (i, m) in told.iter().enumerate().skip(1) {
        assert_eq!(m.get(&(kind::ROUNDS, 0)), Some(&1), "player {i}");
        assert!(!m.contains_key(&(kind::LED, 0)), "player {i} started none");
    }
}

/// A round of another game moves none of them.
#[tokio::test]
async fn other_games_move_no_mission() {
    if !runs() {
        return;
    }
    let mut h = ready((1001, 100_101)).await;
    started(&mut h).await;
    playing(&mut h, &[0, 1, 2]).await;
    for got in h.heard().await {
        assert!(missions(&got).is_empty());
    }
}
