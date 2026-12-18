//! Strengthening weapons and armor (game::strengthen), on the tables' own pieces: weapon
//! 1000001 in its first band (three levels: 2, 3, 4 of item 270) and armor 2111001 in its first
//! band (one level: 3 of item 250) and second (three levels). Answered with the new level,
//! the bag's spent items after.

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::Db;

use crate::common::{
    Client, game_data, give, held, login, login_main, next_named, reply_named, server_with,
};

const WEAPON: u32 = 1_000_001;
const WEAPON_AT: u32 = 900;
const ARMOR: u32 = 2_111_001;
const ARMOR_AT: u32 = 901;
/// Weapon strengthening stone (levels 1-3 of WEAPON's first band).
const STONE: u32 = 270;
/// Armor strengthening stone.
const ARMOR_STONE: u32 = 250;

/// A weapon in its `band` (propertyIndex), strengthened to `level` already.
fn weapon(db: &Db, pid: u32, instance_id: u32, band: u32, level: u32) {
    let w = pb::WeaponInstance {
        weapon_id: WEAPON,
        instance_id,
        level: 1,
        property_index: band,
        strength_level: level,
        star: 1,
        ..Default::default()
    };
    put(
        db,
        pid,
        WEAPON,
        pb::EBagItemTag::Weapon,
        instance_id,
        pb::item_info::Item::Weapon(w),
    );
}

fn armor(db: &Db, pid: u32, instance_id: u32, band: u32, level: u32) {
    let a = pb::ArmorInstance {
        armor_id: ARMOR,
        instance_id,
        level: 1,
        property_index: band,
        strength_level: level,
        ..Default::default()
    };
    put(
        db,
        pid,
        ARMOR,
        pb::EBagItemTag::Armor,
        instance_id,
        pb::item_info::Item::Armor(a),
    );
}

fn put(
    db: &Db,
    pid: u32,
    item_id: u32,
    tag: pb::EBagItemTag,
    instance: u32,
    item: pb::item_info::Item,
) {
    let info = pb::ItemInfo {
        item_id,
        item_tag: tag as i32,
        item: Some(item),
        ..Default::default()
    };
    db.add_item(pid, item_id, tag as i32, &info.encode_to_vec(), instance, 1)
        .unwrap();
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn strengthen_weapon(c: &mut Client, id: u32) -> pb::WeaponStrengthRsp {
    let req = pb::WeaponStrengthReq {
        weapon_instance_id: id,
    };
    ask(c, &req).await
}

async fn strengthen_armor(c: &mut Client, id: u32) -> pb::ArmorStrengthRsp {
    let req = pb::ArmorStrengthReq {
        armor_instance_id: id,
    };
    ask(c, &req).await
}

/// The weapon's strengthening level as the bag lists it (GetWeaponReq: battle weapons are not
/// in the login bag).
async fn weapon_level(c: &mut Client, id: u32) -> u32 {
    let r: pb::GetWeaponRsp = ask(c, &pb::GetWeaponReq::default()).await;
    (r.weapons.iter())
        .find(|w| w.instance_id == id)
        .map(|w| w.strength_level)
        .expect("the weapon in the bag")
}

async fn armor_level(c: &mut Client, id: u32) -> u32 {
    let r: pb::GetArmorRsp = ask(c, &pb::GetArmorReq::default()).await;
    (r.armors.iter())
        .find(|a| a.instance_id == id)
        .map(|a| a.strength_level)
        .expect("the armor in the bag")
}

#[test]
fn the_tables_levels_and_costs() {
    let u = &game_data().upgrades;
    let w = u.weapon(WEAPON, 1).unwrap();
    assert_eq!(w.max_level(), 3);
    assert_eq!(
        [1, 2, 3].map(|l| w.cost(l).unwrap().to_vec()),
        [vec![(STONE, 2)], vec![(STONE, 3)], vec![(STONE, 4)]],
        "level 1 costs 2 of 270"
    );
    assert!(w.cost(0).is_none() && w.cost(4).is_none());
    // The top band of a quality-4 weapon: five levels, the last a single core.
    let top = u.weapon(1_402_502, 11).unwrap();
    assert_eq!(top.max_level(), 5);
    assert_eq!(top.cost(5).unwrap(), [(280, 1)]);
    let a1 = u.armor(ARMOR, 1).unwrap();
    assert_eq!(
        (a1.max_level(), a1.cost(1).unwrap()),
        (1, &[(ARMOR_STONE, 3)][..])
    );
    assert_eq!(u.armor(ARMOR, 2).unwrap().max_level(), 3);
    assert!(
        u.weapon(WEAPON, 0).is_none() && u.weapon(WEAPON, 99).is_none(),
        "no such band"
    );
    assert!(u.weapon(999, 1).is_none(), "no such weapon");
}

/// Level by level: the new level and the stone's new count in the bag, kept over a new login.
/// Past the last level: WEAPON_MAX_STRENGTH_LEVEL, with nothing spent.
#[tokio::test]
async fn a_weapon_strengthens_level_by_level() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, WEAPON_AT, 1, 0);
        give(db, pid, STONE, 10);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    for (level, left) in [(1, 8), (2, 5), (3, 1)] {
        let r = strengthen_weapon(&mut c, WEAPON_AT).await;
        assert_eq!(
            (r.status, r.weapon_instance_id, r.strength_level),
            (Status::Ok as i32, WEAPON_AT, level)
        );
        let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
        let stone = (pack.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .find(|m| m.item_id == STONE)
            .map(|m| match &m.item {
                Some(pb::item_info::Item::BaseItem(b)) => b.num,
                _ => -1,
            });
        assert_eq!(stone, Some(left), "level {level}: the stones left");
    }
    let r = strengthen_weapon(&mut c, WEAPON_AT).await;
    assert_eq!(r.status, Status::WeaponMaxStrengthLevel as i32);
    assert_eq!(weapon_level(&mut c, WEAPON_AT).await, 3);
    drop(c);
    let (mut c, frames) = login(srv.gate, p, token).await;
    assert_eq!(held(&frames, STONE), 1, "nothing spent at the last level");
    assert_eq!(weapon_level(&mut c, WEAPON_AT).await, 3, "kept");
}

