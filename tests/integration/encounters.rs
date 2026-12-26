//! Field encounters appear, cool down after a clear (left out of the list until then, for that
//! player alone), and a failed one stays available. One started while it cools down is a battle
//! like any other. Each appearance carries a dropped chest or not ([battle]
//! encounter_chest_percent), shown on the encounter (boxId) and dropped only by a won one that
//! carries it.

use std::collections::HashMap;

use bugfield::config::{BattleSettings, FatigueSettings, Settings};
use bugfield::log::unix_now;
use bugfield::proto::Status;
use bugfield::proto::pb::{self, BattleState};
use bugfield::store::{Db, EncounterRow};

use crate::common::{
    Client, Frame, game_data, give, held_in, login, login_pack, next_named, server,
    server_on_settings, settings,
};

/// The dropped chest an encounter shows it carries.
const DROP_BOX: u32 = 300_000;
const CHEST_POINTS: u32 = 115;

/// Encounters carry a chest `percent` times in 100; no game day refills the points.
fn chests(percent: u32) -> Settings {
    Settings {
        battle: BattleSettings {
            encounter_chest_percent: percent,
            ..settings().battle
        },
        fatigue: FatigueSettings {
            daily_chest_points: 0,
            daily_kill_points: 0,
        },
        ..settings()
    }
}

async fn info_boxes(c: &mut Client, ids: &[u32]) -> Vec<(u32, i32, u32)> {
    c.send(&pb::BattleEncounterInfoReq {
        encounter_ids: ids.to_vec(),
    })
    .await;
    let r = next_named(c, "BattleEncounterInfoRsp")
        .await
        .msg::<pb::BattleEncounterInfoRsp>();
    r.encounters
        .iter()
        .map(|e| (e.battle_id, e.state, e.box_id))
        .collect()
}

async fn info(c: &mut Client, ids: &[u32]) -> Vec<(u32, i32)> {
    (info_boxes(c, ids).await.into_iter())
        .map(|(id, state, _)| (id, state))
        .collect()
}

async fn update_rsp(
    c: &mut Client,
    id: u32,
    state: BattleState,
) -> (Vec<Frame>, pb::BattleEncounterStateUpdateRsp) {
    c.send(&pb::BattleEncounterStateUpdateReq {
        encounter_id: id,
        battle_state: state as i32,
    })
    .await;
    let mut before = Vec::new();
    loop {
        let f = c.recv_one().await;
        if f.name == "BattleEncounterStateUpdateRsp" {
            return (before, f.msg());
        }
        before.push(f);
    }
}

async fn update(c: &mut Client, id: u32, state: BattleState) -> (i32, i32) {
    let r = update_rsp(c, id, state).await.1;
    (r.status, r.encounter.map_or(-1, |e| e.state))
}

#[tokio::test]
async fn a_cleared_encounter_cools_down() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (start, close, ok) = (
        BattleState::Start as i32,
        BattleState::Close as i32,
        Status::Ok as i32,
    );

    assert_eq!(
        info(&mut c, &[1001, 1002, 424_242]).await,
        [(1001, start), (1002, start)]
    );
    assert_eq!(update(&mut c, 1001, BattleState::Start).await, (ok, start));
    let finish = BattleState::Finish as i32;
    assert_eq!(
        update(&mut c, 1001, BattleState::Finish).await,
        (ok, finish)
    );
    assert_eq!(update(&mut c, 1002, BattleState::Fail).await, (ok, close));
    // 1001 cools down for its CD (600 s) and is left out; the failed 1002 may appear again.
    assert_eq!(
        info_boxes(&mut c, &[1001, 1002]).await,
        [(1002, start, DROP_BOX)]
    );
}

/// A win while it cools down gives the EXP and the chest, and starts the cooldown anew.
#[tokio::test]
async fn an_encounter_started_while_it_cools_down_is_a_battle_like_any_other() {
    const ID: u32 = 1001;
    let half = i64::from(game_data().encounters[&ID]) / 2;
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        chests(100),
        |db, rows| {
            let cleared = EncounterRow {
                encounter_id: ID,
                state: BattleState::Finish as i32,
                finished_at: unix_now() - half,
            };
            db.put_encounter(rows[0].player_id, &cleared).unwrap();
            give(db, rows[0].player_id, CHEST_POINTS, 120);
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(info(&mut c, &[ID]).await, [], "cooling down");

    for _ in 0..2 {
        let (_, r) = update_rsp(&mut c, ID, BattleState::Start).await;
        assert_eq!(r.status, Status::Ok as i32);
        let shown = r.encounter.unwrap();
        assert_eq!(
            (shown.state, shown.box_id),
            (BattleState::Start as i32, DROP_BOX)
        );
        let (before, r) = update_rsp(&mut c, ID, BattleState::Finish).await;
        assert_eq!(r.status, Status::Ok as i32);
        assert!(r.dynamic_treasure_box_base_info.is_some(), "its chest");
        assert!(
            before.iter().any(|f| f.name == "TeamCharExpUpdateNotice"),
            "the team's EXP"
        );
        assert_eq!(info(&mut c, &[ID]).await, [], "cooling down again");
    }
}

/// The cooldown is the player's own, lasts over a new login and ends by itself.
#[tokio::test]
async fn a_cooldown_is_the_players_own_and_ends() {
    const COOLING: u32 = 1001;
    const OVER: u32 = 1002;
    let cd = i64::from(game_data().encounters[&COOLING]);
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a", "b"],
        chests(0),
        |db, rows| {
            for (encounter_id, ago) in [(COOLING, cd / 2), (OVER, cd + 1)] {
                let cleared = EncounterRow {
                    encounter_id,
                    state: BattleState::Finish as i32,
                    finished_at: unix_now() - ago,
                };
                db.put_encounter(rows[0].player_id, &cleared).unwrap();
            }
        },
    )
    .await;
    let start = BattleState::Start as i32;
    let ok = Status::Ok as i32;

    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(info(&mut a, &[COOLING, OVER]).await, [(OVER, start)]);
    assert_eq!(update(&mut a, OVER, BattleState::Start).await, (ok, start));

    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        info(&mut b, &[COOLING, OVER]).await,
        [(COOLING, start), (OVER, start)]
    );
    assert_eq!(
        update(&mut b, COOLING, BattleState::Start).await,
        (ok, start)
    );
}

