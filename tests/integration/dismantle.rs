//! Dismantling weapons and armor (game::dismantle), on the tables' own pieces: weapon 1000001
//! (first band: 270 x1 always, 205 x1 at even odds), weapon 1202101 (band 10: 270 x1, 205 x1-3
//! at even odds) and armor 2111001 (250 x1): the pieces gone and what they gave, the bag's new
//! counts after.

use std::collections::BTreeMap;

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::Db;

use crate::common::{Client, game_data, give, held, login, next_named, reply_named, server_with};

const WEAPON: u32 = 1_000_001;
const BAND_WEAPON: u32 = 1_202_101;
const ARMOR: u32 = 2_111_001;
const GATHER_TOOL: u32 = 1_006_001;
/// A weapon attachment (General·Health).
const ATTACHMENT: u32 = 20_001;

pub struct Piece {
    pub item: u32,
    pub band: u32,
    pub locked: bool,
    pub wearer: u32,
}

pub fn piece(item: u32, band: u32) -> Piece {
    Piece {
        item,
        band,
        locked: false,
        wearer: 0,
    }
}

pub fn put(db: &Db, pid: u32, instance_id: u32, p: Piece) {
    let weapon = p.item < 2_000_000;
    let (tag, kind) = if weapon {
        let w = pb::WeaponInstance {
            weapon_id: p.item,
            instance_id,
            level: 1,
            property_index: p.band,
            star: 1,
            is_lock: p.locked,
            wearer_id: p.wearer,
            ..Default::default()
        };
        (pb::EBagItemTag::Weapon, pb::item_info::Item::Weapon(w))
    } else {
        let a = pb::ArmorInstance {
            armor_id: p.item,
            instance_id,
            level: 1,
            property_index: p.band,
            is_lock: p.locked,
            wearer_id: p.wearer,
            ..Default::default()
        };
        (pb::EBagItemTag::Armor, pb::item_info::Item::Armor(a))
    };
    let info = pb::ItemInfo {
        item_id: p.item,
        item_tag: tag as i32,
        item: Some(kind),
        ..Default::default()
    };
    db.add_item(
        pid,
        p.item,
        tag as i32,
        &info.encode_to_vec(),
        instance_id,
        1,
    )
    .unwrap();
}

/// A weapon attachment in the bag, on this weapon (0: none).
fn attachment(db: &Db, pid: u32, id: u32, on: u32) {
    let x = pb::Inscription {
        inscription_id: id,
        level: 1,
        weapon_instance_id: on,
    };
    let info = pb::ItemInfo {
        item_id: id,
        item_tag: pb::EBagItemTag::Inscription as i32,
        item: Some(pb::item_info::Item::Inscription(x)),
        ..Default::default()
    };
    let tag = pb::EBagItemTag::Inscription as i32;
    db.add_item(pid, id, tag, &info.encode_to_vec(), 0, 1)
        .unwrap();
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn dismantle(
    c: &mut Client,
    weapon_ids: &[u32],
    armor_ids: &[u32],
) -> pb::EquipDisassembleRsp {
    let req = pb::EquipDisassembleReq {
        weapon_ids: weapon_ids.to_vec(),
        armor_ids: armor_ids.to_vec(),
    };
    ask(c, &req).await
}

fn gained(r: &pb::EquipDisassembleRsp) -> BTreeMap<u32, i64> {
    let mut out = BTreeMap::new();
    for m in r.items.iter().filter_map(|d| d.main_item.as_ref()) {
        let n = match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => b.num,
            _ => 1,
        };
        *out.entry(m.item_id).or_default() += n;
    }
    out
}

/// The instance ids the bag still lists (weapons and armor), the stock player's own (below
/// 1000) left out.
async fn bag(c: &mut Client) -> (Vec<u32>, Vec<u32>) {
    let w: pb::GetWeaponRsp = ask(c, &pb::GetWeaponReq::default()).await;
    let a: pb::GetArmorRsp = ask(c, &pb::GetArmorReq::default()).await;
    let ours = |id: &u32| *id >= 1000;
    let mut w: Vec<u32> = w
        .weapons
        .iter()
        .map(|x| x.instance_id)
        .filter(ours)
        .collect();
    let mut a: Vec<u32> = a
        .armors
        .iter()
        .map(|x| x.instance_id)
        .filter(ours)
        .collect();
    w.sort_unstable();
    a.sort_unstable();
    (w, a)
}

