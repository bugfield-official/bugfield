//! Monster kill drops.
//!
//! A kill in a field drops one draw of the kill drop pool ([battle] kill_drop_percent, scaled by
//! the kill drop rate) and spends a Combat Drop Point. PickupReq puts a drop into the
//! exploration bag, and drops left on the ground come home by mail.

use std::collections::HashSet;

use bugfield::config::{BattleSettings, FatigueSettings, Settings};
use bugfield::game::kill_drops::KILL_DROP_POOL;
use bugfield::gamedata::PLAZA;
use bugfield::proto::pb::{self, item_detail::PackType};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, System};

use crate::aberrant_fields::{FIELD, enter, exit};
use crate::common::{
    Client, Frame, enter_field, game_data, give, held_in, login, login_main, login_pack,
    next_named, reply_named, server_on_settings, settings,
};

const KILL_POINTS: u32 = 116;
/// A normal monster of the Garden (EMonsterTag Normal).
const MONSTER: u32 = 1009;

/// Kills drop `percent` times in 100 at the full rate; no game day refills the points.
fn drops(percent: u32) -> Settings {
    Settings {
        battle: BattleSettings {
            kill_drop_percent: percent,
            ..settings().battle
        },
        fatigue: FatigueSettings {
            daily_chest_points: 0,
            daily_kill_points: 0,
        },
        ..settings()
    }
}

/// A kill as the client sends it: the frames before the reply, and the reply.
async fn kill(c: &mut Client, monster_id: u32) -> (Vec<Frame>, pb::MonsterDeadRsp) {
    c.send(&pb::MonsterDeadReq {
        monster_id,
        ..Default::default()
    })
    .await;
    let mut before = Vec::new();
    loop {
        let f = c.recv_one().await;
        if f.name == "MonsterDeadRsp" {
            return (before, f.msg());
        }
        before.push(f);
    }
}

async fn pick(c: &mut Client, drop_item_index: u32, pick_index: i32) -> pb::PickupRsp {
    c.send(&pb::PickupReq {
        drop_item_index,
        pick_index,
    })
    .await;
    reply_named(c, "PickupRsp").await.msg()
}

/// The frames that come until the server goes quiet.
async fn until_quiet(c: &mut Client) -> Vec<Frame> {
    let mut got = Vec::new();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        got.push(f);
    }
    got
}

fn ids(items: &[pb::ItemDetail]) -> Vec<u32> {
    let mut ids: Vec<u32> = (items.iter())
        .filter_map(|d| d.main_item.as_ref().map(|i| i.item_id))
        .collect();
    ids.sort_unstable();
    ids
}

/// The kill drop rate a PlayerTiredDropNotice among the frames told, if one did.
fn told(frames: &[Frame]) -> Option<u32> {
    (frames.iter().find(|f| f.name == "PlayerTiredDropNotice")).map(|f| {
        f.msg::<pb::PlayerTiredDropNotice>()
            .drop_rate_info
            .unwrap()
            .kill_drop_rate
    })
}

/// The Combat Drop Points a player holds, read at a fresh login.
async fn points(
    srv_gate: std::net::SocketAddr,
    row: &bugfield::store::PlayerRow,
    token: &str,
) -> i64 {
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, frames) = login(srv_gate, row, token).await;
    held_in(&login_pack(&frames), KILL_POINTS)
}

/// At 100% every field kill drops one draw of the world-level-0 kill pool: a weapon, an armor
/// piece at the player's gear levels, or materials, shown whole (TempStorageArea). It is never a
/// locked weapon, and each drop takes the next index.
#[tokio::test]
async fn every_kill_drops_one_draw_of_the_kill_pool() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 10_000);
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let data = game_data();
    let items = &data.items;
    let groups = items.pool_groups(KILL_DROP_POOL, 0);
    let pool: HashSet<u32> = (groups.iter())
        .flat_map(|&g| items.group_items(g, 10))
        .map(|i| i.item_id)
        .collect();
    let levels = data.equipment.new_levels(10, 0);
    let mut kinds = HashSet::new();
    for n in 1..=60u32 {
        let (_, rsp) = kill(&mut c, MONSTER).await;
        assert_eq!(rsp.status, Status::Ok as i32);
        let dropped = rsp.drop_item.expect("a drop at 100%");
        assert_eq!(dropped.index, n, "the next index");
        assert_eq!(dropped.items.len(), 1, "one draw");
        let d = &dropped.items[0];
        assert_eq!(d.pack_type, PackType::TempStorageArea as i32);
        let info = d.main_item.as_ref().unwrap();
        assert!(
            pool.contains(&info.item_id),
            "{} is in the pool",
            info.item_id
        );
        assert!(
            data.weapon_locks.family(info.item_id).is_none(),
            "{} is a locked weapon",
            info.item_id
        );
        let level = match &info.item {
            Some(pb::item_info::Item::Weapon(w)) => Some(w.level),
            Some(pb::item_info::Item::Armor(a)) => Some(a.level),
            _ => None,
        };
        if let Some(level) = level {
            assert!(levels.contains(&level), "gear level {level} in {levels:?}");
        }
        kinds.insert(info.item_tag);
    }
    let want: HashSet<i32> = [
        pb::EBagItemTag::Weapon,
        pb::EBagItemTag::Armor,
        pb::EBagItemTag::Material,
    ]
    .map(|t| t as i32)
    .into();
    assert_eq!(kinds, want, "each of the pool's groups comes up");
}

