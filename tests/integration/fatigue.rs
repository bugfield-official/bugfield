//! Exploration fatigue: each chest that appears takes a Treasure Chest Spawn Point, and the
//! chest drop rate is the points in percent, at most 100 and at least 10 (101 points: 100%,
//! 99 points: 99%); the kill drop rate likewise of the Combat Drop Points (kills: kill_drops).
//! A game day raises both kinds of points.

use bugfield::config::{FatigueSettings, Settings};
use bugfield::proto::pb::{self, BattleState, TreasureBoxType};
use bugfield::store::Db;

use crate::chests::open;
use crate::common::{
    Client, Frame, enter_field, field_chests, give, held_in, login_main, login_pack,
    server_on_settings, settings,
};

const CHEST_POINTS: u32 = 115;
const KILL_POINTS: u32 = 116;
const CHEST: u32 = 74; // A field chest of Garden (scene 1)

/// Settings whose game day refills nothing, so a test sets the points itself.
fn no_refill() -> Settings {
    Settings {
        fatigue: FatigueSettings {
            daily_chest_points: 0,
            daily_kill_points: 0,
        },
        ..settings()
    }
}

fn chest_rate(main: &pb::PlayerMainDataRsp) -> u32 {
    main.player_drop_rate_info.unwrap().treasure_drop_rate
}

/// A won field mission as the client sends it; the frames up to its reply.
async fn win(c: &mut Client) -> Vec<Frame> {
    c.send(&pb::FlagBattleStateUpdateReq {
        battle_id: 110_250,
        battle_state: BattleState::Finish as i32,
        mission_type: 0,
    })
    .await;
    let mut frames = Vec::new();
    while frames
        .last()
        .is_none_or(|f: &Frame| f.name != "FlagBattleStateUpdateRsp")
    {
        frames.push(c.recv_one().await);
    }
    frames
}

/// The chest rate a PlayerTiredDropNotice among the frames told, if one did.
fn told(frames: &[Frame]) -> Option<u32> {
    (frames.iter().find(|f| f.name == "PlayerTiredDropNotice")).map(|f| {
        f.msg::<pb::PlayerTiredDropNotice>()
            .drop_rate_info
            .unwrap()
            .treasure_drop_rate
    })
}

#[tokio::test]
async fn each_chest_takes_a_point_and_below_100_the_rate_falls() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        no_refill(),
        |db, rows| {
            give(db, rows[0].player_id, CHEST_POINTS, 101);
            give(db, rows[0].player_id, KILL_POINTS, 100);
            field_chests(db, rows[0].player_id, [CHEST]);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(chest_rate(&main), 100);
    enter_field(&mut c).await;

    let frames = win(&mut c).await;
    assert_eq!(told(&frames), None, "101 -> 100 points: still 100%");
    let frames = win(&mut c).await;
    assert_eq!(
        told(&frames),
        Some(99),
        "100 -> 99 points, told before the reply"
    );
    let rsp: pb::FlagBattleStateUpdateRsp = frames.last().unwrap().msg();
    let dropped = rsp.dynamic_treasure_box_base_info.unwrap().index;

    // Opening the dropped chest takes nothing; a field chest takes the next point.
    open(&mut c, TreasureBoxType::Dynamic, dropped).await;
    c.send(&pb::TreasureBoxOpenReq {
        box_type: TreasureBoxType::Static as i32,
        treasure_box_index: CHEST,
        ..Default::default()
    })
    .await;
    let mut frames = Vec::new();
    while frames
        .last()
        .is_none_or(|f: &Frame| f.name != "TreasureBoxOpenRsp")
    {
        frames.push(c.recv_one().await);
    }
    assert_eq!(told(&frames), Some(98));

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(chest_rate(&main), 98, "kept");
    assert_eq!(
        main.player_drop_rate_info.unwrap().kill_drop_rate,
        100,
        "chests take no Combat Drop Point"
    );
}

/// Both rates stop at 10% (BattleDrop/TreasureDrop_Decay_LowerLimit), with few points or none.
#[tokio::test]
async fn the_rates_stop_at_10_percent() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a", "b"],
        no_refill(),
        |db, rows| {
            give(db, rows[0].player_id, CHEST_POINTS, 5);
            give(db, rows[0].player_id, KILL_POINTS, 5);
        },
    )
    .await;
    for (row, token) in &players {
        let (_, main, _) = login_main(srv.gate, row, token).await;
        let rates = main.player_drop_rate_info.unwrap();
        assert_eq!((rates.treasure_drop_rate, rates.kill_drop_rate), (10, 10));
    }
}

/// The kill drop rate is its points in percent too: 100 and more 100%, 99 points 99%, 50 50%.
#[tokio::test]
async fn the_kill_rate_follows_its_points() {
    let held = [150, 100, 99, 50];
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a", "b", "c", "d"],
        no_refill(),
        |db, rows| {
            for (row, n) in rows.iter().zip(held) {
                give(db, row.player_id, KILL_POINTS, n);
            }
        },
    )
    .await;
    for ((row, token), want) in players.iter().zip([100, 100, 99, 50]) {
        let (_, main, _) = login_main(srv.gate, row, token).await;
        assert_eq!(main.player_drop_rate_info.unwrap().kill_drop_rate, want);
    }
}

/// A game day raises the Combat Drop Points to [fatigue] daily_kill_points (235) along with the
/// chest points (140), in the login's bag; a player holding more keeps them.
#[tokio::test]
async fn a_game_day_raises_the_kill_points_to_235_and_keeps_more() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a", "b"],
        settings(),
        |db, rows| {
            give(db, rows[1].player_id, KILL_POINTS, 300);
            give(db, rows[1].player_id, CHEST_POINTS, 150);
        },
    )
    .await;
    for ((row, token), want) in players.iter().zip([(235, 140), (300, 150)]) {
        let (_, main, frames) = login_main(srv.gate, row, token).await;
        let bag = login_pack(&frames);
        assert_eq!(
            (held_in(&bag, KILL_POINTS), held_in(&bag, CHEST_POINTS)),
            want
        );
        let rates = main.player_drop_rate_info.unwrap();
        assert_eq!((rates.kill_drop_rate, rates.treasure_drop_rate), (100, 100));
    }
}

/// A game day raises the points to [fatigue] daily_chest_points (140): a player with none
/// logs in at 100%, and 40 chests later still is.
#[tokio::test]
async fn a_game_day_raises_the_points_to_140() {
    let (srv, players) =
        server_on_settings(Db::open_in_memory().unwrap(), &["a"], settings(), |_, _| {}).await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(chest_rate(&main), 100);
    enter_field(&mut c).await;
    for n in 1..=41 {
        let frames = win(&mut c).await;
        let want = (n == 41).then_some(99);
        assert_eq!(told(&frames), want, "after {n} chests");
    }
}