#[test]
fn the_tables_yields() {
    let u = &game_data().upgrades;
    let y = |b: &bugfield::gamedata::upgrades::Band| -> Vec<(u32, i64, i64, f64)> {
        b.dismantle
            .iter()
            .map(|y| (y.item, y.min, y.max, y.rate))
            .collect()
    };
    assert_eq!(
        y(u.weapon(WEAPON, 1).unwrap()),
        [(270, 1, 1, 1.0), (205, 1, 1, 0.5)]
    );
    // Weapon 3826 (1202101 at band 10): 270 x1 and 205 x1-3.
    assert_eq!(
        y(u.weapon(BAND_WEAPON, 10).unwrap()),
        [(270, 1, 1, 1.0), (205, 1, 3, 0.5)]
    );
    assert_eq!(y(u.armor(ARMOR, 1).unwrap()), [(250, 1, 1, 1.0)]);
    assert_eq!(u.max_dismantle, 100, "Equip_Disassemble_MaxCount");
}

/// Weapons and armor in one request: each gives its table's items (the sure ones always, the
/// others within their counts), summed; the pieces leave the bag, the bag's counts rise.
/// Many times over, so both sides of each chance show.
#[tokio::test]
async fn pieces_give_their_tables_items_and_leave() {
    const N: u32 = 40;
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        for i in 0..N {
            put(db, pid, 1000 + i, piece(BAND_WEAPON, 10));
        }
        put(db, pid, 2000, piece(ARMOR, 1));
        put(db, pid, 2001, piece(ARMOR, 1));
        give(db, pid, 270, 5);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, before) = login(srv.gate, p, token).await;
    let weapons: Vec<u32> = (0..N).map(|i| 1000 + i).collect();
    let r = dismantle(&mut c, &weapons, &[2000, 2001]).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        (r.weapon_ids.clone(), r.armor_ids.clone()),
        (weapons.clone(), vec![2000, 2001])
    );
    assert!(r.character.is_empty());
    let g = gained(&r);
    assert_eq!(g[&270], N as i64, "one each, always");
    assert_eq!(g[&250], 2);
    let stones = g.get(&205).copied().unwrap_or(0);
    assert!((1..=3 * N as i64).contains(&stones), "205: {stones}");
    assert!(stones < 3 * N as i64, "even odds: not every one");
    assert_eq!(
        g.keys().copied().collect::<Vec<_>>(),
        [205, 250, 270],
        "nothing else"
    );
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert!(!pack.items.is_empty(), "the new counts");
    assert_eq!(bag(&mut c).await, (vec![], vec![]), "gone");
    drop(c);
    let (mut c, after) = login(srv.gate, p, token).await;
    assert_eq!(held(&after, 270), held(&before, 270) + N as i64);
    assert_eq!(held(&after, 205), held(&before, 205) + stones);
    assert_eq!(held(&after, 250), held(&before, 250) + 2);
    assert_eq!(bag(&mut c).await, (vec![], vec![]), "gone for good");
}