/// Armor the same: its own stones, its own last level (one level in the first band, three in
/// the second).
#[tokio::test]
async fn armor_strengthens_to_its_bands_last_level() {
    const SECOND: u32 = 902;
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        armor(db, pid, ARMOR_AT, 1, 0);
        armor(db, pid, SECOND, 2, 2);
        give(db, pid, ARMOR_STONE, 20);
        give(db, pid, 251, 10);
        give(db, pid, 252, 10);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let r = strengthen_armor(&mut c, ARMOR_AT).await;
    assert_eq!(
        (r.status, r.armor_instance_id, r.strength_level),
        (Status::Ok as i32, ARMOR_AT, 1)
    );
    let r = strengthen_armor(&mut c, ARMOR_AT).await;
    assert_eq!(
        r.status,
        Status::ArmorMaxStrengthLevel as i32,
        "one level in band 1"
    );
    let r = strengthen_armor(&mut c, SECOND).await;
    assert_eq!((r.status, r.strength_level), (Status::Ok as i32, 3));
    let r = strengthen_armor(&mut c, SECOND).await;
    assert_eq!(r.status, Status::ArmorMaxStrengthLevel as i32);
    assert_eq!(armor_level(&mut c, ARMOR_AT).await, 1);
    assert_eq!(armor_level(&mut c, SECOND).await, 3);
    drop(c);
    let (_c, frames) = login(srv.gate, p, token).await;
    let band2_level3 = game_data()
        .upgrades
        .armor(ARMOR, 2)
        .unwrap()
        .cost(3)
        .unwrap()
        .to_vec();
    for (item, start) in [(ARMOR_STONE, 20), (251, 10), (252, 10)] {
        let spent: i64 = (band2_level3.iter())
            .chain([(ARMOR_STONE, 3)].iter())
            .filter(|(i, _)| *i == item)
            .map(|(_, n)| n)
            .sum();
        assert_eq!(held(&frames, item), start - spent, "item {item}");
    }
}

/// Too few stones: ITEM_NOT_ENOUGH, the level and the bag unchanged.
#[tokio::test]
async fn too_few_stones() {
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        weapon(db, pid, WEAPON_AT, 1, 1);
        give(db, pid, STONE, 2); // Level 2 takes 3
        armor(db, pid, ARMOR_AT, 1, 0); // And no armor stones at all
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let r = strengthen_weapon(&mut c, WEAPON_AT).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32);
    let r = strengthen_armor(&mut c, ARMOR_AT).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32);
    assert_eq!(weapon_level(&mut c, WEAPON_AT).await, 1);
    assert_eq!(armor_level(&mut c, ARMOR_AT).await, 0);
    drop(c);
    let (_c, frames) = login(srv.gate, p, token).await;
    assert_eq!(held(&frames, STONE), 2);
}

/// No piece, another's, or the other kind's instance: BAD_REQ.
#[tokio::test]
async fn pieces_not_the_players() {
    let (srv, players) = server_with(&["me", "other"], |db, ps| {
        weapon(db, ps[0].player_id, WEAPON_AT, 1, 0);
        armor(db, ps[0].player_id, ARMOR_AT, 1, 0);
        weapon(db, ps[1].player_id, 950, 1, 0);
        give(db, ps[0].player_id, STONE, 10);
        give(db, ps[0].player_id, ARMOR_STONE, 10);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _main, _) = login_main(srv.gate, p, token).await;
    for id in [0, 950, ARMOR_AT, 123_456] {
        let r = strengthen_weapon(&mut c, id).await;
        assert_eq!(r.status, Status::BadReq as i32, "weapon {id}");
    }
    for id in [0, 950, WEAPON_AT] {
        let r = strengthen_armor(&mut c, id).await;
        assert_eq!(r.status, Status::BadReq as i32, "armor {id}");
    }
    assert_eq!(weapon_level(&mut c, WEAPON_AT).await, 0);
    assert_eq!(armor_level(&mut c, ARMOR_AT).await, 0);
}
