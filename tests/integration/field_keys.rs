//! The keys of the Resource Fields (game::field_keys): where a key leads, what entering costs,
//! and gathering inside.

use bugfield::game::gathering::{GROUP, SCENE};
use bugfield::gamedata::field_keys::LAYOUTS;
use bugfield::proto::pb::item_detail::PackType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::aberrant_fields::{exit, finish};
use crate::common::{
    CHAR, Client, SECOND, TestServer, game_data, give, held, login, next_named, reply_named,
    server_with, shut, until_quiet,
};
use crate::gathering::{gather, node, wear_tool};

const OK: i32 = Status::Ok as i32;
const NONE_HELD: i32 = Status::ItemNotEnough as i32;
const NO_KEY: i32 = Status::DungeonUnlock as i32;

const SPRING: u32 = 711;
const AUTUMN: u32 = 712;
const SUMMER: u32 = 713;
const CAKE: u32 = 715;
/// Serene Nursery, its level, and the field the game does not have.
const NURSERY: u32 = 9_710_301;
const LEVEL: u32 = 10_301;
const CAKE_FIELD: u32 = 9_750_301;
/// The four fields of the seasons' keys.
const SEASONS: [u32; 4] = [NURSERY, 9_720_301, 9_730_301, 9_740_301];
/// An Aberrant Field, entered without a key.
const ABERRANT: u32 = 11_101;
/// A stone node's reward: type 2.
const STONE: i32 = 300_000_101;
const STONE_TYPE: u32 = 2;

/// One player with these keys, one each.
async fn with_keys(
    keys: &[u32],
    prepare: impl FnOnce(&Db, &PlayerRow),
) -> (TestServer, PlayerRow, String) {
    let (srv, mut players) = server_with(&["a"], |db, p| {
        for &key in keys {
            give(db, p[0].player_id, key, 1);
        }
        prepare(db, &p[0]);
    })
    .await;
    let (row, token) = players.remove(0);
    (srv, row, token)
}

async fn use_key(c: &mut Client, item_id: u32) -> (i32, u32) {
    c.send(&pb::ItemUseReq {
        item_id,
        num: 1,
        ..Default::default()
    })
    .await;
    let r: pb::ItemUseRsp = reply_named(c, "ItemUseRsp").await.msg();
    (r.status, r.dungeon_id)
}

async fn enter_as(
    c: &mut Client,
    dungeon_id: u32,
    key: u32,
    team: [u32; 2],
) -> pb::DungeonEnterRsp {
    c.send(&pb::DungeonEnterReq {
        dungeon_id,
        cost_item_id: key,
        char1: team[0],
        char2: team[1],
        ..Default::default()
    })
    .await;
    reply_named(c, "DungeonEnterRsp").await.msg()
}

async fn enter(c: &mut Client, dungeon_id: u32, key: u32) -> pb::DungeonEnterRsp {
    enter_as(c, dungeon_id, key, [CHAR, 0]).await
}

/// How many of these the player holds, by a new login.
async fn left(srv: &TestServer, row: &PlayerRow, token: &str, items: &[u32]) -> Vec<i64> {
    let (_c, frames) = login(srv.gate, row, token).await;
    items.iter().map(|&i| held(&frames, i)).collect()
}

