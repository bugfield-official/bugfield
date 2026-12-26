//! Exploration fatigue: each chest that appears takes a Treasure Chest Spawn Point, and the
//! chest drop rate is the points in percent, at most 100 and at least 10 (101 points: 100%,
//! 99 points: 99%); the kill drop rate likewise of the Combat Drop Points (kills: kill_drops).
//! A game day raises both kinds of points.

use bugfield::config::{FatigueSettings, Settings};
use bugfield::proto::pb::{self, BattleState, TreasureBoxType};
use bugfield::store::Db;

use crate::chests::open;
use crate::common::{
    Client, Frame, enter_field, field_chests, game_data, give, held_in, login_main, login_pack,
    server_on_settings, server_with, settings,
};

const CHEST_POINTS: u32 = 115;
const KILL_POINTS: u32 = 116;
const GOLD: u32 = 101;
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

/// The gold a chest showed, and the rarity of each of its modules.
fn gold_and_modules(o: &pb::TreasureBoxOpenRsp) -> (i64, Vec<u32>) {
    let items = &game_data().items;
    let main = || o.items.iter().filter_map(|d| d.main_item.as_ref());
    let gold = main().find_map(|m| match &m.item {
        Some(pb::item_info::Item::BaseItem(b)) if m.item_id == GOLD => Some(b.num),
        _ => None,
    });
    let modules = (main().filter(|m| m.item_tag == pb::EBagItemTag::Armor as i32))
        .map(|m| items.quality(m.item_id))
        .collect();
    (gold.unwrap_or(0), modules)
}

/// A field chest holds what the drop rate before its own point says; one dropped by a fight, what
/// the rate was as it dropped, whenever it is opened. At 10% hardly anything but gold is left.
#[tokio::test]
async fn a_chest_holds_what_the_drop_rate_says_as_it_appears() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a", "poor"],
        no_refill(),
        |db, rows| {
            for (row, points) in rows.iter().zip([101, 3]) {
                db.set_level_exp(row.player_id, 50, 0).unwrap();
                give(db, row.player_id, CHEST_POINTS, points);
                field_chests(db, row.player_id, 0..60);
            }
        },
    )
    .await;
    let (mut c, _, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    // 101 points: this one drops at 100%, and is opened last.
    let frames = win(&mut c).await;
    let won: pb::FlagBattleStateUpdateRsp = frames.last().unwrap().msg();
    let dropped = won.dynamic_treasure_box_base_info.unwrap().index;
    for (index, rate) in (0..42).zip((59..=100).rev()) {
        let o = open(&mut c, TreasureBoxType::Static, index).await;
        assert_eq!(gold_and_modules(&o).0, 40 * rate / 100, "{rate}%");
    }
    let o = open(&mut c, TreasureBoxType::Dynamic, dropped).await;
    assert_eq!(gold_and_modules(&o).0, 40, "as it dropped");

    let (mut c, _, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    enter_field(&mut c).await;
    let mut others = 0;
    for index in 0..60 {
        let o = open(&mut c, TreasureBoxType::Static, index).await;
        assert_eq!(gold_and_modules(&o).0, 4, "10% with 3 points and with none");
        others += o.items.len() - 1;
    }
    assert!(others < 45, "about 14 things in 60 chests: {others}");
}

/// Nine modules without a gold one are counted over logins: the next is gold.
#[tokio::test]
async fn the_count_to_a_gold_module_is_kept() {
    const COUNT: &str = "chest_modules_since_gold";
    let (srv, players) = server_with(&["a"], |db, rows| {
        db.set_level_exp(rows[0].player_id, 50, 0).unwrap();
        db.put_counter(rows[0].player_id, COUNT, 9).unwrap();
        field_chests(db, rows[0].player_id, 0..60);
    })
    .await;
    let (row, token) = &players[0];
    let mut chests = 0..60;
    let mut since = 9;
    for login in 1..=3 {
        let (mut c, _, _) = login_main(srv.gate, row, token).await;
        enter_field(&mut c).await;
        for index in chests.by_ref().take(20) {
            let o = open(&mut c, TreasureBoxType::Static, index).await;
            for rarity in gold_and_modules(&o).1 {
                since = if rarity == 4 { 0 } else { since + 1 };
                assert!(since < 10, "login {login}, chest {index}");
            }
        }
        drop(c);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}