/// A drop spends a Combat Drop Point; below 100 points the kill drop rate falls with them,
/// told before the reply, and main data carries it.
#[tokio::test]
async fn each_drop_spends_a_point_and_below_100_the_rate_falls() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 101);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(main.player_drop_rate_info.unwrap().kill_drop_rate, 100);
    enter_field(&mut c).await;

    let (before, rsp) = kill(&mut c, MONSTER).await;
    assert!(rsp.drop_item.is_some());
    assert_eq!(told(&before), None, "101 -> 100 points: still 100%");
    let (before, rsp) = kill(&mut c, MONSTER).await;
    assert!(rsp.drop_item.is_some(), "still 100% at 100 points");
    assert_eq!(told(&before), Some(99), "100 -> 99 points");
    let pack = next_named(&mut c, "PackNotice").await;
    assert_eq!(held_in(&pack.msg(), KILL_POINTS), 99, "after the reply");

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, main, _) = login_main(srv.gate, row, token).await;
    let rates = main.player_drop_rate_info.unwrap();
    assert_eq!((rates.kill_drop_rate, rates.treasure_drop_rate), (99, 10));
}

/// With no points left the rate stays at its floor (10%): kills still drop, about one in ten,
/// and spend nothing.
#[tokio::test]
async fn with_no_points_kills_drop_at_the_floor_and_spend_nothing() {
    let (srv, players) =
        server_on_settings(Db::open_in_memory().unwrap(), &["a"], drops(100), |_, _| {}).await;
    let (row, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(main.player_drop_rate_info.unwrap().kill_drop_rate, 10);
    enter_field(&mut c).await;
    let mut dropped = 0;
    for _ in 0..600 {
        if kill(&mut c, MONSTER).await.1.drop_item.is_some() {
            dropped += 1;
        }
    }
    // 60 expected; four standard deviations either side.
    assert!((31..=89).contains(&dropped), "{dropped} of 600");
    drop(c);
    assert_eq!(points(srv.gate, row, token).await, 0);
}

/// At [battle] kill_drop_percent 0 nothing drops and no point is spent.
#[tokio::test]
async fn at_0_percent_nothing_drops() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(0),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 150);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    for _ in 0..50 {
        assert_eq!(kill(&mut c, MONSTER).await.1.drop_item, None);
    }
    drop(c);
    assert_eq!(points(srv.gate, row, token).await, 150);
}

/// A kill in a dungeon drops nothing, nor does a monster the Monster table does not hold.
#[tokio::test]
async fn a_dungeon_kill_or_an_unknown_monster_drops_nothing() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 1_000);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    enter(&mut c, FIELD).await;
    for _ in 0..10 {
        assert_eq!(
            kill(&mut c, MONSTER).await.1.drop_item,
            None,
            "in a dungeon"
        );
    }
    exit(&mut c).await;
    assert_eq!(
        kill(&mut c, 424_242).await.1.drop_item,
        None,
        "no such monster"
    );
    let back = kill(&mut c, MONSTER).await.1.drop_item;
    assert_eq!(
        back.map(|d| d.index),
        Some(1),
        "back in the field: the first drop"
    );
    drop(c);
    assert_eq!(
        points(srv.gate, row, token).await,
        999,
        "one drop, one point"
    );
}