/// Using a key names its field and keeps the key; entering spends it.
#[tokio::test]
async fn a_key_is_spent_on_entering_its_field() {
    let keys = [711, 712, 713, 714];
    let (srv, row, token) = with_keys(&keys, |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    for (key, field) in keys.into_iter().zip(SEASONS) {
        assert_eq!(use_key(&mut c, key).await, (OK, field), "key {key}");
        assert_eq!(use_key(&mut c, key).await, (OK, field), "{key} is kept");
        let r = enter(&mut c, field, key).await;
        assert_eq!(r.status, OK, "field {field}");
        assert_eq!(r.dungeon_data.unwrap().dungeon_id, field);
        let leader = r.team.unwrap().char1.unwrap();
        assert!(leader.pos.is_some(), "{field}: placed at its start");
        let layout = r.current_gather_group_id;
        assert!(LAYOUTS.contains(&layout), "{field}: layout {layout}");
        assert!(r.gather_limits.is_empty(), "{field}: nothing gathered yet");
        exit(&mut c).await;
        assert_eq!(use_key(&mut c, key).await.0, NONE_HELD, "{key} is spent");
        assert_eq!(enter(&mut c, field, key).await.status, NONE_HELD);
    }
    assert_eq!(left(&srv, &row, &token, &keys).await, [0; 4]);
}

#[tokio::test]
async fn a_resource_field_opens_to_its_keys_alone() {
    let gold = 101;
    let (srv, row, token) = with_keys(&[AUTUMN, CAKE], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    for (key, what) in [
        (0, "no key"),
        (AUTUMN, "another field's"),
        (CAKE, "a missing field's"),
        (gold, "gold"),
        (4_000_000_000, "no item"),
    ] {
        assert_eq!(enter(&mut c, NURSERY, key).await.status, NO_KEY, "{what}");
    }
    assert_eq!(enter(&mut c, NURSERY, SPRING).await.status, NONE_HELD);
    assert_eq!(left(&srv, &row, &token, &[AUTUMN, CAKE]).await, [1, 1]);
}

/// A key to a field the game does not have, and one whose own field is shut to the player.
#[tokio::test]
async fn a_key_needs_its_own_field_open() {
    let shut_scene = Status::SceneNotUnlock as i32;
    let keys = [SPRING, CAKE];
    let (srv, row, token) = with_keys(&keys, |db, p| shut(db, p.player_id, 1)).await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    for (key, field) in [(SPRING, NURSERY), (CAKE, CAKE_FIELD)] {
        assert_eq!(use_key(&mut c, key).await, (shut_scene, 0), "key {key}");
        assert_eq!(enter(&mut c, field, key).await.status, NO_KEY, "{field}");
    }
    assert_eq!(left(&srv, &row, &token, &keys).await, [1; 2]);
}

/// One character goes in; a refused team costs nothing.
#[tokio::test]
async fn a_refused_team_keeps_the_key() {
    let (srv, row, token) = with_keys(&[SPRING], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    let full = Status::DungeonTeamFull as i32;
    let two = enter_as(&mut c, NURSERY, SPRING, [CHAR, SECOND]).await;
    assert_eq!(two.status, full);
    let error = Status::DungeonTeamError as i32;
    let nobody = enter_as(&mut c, NURSERY, SPRING, [0, 0]).await;
    assert_eq!(nobody.status, error);
    assert_eq!(enter(&mut c, NURSERY, SPRING).await.status, OK);
}

/// "Challenge Again" asks for no key, so a Resource Field does not start over; the player stays
/// in it. Other dungeons take no key.
#[tokio::test]
async fn a_key_buys_one_visit_to_a_resource_field_only() {
    let (srv, row, token) = with_keys(&[SPRING, AUTUMN], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    assert_eq!(enter(&mut c, NURSERY, SPRING).await.status, OK);
    c.send(&pb::DungeonRepeatEnterReq {
        char1: CHAR,
        ..Default::default()
    })
    .await;
    let again: pb::DungeonRepeatEnterRsp = reply_named(&mut c, "DungeonRepeatEnterRsp").await.msg();
    assert_eq!(again.status, NO_KEY);
    finish(&mut c).await;
    exit(&mut c).await;
    let r = enter(&mut c, ABERRANT, AUTUMN).await;
    assert_eq!((r.status, r.current_gather_group_id), (OK, 0));
    assert_eq!(left(&srv, &row, &token, &[SPRING, AUTUMN]).await, [0, 1]);
}

/// Inside, a gather counts for the field itself and waits in the exploration bag, however full;
/// back in the plaza it is in the bag.
#[tokio::test]
async fn gathering_inside_takes_any_number_of_slots() {
    let (srv, row, token) = with_keys(&[SPRING], |db, p| {
        db.set_temp_pack_max(p.player_id, 0).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    wear_tool(&mut c).await;
    // The same node in a field, whose bag has no slot.
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    until_quiet(&mut c).await;
    let full = gather(&mut c, &node(1, STONE, false)).await;
    assert_eq!(full.status, Status::TempPackIsFull as i32);
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        ..Default::default()
    })
    .await;
    until_quiet(&mut c).await;

    assert_eq!(enter(&mut c, NURSERY, SPRING).await.status, OK);
    for n in 1..=3 {
        let r = gather(&mut c, &node(n, STONE, false)).await;
        assert_eq!((r.status, r.index), (OK, n));
        assert_eq!(r.items[0].pack_type, PackType::TempPack as i32);
        let here = r.scene_gather_limit.unwrap();
        assert_eq!(here.scene_id, LEVEL);
        assert_eq!(here.gather_limits[0].gather_limit_num, n);
    }
    until_quiet(&mut c).await;
    exit(&mut c).await;
    let home: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert!(home.is_clear_temp_pack, "emptied into the bag");
    until_quiet(&mut c).await;
    drop(c);
    let (_c, frames) = login(srv.gate, &row, &token).await;
    let stones: i64 = [20_300_001, 20_300_002]
        .map(|i| held(&frames, i))
        .iter()
        .sum();
    assert_eq!(stones, 3);
}

/// Every layout comes up, and the reply always names one.
#[tokio::test]
async fn a_visit_shows_one_of_the_layouts() {
    let (srv, row, token) = with_keys(&[], |db, p| give(db, p.player_id, SPRING, 100)).await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..100 {
        seen.insert(enter(&mut c, NURSERY, SPRING).await.current_gather_group_id);
        exit(&mut c).await;
    }
    // Missing one of five in a hundred visits: once in a billion.
    assert_eq!(seen, LAYOUTS.into());
}

/// A visit gives what its layout says of a type, counted from 0 in the reply; another type and the
/// next visit have their own. The numbers of the plaza and the fields stay out of it.
#[tokio::test]
async fn a_visit_has_its_layouts_gathers() {
    const PLANTS: i32 = 100_100_001;
    let plants = game_data().gathering.rewards[&(PLANTS as u32)].kind;
    assert_eq!(plants, 0, "a plant node's reward");
    let (srv, row, token) = with_keys(&[SPRING, SUMMER], |db, p| {
        let today = pb::GatherLimit {
            gather_type: STONE_TYPE,
            gather_num: 70,
            gather_limit_num: 70,
            lucky_gather_limit_num: 0,
        };
        let day = crate::common::game_day_start();
        db.put_counter(p.player_id, "gather_day", day).unwrap();
        db.put_record(
            p.player_id,
            System::Life,
            GROUP,
            STONE_TYPE.into(),
            &today.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    wear_tool(&mut c).await;
    for (field, key) in [(NURSERY, SPRING), (SEASONS[2], SUMMER)] {
        let layout = enter(&mut c, field, key).await.current_gather_group_id;
        let given = game_data().gathering.layout(layout).unwrap()[STONE_TYPE as usize].0;
        for n in 1..=given {
            let r = gather(&mut c, &node(n, STONE, false)).await;
            assert_eq!(r.status, OK, "{n} of {given}");
            let group = r.group_gather_limit.unwrap();
            let counted = group.gather_limit.unwrap();
            assert_eq!(
                (group.gather_group_id, counted.gather_limit_num),
                (layout, n)
            );
        }
        let over = gather(&mut c, &node(1, STONE, false)).await;
        assert_eq!(over.status, Status::GatherLimit as i32, "layout {layout}");
        assert_eq!(gather(&mut c, &node(1, PLANTS, false)).await.status, OK);
        exit(&mut c).await;
    }
    // Back in the plaza the day's own count goes on.
    let r = gather(&mut c, &node(1, STONE, false)).await;
    let group = r.group_gather_limit.unwrap();
    let counted = group.gather_limit.unwrap();
    assert_eq!((group.gather_group_id, counted.gather_limit_num), (0, 71));
}

/// 200 gathers of a type a day over all visits, none lucky; another field has its own.
#[tokio::test]
async fn a_resource_field_has_its_own_days_allowance() {
    let allowed = game_data().gathering.allowance(LEVEL).unwrap()[STONE_TYPE as usize].0;
    let (srv, row, token) = with_keys(&[SPRING, SUMMER], |db, p| {
        let id = i64::from(LEVEL * 10 + STONE_TYPE);
        let used = pb::GatherLimit {
            gather_type: STONE_TYPE,
            gather_num: allowed - 1,
            gather_limit_num: allowed - 1,
            lucky_gather_limit_num: 0,
        };
        let day = crate::common::game_day_start();
        db.put_counter(p.player_id, "gather_day", day).unwrap();
        db.put_record(p.player_id, System::Life, SCENE, id, &used.encode_to_vec())
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &row, &token).await;
    wear_tool(&mut c).await;
    let visit = enter(&mut c, NURSERY, SPRING).await;
    assert!(
        visit.gather_limits.is_empty(),
        "the client counts the visit"
    );
    let spent = Status::GatherLimit as i32;
    let lucky = gather(&mut c, &node(1, STONE, true)).await;
    assert_eq!(lucky.status, spent, "no lucky one");
    assert_eq!(gather(&mut c, &node(1, STONE, false)).await.status, OK);
    let more = gather(&mut c, &node(2, STONE, false)).await;
    assert_eq!(more.status, spent, "the day's are used up");
    exit(&mut c).await;
    assert_eq!(enter(&mut c, SEASONS[2], SUMMER).await.status, OK);
    assert_eq!(gather(&mut c, &node(1, STONE, false)).await.status, OK);
}