/// Pieces that can't go stay (locked, worn, a gathering tool, not the player's, an id twice
/// counted once): the rest go, the answer PARTIAL_EQUIP_DISASSEMBLE_FAILED naming those that
/// went. None going: the same code, nothing given.
#[tokio::test]
async fn pieces_that_cant_go_stay() {
    const TOOL: u32 = 7013;
    let (srv, players) = server_with(&["me", "other"], |db, ps| {
        let pid = ps[0].player_id;
        let locked = |item| Piece {
            locked: true,
            ..piece(item, 1)
        };
        let worn = |item| Piece {
            wearer: 101_001,
            ..piece(item, 1)
        };
        put(db, pid, 7010, piece(WEAPON, 1));
        put(db, pid, 7011, locked(WEAPON));
        put(db, pid, 7012, worn(WEAPON));
        put(db, pid, TOOL, piece(GATHER_TOOL, 1));
        put(db, pid, 7020, piece(ARMOR, 1));
        put(db, pid, 7021, locked(ARMOR));
        put(db, pid, 7022, worn(ARMOR));
        put(db, ps[1].player_id, 7030, piece(WEAPON, 1));
        // A character holding TOOL as their gathering tool.
        let ch = pb::Character {
            character_id: 101_001,
            level: 1,
            gather_weapon: TOOL,
            ..Default::default()
        };
        db.put_character(pid, 101_001, &ch.encode_to_vec()).unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let weapons = [7010, 7010, 7011, 7012, TOOL, 7030, 999];
    let r = dismantle(&mut c, &weapons, &[7020, 7021, 7022]).await;
    assert_eq!(r.status, Status::PartialEquipDisassembleFailed as i32);
    assert_eq!(
        (r.weapon_ids.clone(), r.armor_ids.clone()),
        (vec![7010], vec![7020])
    );
    assert_eq!(gained(&r)[&270], 1, "one weapon's");
    let (w, a) = bag(&mut c).await;
    assert_eq!(
        (w, a),
        (vec![7011, 7012], vec![7021, 7022]),
        "the battle gear left"
    );

    let r = dismantle(&mut c, &[7011, 7012, TOOL], &[7021]).await;
    assert_eq!(r.status, Status::PartialEquipDisassembleFailed as i32);
    assert!(r.weapon_ids.is_empty() && r.armor_ids.is_empty() && r.items.is_empty());
    assert_eq!(bag(&mut c).await.0, vec![7011, 7012]);
    drop(c);
    // The gathering tool is in the login bag (not a battle weapon).
    let (_c, frames) = login(srv.gate, p, token).await;
    let tool = (crate::common::login_pack(&frames).items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .any(|m| matches!(&m.item, Some(pb::item_info::Item::Weapon(w)) if w.instance_id == TOOL));
    assert!(tool, "the gathering tool stays");
}

/// An empty request: OK, nothing. More than Equip_Disassemble_MaxCount pieces: BAD_REQ,
/// nothing dismantled.
#[tokio::test]
async fn empty_and_too_many() {
    let max = game_data().upgrades.max_dismantle as u32;
    let (srv, players) = server_with(&["me"], |db, ps| {
        for i in 0..=max {
            put(db, ps[0].player_id, 5000 + i, piece(WEAPON, 1));
        }
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let r = dismantle(&mut c, &[], &[]).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert!(r.items.is_empty() && r.weapon_ids.is_empty() && r.armor_ids.is_empty());
    let all: Vec<u32> = (0..=max).map(|i| 5000 + i).collect();
    let r = dismantle(&mut c, &all, &[]).await;
    assert_eq!(r.status, Status::BadReq as i32, "{} pieces", all.len());
    assert_eq!(bag(&mut c).await.0.len(), all.len(), "nothing dismantled");
    let r = dismantle(&mut c, &all[..max as usize], &[]).await;
    assert_eq!(
        (r.status, r.weapon_ids.len()),
        (Status::Ok as i32, max as usize),
        "the most at once"
    );
}

/// A weapon attachment on a dismantled weapon goes back to the bag, on no weapon; one on
/// another weapon stays where it is.
#[tokio::test]
async fn an_attachment_comes_off_its_dismantled_weapon() {
    const OTHER: u32 = 20_002;
    let (srv, players) = server_with(&["me"], |db, ps| {
        let pid = ps[0].player_id;
        put(db, pid, 7010, piece(WEAPON, 1));
        put(db, pid, 7011, piece(WEAPON, 1));
        attachment(db, pid, ATTACHMENT, 7010);
        attachment(db, pid, OTHER, 7011);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let r = dismantle(&mut c, &[7010], &[]).await;
    assert_eq!(r.status, Status::Ok as i32);
    drop(c);
    let (_c, frames) = login(srv.gate, p, token).await;
    let pack = crate::common::login_pack(&frames);
    let on = |id: u32| {
        (pack.items.iter())
            .filter_map(|d| d.main_item.as_ref())
            .find(|m| m.item_id == id)
            .and_then(|m| match &m.item {
                Some(pb::item_info::Item::Inscription(x)) => Some(x.weapon_instance_id),
                _ => None,
            })
    };
    assert_eq!(on(ATTACHMENT), Some(0), "in the bag, on no weapon");
    assert_eq!(on(OTHER), Some(7011), "the other stays on its weapon");
}