/// PickupReq{index, -1} takes the whole drop into the exploration bag; the drop is gone after.
/// PickupReq{index, i} takes item i. A drop that isn't there, or an item it doesn't hold, is
/// BAD_REQ and takes nothing.
#[tokio::test]
async fn a_drop_is_picked_up_into_the_exploration_bag() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 1_000);
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let first = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    let second = kill(&mut c, MONSTER).await.1.drop_item.unwrap();

    let bad = |s: pb::PickupRsp| (s.status, s.items.len());
    assert_eq!(
        bad(pick(&mut c, 0, -1).await),
        (Status::BadReq as i32, 0),
        "{{}}: no drop 0"
    );
    assert_eq!(bad(pick(&mut c, 99, -1).await), (Status::BadReq as i32, 0));
    assert_eq!(
        bad(pick(&mut c, first.index, 1).await),
        (Status::BadReq as i32, 0),
        "a one-item drop has no item 1"
    );

    let got = pick(&mut c, first.index, -1).await;
    assert_eq!(got.status, Status::Ok as i32);
    assert_eq!(ids(&got.items), ids(&first.items));
    assert!(
        got.items
            .iter()
            .all(|d| d.pack_type == PackType::TempPack as i32),
        "into the exploration bag: {got:?}"
    );
    assert_eq!(
        pick(&mut c, first.index, -1).await.status,
        Status::BadReq as i32,
        "picked up: gone"
    );
    let got = pick(&mut c, second.index, 0).await;
    assert_eq!(ids(&got.items), ids(&second.items), "item 0 alone");
    assert_eq!(
        pick(&mut c, second.index, -1).await.status,
        Status::BadReq as i32,
        "its only item taken: gone"
    );
}

/// A full exploration bag refuses the pickup (TEMP_PACK_IS_FULL) and the drop stays on the
/// ground; it comes home by mail.
#[tokio::test]
async fn a_full_exploration_bag_refuses_and_the_drop_stays() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            let id = rows[0].player_id;
            give(db, id, KILL_POINTS, 1_000);
            for slot in 0..53u32 {
                let info = pb::ItemInfo {
                    item_id: 1_102_202,
                    item_tag: pb::EBagItemTag::Weapon as i32,
                    temp_pack_index: slot,
                    ..Default::default()
                };
                db.put_record(id, System::TempPack, 0, slot.into(), &info.encode_to_vec())
                    .unwrap();
            }
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let dropped = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    for _ in 0..2 {
        assert_eq!(
            pick(&mut c, dropped.index, -1).await.status,
            Status::TempPackIsFull as i32
        );
    }
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    assert_eq!(mailed(&until_quiet(&mut c).await), [ids(&dropped.items)]);
}

/// The rewards of the mails these frames deliver.
fn mailed(frames: &[Frame]) -> Vec<Vec<u32>> {
    (frames.iter())
        .filter(|f| f.name == "ReceiveMailNotice")
        .map(|f| ids(&f.msg::<pb::ReceiveMailNotice>().mail.unwrap().reward))
        .collect()
}

/// What the player left on the ground comes by mail once home, one mail per drop in the order
/// they dropped; a picked-up drop does not. A dungeon on the way does not lose them.
#[tokio::test]
async fn drops_left_on_the_ground_are_mailed_home() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 1_000);
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let picked = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    let left_a = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    let left_b = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    assert_eq!(
        pick(&mut c, picked.index, -1).await.status,
        Status::Ok as i32
    );
    enter(&mut c, FIELD).await;
    exit(&mut c).await;
    assert!(
        mailed(&until_quiet(&mut c).await).is_empty(),
        "not home yet"
    );
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    assert_eq!(
        mailed(&until_quiet(&mut c).await),
        [ids(&left_a.items), ids(&left_b.items)]
    );
    assert_eq!(
        pick(&mut c, left_a.index, -1).await.status,
        Status::BadReq as i32,
        "mailed: off the ground"
    );
}

/// The drop index goes on across logins.
#[tokio::test]
async fn the_drop_index_goes_on_across_logins() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        drops(100),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 1_000);
        },
    )
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    assert_eq!(kill(&mut c, MONSTER).await.1.drop_item.unwrap().index, 1);
    assert_eq!(kill(&mut c, MONSTER).await.1.drop_item.unwrap().index, 2);
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    let dropped = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    assert_eq!(dropped.index, 3);
    assert_eq!(
        pick(&mut c, 1, -1).await.status,
        Status::BadReq as i32,
        "the last session's drops are gone"
    );
}
