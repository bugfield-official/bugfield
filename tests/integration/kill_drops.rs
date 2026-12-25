//! Monster kill drops.
//!
//! A kill in a field drops one draw of its list, an elite's or a boss's one of every group
//! ([battle] kill_drop_percent, scaled by the kill drop rate), for a Combat Drop Point each. PickupReq puts a drop into the
//! exploration bag, and drops left on the ground come home by mail.

use std::collections::HashSet;

use bugfield::config::{BattleSettings, FatigueSettings, Settings};
use bugfield::game::kill_drops::pool;
use bugfield::gamedata::PLAZA;
use bugfield::proto::pb::{self, EMonsterTag, item_detail::PackType};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, System};

use crate::aberrant_fields::{FIELD, enter, exit};
use crate::common::{
    Client, Frame, enter_field, game_data, give, held_in, login, login_main, login_pack,
    next_named, reply_named, server_on_settings, settings, until_quiet,
};

const KILL_POINTS: u32 = 116;
/// A normal monster of the Garden (EMonsterTag Normal).
const MONSTER: u32 = 1009;
/// An elite and a boss, with the size of their lists.
const ELITE: u32 = 1203;
const BOSS: u32 = 1010;
const ELITE_LIST: i64 = 5;
const BOSS_LIST: i64 = 8;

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
    let groups = items.pool_groups(pool(EMonsterTag::Normal), 0);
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

/// A server at 100% and a player in a field with this many points.
async fn in_a_field(
    points: i64,
) -> (
    crate::common::TestServer,
    bugfield::store::PlayerRow,
    String,
    Client,
) {
    let db = Db::open_in_memory().unwrap();
    let (srv, mut players) = server_on_settings(db, &["a"], drops(100), |db, rows| {
        give(db, rows[0].player_id, KILL_POINTS, points);
    })
    .await;
    let (row, token) = players.remove(0);
    let (mut c, _) = login(srv.gate, &row, &token).await;
    enter_field(&mut c).await;
    (srv, row, token, c)
}

/// An elite and a boss drop one item of every group of their own list, in one drop, for a point
/// a group.
#[tokio::test]
async fn an_elite_and_a_boss_drop_their_whole_list() {
    let (srv, row, token, mut c) = in_a_field(10_000).await;
    let items = &game_data().items;
    let kinds = [
        (ELITE, EMonsterTag::Elite, ELITE_LIST),
        (BOSS, EMonsterTag::Boss, BOSS_LIST),
    ];
    for (monster, kind, size) in kinds {
        let groups = items.pool_groups(pool(kind), 0);
        assert_eq!(groups.len() as i64, size);
        for _ in 0..20 {
            let dropped = kill(&mut c, monster).await.1.drop_item.expect("a drop");
            assert_eq!(dropped.items.len() as i64, size, "{kind:?}");
            for (d, &g) in dropped.items.iter().zip(groups) {
                assert_eq!(d.pack_type, PackType::TempStorageArea as i32);
                let item = d.main_item.as_ref().unwrap().item_id;
                let mut of_group = items.group_items(g, 10).into_iter();
                assert!(of_group.any(|i| i.item_id == item), "{item} of group {g}");
                let family = game_data().weapon_locks.family(item);
                assert!(family.is_none(), "{item} is a locked weapon");
            }
        }
    }
    let next = kill(&mut c, MONSTER).await.1.drop_item.unwrap();
    assert_eq!((next.index, next.items.len()), (41, 1), "one index a drop");
    drop(c);
    let spent = 20 * (ELITE_LIST + BOSS_LIST) + 1;
    assert_eq!(points(srv.gate, &row, &token).await, 10_000 - spent);
}

/// With fewer points than a list costs, what is left is spent and the drop stays whole.
#[tokio::test]
async fn a_whole_list_costs_no_more_points_than_are_left() {
    let (srv, row, token, mut c) = in_a_field(3).await;
    // At 3 points the rate is at its floor: 1 kill in 10 drops.
    let mut dropped = None;
    for _ in 0..600 {
        dropped = kill(&mut c, ELITE).await.1.drop_item;
        if dropped.is_some() {
            break;
        }
    }
    assert_eq!(dropped.unwrap().items.len() as i64, ELITE_LIST);
    drop(c);
    assert_eq!(points(srv.gate, &row, &token).await, 0);
}

/// Below 100 points an elite's drop lowers the rate by its whole cost.
#[tokio::test]
async fn an_elites_drop_lowers_the_rate_by_its_cost() {
    let (_srv, _, _, mut c) = in_a_field(102).await;
    let (before, rsp) = kill(&mut c, ELITE).await;
    assert!(rsp.drop_item.is_some());
    assert_eq!(told(&before), Some(97), "102 -> 97 points");
}

/// An elite's drop is picked up one item at a time or whole; what is left comes in one mail.
#[tokio::test]
async fn an_elites_drop_is_picked_up_in_parts() {
    let (_srv, _, _, mut c) = in_a_field(1_000).await;
    let dropped = kill(&mut c, ELITE).await.1.drop_item.unwrap();
    let one = pick(&mut c, dropped.index, 1).await;
    assert_eq!(ids(&one.items), ids(&dropped.items[1..2]));
    let past = pick(&mut c, dropped.index, 4).await;
    assert_eq!(past.status, Status::BadReq as i32, "four are left");
    let mut left = dropped.items.clone();
    left.remove(1);
    let rest = pick(&mut c, dropped.index, -1).await;
    assert_eq!(ids(&rest.items), ids(&left));
    until_quiet(&mut c).await;

    let behind = kill(&mut c, ELITE).await.1.drop_item.unwrap();
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    assert_eq!(mailed(&until_quiet(&mut c).await), [ids(&behind.items)]);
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
    for monster in [MONSTER, ELITE, BOSS].repeat(20) {
        assert_eq!(kill(&mut c, monster).await.1.drop_item, None);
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
        assert_eq!(kill(&mut c, ELITE).await.1.drop_item, None);
        assert_eq!(kill(&mut c, BOSS).await.1.drop_item, None);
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