/// Carrying a chest: shown in the list and at the start, dropped when won, taking a chest
/// point.
#[tokio::test]
async fn an_encounter_that_carries_a_chest_drops_it_when_won() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        chests(100),
        |db, rows| {
            give(db, rows[0].player_id, CHEST_POINTS, 120);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let start = BattleState::Start as i32;
    assert_eq!(info_boxes(&mut c, &[1001]).await, [(1001, start, DROP_BOX)]);
    let (_, r) = update_rsp(&mut c, 1001, BattleState::Start).await;
    assert_eq!(r.encounter.unwrap().box_id, DROP_BOX);
    let (_, r) = update_rsp(&mut c, 1001, BattleState::Finish).await;
    let chest = r
        .dynamic_treasure_box_base_info
        .expect("the chest it carried");
    assert_eq!(chest.box_id, DROP_BOX);
    // Never asked about: decided at its start.
    let (_, r) = update_rsp(&mut c, 1002, BattleState::Start).await;
    assert_eq!(r.encounter.unwrap().box_id, DROP_BOX);
    let (_, r) = update_rsp(&mut c, 1002, BattleState::Finish).await;
    assert!(r.dynamic_treasure_box_base_info.is_some());

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, frames) = login(srv.gate, row, token).await;
    assert_eq!(
        held_in(&login_pack(&frames), CHEST_POINTS),
        118,
        "a point a chest"
    );
}

/// Carrying none: nothing shown, a win drops nothing and takes no chest point (the team's EXP
/// and the clear still count).
#[tokio::test]
async fn an_encounter_without_a_chest_drops_none() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        chests(0),
        |db, rows| {
            give(db, rows[0].player_id, CHEST_POINTS, 120);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let start = BattleState::Start as i32;
    assert_eq!(info_boxes(&mut c, &[1001]).await, [(1001, start, 0)]);
    let (_, r) = update_rsp(&mut c, 1001, BattleState::Start).await;
    assert_eq!(r.encounter.unwrap().box_id, 0);
    let (before, r) = update_rsp(&mut c, 1001, BattleState::Finish).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.dynamic_treasure_box_base_info, None);
    assert!(
        before.iter().any(|f| f.name == "TeamCharExpUpdateNotice"),
        "the team's EXP all the same"
    );
    assert_eq!(info(&mut c, &[1001]).await, [], "cleared");

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, frames) = login(srv.gate, row, token).await;
    assert_eq!(held_in(&login_pack(&frames), CHEST_POINTS), 120);
}

/// Whether an encounter carries a chest is decided once per appearance: asking again, starting
/// it or losing it keeps it.
#[tokio::test]
async fn a_chest_is_decided_once_per_appearance() {
    let (srv, players) =
        server_on_settings(Db::open_in_memory().unwrap(), &["a"], chests(50), |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut ids: Vec<u32> = game_data().encounters.keys().copied().collect();
    ids.sort_unstable();
    let first: HashMap<u32, u32> = (info_boxes(&mut c, &ids).await.into_iter())
        .map(|(id, _, b)| (id, b))
        .collect();
    let again: HashMap<u32, u32> = (info_boxes(&mut c, &ids).await.into_iter())
        .map(|(id, _, b)| (id, b))
        .collect();
    assert_eq!(first, again, "asked again: the same chests");
    let carried = first.values().filter(|&&b| b == DROP_BOX).count();
    assert!(
        carried > 0 && carried < first.len(),
        "some carry one, some don't"
    );
    let (&with, _) = first.iter().find(|(_, b)| **b == DROP_BOX).unwrap();
    let (&without, _) = first.iter().find(|(_, b)| **b == 0).unwrap();
    for id in [with, without] {
        assert_eq!(
            update(&mut c, id, BattleState::Start).await.0,
            Status::Ok as i32
        );
        assert_eq!(
            update(&mut c, id, BattleState::Fail).await.0,
            Status::Ok as i32
        );
        let (_, _, b) = info_boxes(&mut c, &[id]).await[0];
        assert_eq!(b, first[&id], "lost: the same appearance");
    }
}

/// At the real setting (10) about one encounter in ten carries a chest.
#[tokio::test]
async fn about_one_encounter_in_ten_carries_a_chest() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        chests(BattleSettings::default().encounter_chest_percent),
        |_, _| {},
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let ids: Vec<u32> = game_data().encounters.keys().copied().collect();
    let listed = info_boxes(&mut c, &ids).await;
    let carried = listed.iter().filter(|(_, _, b)| *b == DROP_BOX).count();
    // 10% of all encounters; four standard deviations either side.
    let n = listed.len() as f64;
    let (mean, sd) = (n * 0.1, (n * 0.1 * 0.9).sqrt());
    let range = (mean - 4.0 * sd).floor() as usize..=(mean + 4.0 * sd).ceil() as usize;
    assert!(
        range.contains(&carried),
        "{carried} of {} carry a chest ({range:?})",
        listed.len()
    );
}
