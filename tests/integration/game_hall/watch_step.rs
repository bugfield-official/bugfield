//! Watch Step's missions move with a round, with Interaction Actions and with Crumble Blocks, and
//! its days are claimed.

use std::collections::HashMap;
use std::time::Duration;

use bugfield::game::game_hall::collapse::SETUP_MS;
use bugfield::game::watch_step::{ACTIVITY, BLOCK, HEIGHT, HUG_SLAM, kind};
use bugfield::log::unix_ms;
use bugfield::proto::{Status, pb};
use bugfield::store::System;

use super::play::{amounts, call_in, playing, started};
use super::*;
use crate::common::{game_data, no_event_quests, watch_step_data};

const COLLAPSE: (u32, u32) = (1006, 100_601);
/// The event's points, one for each mission.
const POINT: u32 = 6101;

/// Three players in the first one's plaza, none of whom has done a mission; the event `runs` or is
/// over.
async fn three(runs: bool, prepare: impl FnOnce(&Db, &[PlayerRow])) -> Hall {
    hall_on(watch_step_data(runs), &["a", "b", "c"], true, |db, rows| {
        for r in rows {
            no_event_quests(db, r.player_id);
        }
        prepare(db, rows);
    })
    .await
}

/// They are a party ready to start this game.
async fn ready(mode: (u32, u32)) -> Hall {
    let mut h = three(true, |_, _| {}).await;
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
    let mut h = ready((1001, 100_101)).await;
    started(&mut h).await;
    playing(&mut h, &[0, 1, 2]).await;
    for got in h.heard().await {
        assert!(missions(&got).is_empty());
    }
}

/// How far a mission without a threshold is in what a player was told.
fn mission(got: &[Frame], kind: u32) -> Option<u32> {
    missions(got).get(&(kind, 0)).copied()
}

async fn act(h: &mut Hall, i: usize, action_id: u32) -> Vec<Frame> {
    let got = h.act(i, &pb::SendActionReq { action_id }).await;
    let r: pb::SendActionRsp = reply(&got);
    assert_eq!(r.status, Status::Ok as i32, "action {action_id}");
    got
}

/// Interaction Actions count while the player stands on the floor: not before the play, not once
/// they fell, and an action that is no emote never does.
#[tokio::test]
async fn actions_count_on_the_floor() {
    /// An emote anyone may use, and an action of no emote.
    const EMOTE: u32 = 1030;
    const PHONE: u32 = 1;
    let actions = &game_data().actions;
    assert!(actions.rule(EMOTE).unwrap().free() && actions.rule(PHONE).is_none());
    let mut h = ready(COLLAPSE).await;
    let enter = started(&mut h).await;
    let id = enter[0].game_mode_info.unwrap().gameplay_id;
    let floor = game_data().game_hall.map(id).unwrap().floor.unwrap();
    assert_eq!(mission(&act(&mut h, 0, EMOTE).await, kind::ACTIONS), None);
    let start = playing(&mut h, &[0, 1, 2]).await;
    for i in 0..3 {
        at(&mut h, i, floor.x, floor.lowest + 100, floor.z).await;
    }
    until(start + SETUP_MS + 1_200).await;
    assert_eq!(mission(&act(&mut h, 0, PHONE).await, kind::ACTIONS), None);
    for n in 1..=2 {
        let got = act(&mut h, 0, EMOTE).await;
        assert_eq!(mission(&got, kind::ACTIONS), Some(n));
    }
    at(&mut h, 1, floor.x, floor.lowest - 50, floor.z).await;
    h.quiet().await;
    assert_eq!(mission(&act(&mut h, 1, EMOTE).await, kind::ACTIONS), None);
}

/// Player 0 offers this action for two and player 1 joins in: how often each of the three has a
/// Hug Slam by what they were told.
async fn joined_in(h: &mut Hall, action: u32) -> Vec<Option<u32>> {
    let mut got = act(h, 0, action).await;
    got.extend(h.heard().await.into_iter().flatten());
    assert_eq!(mission(&got, kind::HUG_SLAM), None, "an offer is none yet");
    let accept = pb::MultipleActionAcceptReq {
        action_id: action,
        from_player_id: h.ids[0],
        ..Default::default()
    };
    let joined = h.act(1, &accept).await;
    let r: pb::MultipleActionAcceptRsp = reply(&joined);
    assert_eq!(r.status, Status::Ok as i32);
    let mut heard = h.heard().await;
    heard[1].extend(joined);
    (heard.iter())
        .map(|got| mission(got, kind::HUG_SLAM))
        .collect()
}

