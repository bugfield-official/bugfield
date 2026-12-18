//! The exploration bag: what a field chest gives waits in it (currency apart) until the player
//! is back in the plaza, where it moves into the inventory; a field chest keeps what was not
//! picked up (lost items by mail: lost_items); a full bag refuses the pickup.

use bugfield::gamedata::PLAZA;
use bugfield::proto::pb::{self, TreasureBoxType, item_detail::PackType};
use bugfield::proto::{Message, Status};
use bugfield::store::System;

use crate::chests::{gear, open, pickup};
use crate::common::{Client, Frame, enter_field, field_chests, login, server_with};

const CHESTS: u32 = 60;
const CURRENCY: i32 = pb::EBagItemTag::Currency as i32;

fn waits(d: &pb::ItemDetail) -> bool {
    d.main_item.as_ref().is_some_and(|i| i.item_tag != CURRENCY)
}

/// Open chests from `from` on until one holds something besides currency; its index and
/// contents.
async fn chest_with_more_than_currency(c: &mut Client, from: u32) -> (u32, Vec<pb::ItemDetail>) {
    for index in from..CHESTS {
        let o = open(c, TreasureBoxType::Static, index).await;
        assert_eq!(o.status, Status::Ok as i32);
        if o.items.iter().any(waits) {
            return (index, o.items);
        }
    }
    panic!("no chest from {from} on held more than currency");
}

/// Into the plaza: the frames up to and including the scene change's reply.
async fn go_home(c: &mut Client) -> Vec<Frame> {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == "ChangeSceneChannelRsp";
        got.push(f);
        if done {
            return got;
        }
    }
}

fn item_ids(items: impl IntoIterator<Item = pb::ItemDetail>) -> Vec<u32> {
    let mut ids: Vec<u32> = items
        .into_iter()
        .filter_map(|d| d.main_item.map(|i| i.item_id))
        .collect();
    ids.sort_unstable();
    ids
}

#[tokio::test]
async fn field_pickups_wait_in_the_exploration_bag_until_the_plaza() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        field_chests(db, rows[0].player_id, 0..CHESTS)
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let (picked, shown) = chest_with_more_than_currency(&mut c, 0).await;
    let p = pickup(&mut c, TreasureBoxType::Static, picked).await;
    assert_eq!(p.status, Status::Ok as i32);
    for d in &p.items {
        let in_temp_pack = d.pack_type == PackType::TempPack as i32;
        assert_eq!(
            in_temp_pack,
            waits(d),
            "currency straight to the bag: {d:?}"
        );
    }
    let waiting: Vec<_> = shown.into_iter().filter(waits).collect();

    let (left, kept) = chest_with_more_than_currency(&mut c, picked + 1).await;
    let home = go_home(&mut c).await;
    let names: Vec<_> = home.iter().map(|f| f.name).collect();
    let clear = home
        .iter()
        .filter(|f| f.name == "PackNotice")
        .map(|f| f.msg::<pb::PackNotice>())
        .find(|n| n.is_clear_temp_pack)
        .unwrap_or_else(|| panic!("no clearing PackNotice before the reply: {names:?}"));
    assert_eq!(
        item_ids(clear.items),
        item_ids(waiting),
        "the bag's items, home"
    );
    assert!(
        home.iter().all(|f| f.name != "ReceiveMailNotice"),
        "a field chest's contents are not mailed: {names:?}"
    );

    // Back in the field: chest `left` still shows what it held, gear as rolled, and gives it.
    enter_field(&mut c).await;
    let reopened = open(&mut c, TreasureBoxType::Static, left).await;
    assert_eq!(reopened.status, Status::Ok as i32);
    let as_rolled = |items: &[pb::ItemDetail]| items.iter().filter_map(gear).collect::<Vec<_>>();
    assert_eq!(item_ids(reopened.items.clone()), item_ids(kept.clone()));
    assert_eq!(
        as_rolled(&reopened.items),
        as_rolled(&kept),
        "gear as shown"
    );
    let p = pickup(&mut c, TreasureBoxType::Static, left).await;
    assert_eq!(p.status, Status::Ok as i32);
    assert_eq!(item_ids(p.items), item_ids(kept), "chest {left}'s contents");

    let again = go_home(&mut c).await;
    assert!(
        again.iter().all(|f| f.name != "ReceiveMailNotice"),
        "nothing mailed"
    );
}

#[tokio::test]
async fn a_full_exploration_bag_refuses_the_pickup() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let id = rows[0].player_id;
        field_chests(db, id, 0..CHESTS);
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
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let (index, _) = chest_with_more_than_currency(&mut c, 0).await;
    let p = pickup(&mut c, TreasureBoxType::Static, index).await;
    assert_eq!(p.status, Status::TempPackIsFull as i32, "53 slots full");
    assert_eq!(
        pickup(&mut c, TreasureBoxType::Static, index).await.status,
        Status::TempPackIsFull as i32,
        "the chest keeps what it holds"
    );
}
