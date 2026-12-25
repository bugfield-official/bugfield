//! Locking weapons and armor (game::gear_lock), and that a locked piece is not dismantled.

use bugfield::proto::pb::lock_equip_req::LockEquipEquipType as Gear;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{Client, login, reply_named, server_with, try_named};
use crate::dismantle::{Piece, piece, put};

const WEAPON: u32 = 1_000_001;
const ARMOR: u32 = 2_111_001;
/// Instances of the test's own: a weapon and a piece of armor of the same number, a worn weapon,
/// one waiting in the exploration bag.
const SAME: u32 = 9_001;
const WORN: u32 = 9_002;
const WAITING: u32 = 9_003;
const OK: i32 = Status::Ok as i32;

async fn lock(c: &mut Client, equip_type: Gear, instance_id: u32) -> i32 {
    c.send(&pb::LockEquipReq {
        instance_id,
        equip_type: equip_type as i32,
    })
    .await;
    let r: pb::LockEquipRsp = reply_named(c, "LockEquipRsp").await.msg();
    r.status
}

/// Dismantles the weapon and the armor of number `SAME`: the status, and the pieces gone.
async fn dismantle(c: &mut Client) -> (i32, Vec<u32>, Vec<u32>) {
    c.send(&pb::EquipDisassembleReq {
        weapon_ids: vec![SAME],
        armor_ids: vec![SAME],
    })
    .await;
    let r: pb::EquipDisassembleRsp = reply_named(c, "EquipDisassembleRsp").await.msg();
    (r.status, r.weapon_ids, r.armor_ids)
}

/// Each request turns the lock of the piece it names, of its kind alone, and nothing else is
/// told; kept over a login, worn and waiting pieces too. A locked piece stays when it is to be
/// dismantled; unlocked again, it goes.
#[tokio::test]
async fn a_locked_piece_is_kept_until_it_is_unlocked() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        put(db, pid, SAME, piece(WEAPON, 1));
        put(db, pid, SAME, piece(ARMOR, 1));
        let worn = Piece {
            wearer: 101_001,
            ..piece(WEAPON, 1)
        };
        put(db, pid, WORN, worn);
        let waiting = pb::ItemInfo {
            item_id: ARMOR,
            item_tag: pb::EBagItemTag::Armor as i32,
            item: Some(pb::item_info::Item::Armor(pb::ArmorInstance {
                armor_id: ARMOR,
                instance_id: WAITING,
                level: 1,
                property_index: 1,
                ..Default::default()
            })),
            ..Default::default()
        };
        db.put_record(pid, System::TempPack, 0, 0, &waiting.encode_to_vec())
            .unwrap();
    })
    .await;
    let (row, token) = &players[0];
    let pid = row.player_id;
    // The locks of the test's pieces: weapon SAME, armor SAME, WORN, WAITING.
    let locks = async || {
        let (items, slots) = (srv.store)
            .call(move |db| {
                let items = db.load_player_data(pid)?.items;
                Ok((items, db.records(pid, System::TempPack)?))
            })
            .await
            .unwrap();
        let all: Vec<_> = (items.into_iter().map(|i| i.data))
            .chain(slots.into_iter().map(|s| s.2))
            .filter_map(|b| pb::ItemInfo::decode(b.as_slice()).unwrap().item)
            .collect();
        let weapon = |id| {
            all.iter().find_map(|i| match i {
                pb::item_info::Item::Weapon(w) if w.instance_id == id => Some(w.is_lock),
                _ => None,
            })
        };
        let armor = |id| {
            all.iter().find_map(|i| match i {
                pb::item_info::Item::Armor(a) if a.instance_id == id => Some(a.is_lock),
                _ => None,
            })
        };
        [weapon(SAME), armor(SAME), weapon(WORN), armor(WAITING)].map(|l| l.expect("still there"))
    };

    let (mut c, _) = login(srv.gate, row, token).await;
    assert_eq!(lock(&mut c, Gear::Weapon, SAME).await, OK);
    assert!(
        try_named(&mut c, "PackNotice", 200).await.is_none(),
        "the client changes its own copy"
    );
    assert_eq!(locks().await, [true, false, false, false]);
    assert_eq!(lock(&mut c, Gear::Armor, SAME).await, OK);
    assert_eq!(lock(&mut c, Gear::Weapon, WORN).await, OK);
    assert_eq!(lock(&mut c, Gear::Armor, WAITING).await, OK);
    assert_eq!(locks().await, [true; 4]);

    drop(c);
    let (mut c, _) = login(srv.gate, row, token).await;
    let partly = Status::PartialEquipDisassembleFailed as i32;
    assert_eq!(dismantle(&mut c).await, (partly, vec![], vec![]));
    assert_eq!(locks().await, [true; 4], "all still there and locked");

    for (gear, id) in [
        (Gear::Armor, SAME),
        (Gear::Weapon, WORN),
        (Gear::Armor, WAITING),
    ] {
        assert_eq!(lock(&mut c, gear, id).await, OK);
    }
    assert_eq!(locks().await, [true, false, false, false]);
    assert_eq!(dismantle(&mut c).await, (partly, vec![], vec![SAME]));
    assert_eq!(lock(&mut c, Gear::Weapon, SAME).await, OK);
    c.send(&pb::EquipDisassembleReq {
        weapon_ids: vec![SAME],
        ..Default::default()
    })
    .await;
    let r: pb::EquipDisassembleRsp = reply_named(&mut c, "EquipDisassembleRsp").await.msg();
    assert_eq!((r.status, r.weapon_ids), (OK, vec![SAME]));
}

/// No piece named, one the player does not have, and one of the other kind: refused.
#[tokio::test]
async fn only_a_piece_the_player_has_is_locked() {
    let (srv, players) = server_with(&["a", "b"], |db, rows| {
        put(db, rows[0].player_id, WORN, piece(WEAPON, 1));
        put(db, rows[1].player_id, SAME, piece(WEAPON, 1));
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let bad = Status::BadReq as i32;
    assert_eq!(lock(&mut c, Gear::Weapon, 0).await, bad, "none named");
    assert_eq!(lock(&mut c, Gear::Armor, 0).await, bad, "none named");
    assert_eq!(lock(&mut c, Gear::Weapon, SAME).await, bad, "another's");
    assert_eq!(lock(&mut c, Gear::Armor, WORN).await, bad, "a weapon");
    assert_eq!(lock(&mut c, Gear::Weapon, WORN).await, OK);
}