/// The first player has unlocked Hug Slam.
fn hug_slam_unlocked(db: &Db, rows: &[PlayerRow]) {
    let unlocked = bugfield::game::actions::Unlock::Action as i64;
    db.put_record(
        rows[0].player_id,
        System::Unlocks,
        unlocked,
        HUG_SLAM.into(),
        &[],
    )
    .unwrap();
}

/// A Hug Slam counts for the two who do it, whoever offered it and whoever owns it; another action
/// for two counts for nobody.
#[tokio::test]
async fn a_hug_slam_counts_for_both() {
    /// A paired action anyone may offer and join.
    const PAIRED: u32 = 1060;
    let mut h = three(true, hug_slam_unlocked).await;
    assert_eq!(joined_in(&mut h, PAIRED).await, [None; 3]);
    let once = [Some(1), Some(1), None];
    assert_eq!(joined_in(&mut h, HUG_SLAM).await, once);
}

const BLUE_BLOCK: u32 = 5_049_007;
const STOOL: u32 = 5_040_007;

/// The first player has two blocks and a stool, the second a block.
fn blocks_given(db: &Db, rows: &[PlayerRow]) {
    give(db, rows[0].player_id, BLUE_BLOCK, 1);
    give(db, rows[0].player_id, BLOCK, 1);
    give(db, rows[0].player_id, STOOL, 1);
    give(db, rows[1].player_id, BLOCK, 1);
}

/// Player `i` puts a piece down with its foot at x, on the ground; what they were told.
async fn put(h: &mut Hall, i: usize, item_id: u32, x: i32) -> Vec<Frame> {
    let taken: pb::HandingFurnitureRsp =
        reply(&h.act(i, &pb::HandingFurnitureReq { item_id }).await);
    assert_eq!(taken.status, Status::Ok as i32, "{item_id} taken");
    let req = pb::PlaceFurnitureReq {
        furniture_id: taken.furniture_id,
        furniture_item_id: item_id,
        pos: Some(pb::Vector3 {
            x,
            ..Default::default()
        }),
        ..Default::default()
    };
    let got = h.act(i, &req).await;
    let placed: pb::PlaceFurnitureRsp = reply(&got);
    assert_eq!(placed.status, Status::Ok as i32, "{item_id} put down");
    got
}

/// Player `i` stands on what is at x, then on the ground there; how many falls they were told of.
async fn fall_at(h: &mut Hall, i: usize, x: i32) -> Option<u32> {
    at(h, i, x, HEIGHT, 0).await;
    at(h, i, x, 5, 0).await;
    mission(&h.heard().await[i], kind::BLOCK_FALLS)
}

/// The owner's blocks count as they are put down, in every color. Falling through one counts for
/// whoever falls, through a visitor's as well.
#[tokio::test]
async fn crumble_blocks_count_put_down_and_fallen_through() {
    let mut h = three(true, blocks_given).await;
    let got = put(&mut h, 0, STOOL, 0).await;
    assert_eq!(mission(&got, kind::BLOCKS_PLACED), None, "a stool");
    assert_eq!(fall_at(&mut h, 0, 0).await, None, "from a stool");
    for (n, (item, x)) in (1..).zip([(BLUE_BLOCK, 1_000), (BLOCK, 2_000)]) {
        let got = put(&mut h, 0, item, x).await;
        assert_eq!(mission(&got, kind::BLOCKS_PLACED), Some(n));
        assert_eq!(fall_at(&mut h, 0, x).await, Some(n), "the owner's fall");
    }
    assert_eq!(fall_at(&mut h, 1, 1_000).await, Some(1), "a visitor's fall");
    let got = put(&mut h, 1, BLOCK, 3_000).await;
    assert_eq!(mission(&got, kind::BLOCKS_PLACED), None, "not in their own");
    assert_eq!(fall_at(&mut h, 1, 3_000).await, Some(2), "their own block");
    assert_eq!(fall_at(&mut h, 1, 4_000).await, None, "where none stands");
    h.offline(0).await;
    let without = fall_at(&mut h, 1, 2_000).await;
    assert_eq!(without, Some(3), "in the plaza of someone offline");
}

/// Once the event is over nothing moves its missions.
#[tokio::test]
async fn nothing_counts_after_the_event() {
    let mut h = three(false, |db, rows| {
        hug_slam_unlocked(db, rows);
        blocks_given(db, rows);
    })
    .await;
    assert_eq!(joined_in(&mut h, HUG_SLAM).await, [None; 3]);
    let got = put(&mut h, 0, BLOCK, 1_000).await;
    assert!(missions(&got).is_empty());
    assert_eq!(fall_at(&mut h, 0, 1_000).await, None);
}
