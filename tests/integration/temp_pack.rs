//! The exploration bag: what a field chest gives waits in it (currency apart) until the player
//! is back in the plaza, where it moves into the inventory; a field chest keeps what was not
//! picked up (lost items by mail: lost_items); a full bag refuses the pickup. Its screen throws
//! away, stores, sorts and equips what waits.

use bugfield::gamedata::PLAZA;
use bugfield::proto::pb::{self, TreasureBoxType, item_detail::PackType};
use bugfield::proto::{Message, MsgId, Status};
use bugfield::store::{Db, System};

use crate::chests::{gear, open, pickup};
use crate::common::{
    CHAR, Client, Frame, auto_join, enter_field, field_chests, game_data, give, held, login,
    login_pack, next_named, reply_named, server_with, try_named,
};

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

/// A weapon, a chest piece (2125004), and two stacks: quality 1 and 3.
const WEAPON: (u32, u32) = (1_102_202, 700);
const CHEST: (u32, u32) = (2_125_004, 701);
const COMMON: u32 = 190;
const RARE: u32 = 192;
const OK: i32 = Status::Ok as i32;

fn waiting(db: &Db, player_id: u32, slot: u32, item_id: u32, item: pb::item_info::Item) {
    let info = pb::ItemInfo {
        item_id,
        item_tag: game_data().items.tag(item_id).unwrap(),
        temp_pack_index: slot,
        item: Some(item),
        ..Default::default()
    };
    db.put_record(
        player_id,
        System::TempPack,
        0,
        slot.into(),
        &info.encode_to_vec(),
    )
    .unwrap();
}

/// Slots 0, 2, 3 and 5: three common ones, the chest piece, two rare ones, the weapon; and CHAR
/// with a preset to wear them in.
fn packed(db: &Db, player_id: u32) {
    use pb::item_info::Item as Kind;
    let stack = |item_id, num| Kind::BaseItem(pb::BaseItem { item_id, num });
    waiting(db, player_id, 0, COMMON, stack(COMMON, 3));
    let chest = pb::ArmorInstance {
        armor_id: CHEST.0,
        instance_id: CHEST.1,
        ..Default::default()
    };
    waiting(db, player_id, 2, CHEST.0, Kind::Armor(chest));
    waiting(db, player_id, 3, RARE, stack(RARE, 2));
    let weapon = pb::WeaponInstance {
        weapon_id: WEAPON.0,
        instance_id: WEAPON.1,
        ..Default::default()
    };
    waiting(db, player_id, 5, WEAPON.0, Kind::Weapon(weapon));
    let ch = pb::Character {
        character_id: CHAR,
        level: 10,
        max_level: 20,
        equipment_presets: vec![pb::EquipmentPreset::default()],
        ..Default::default()
    };
    db.put_character(player_id, CHAR, &ch.encode_to_vec())
        .unwrap();
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn sorted(c: &mut Client) -> Option<pb::TempPack> {
    let r: pb::TempPackSortRsp = ask(c, &pb::TempPackSortReq {}).await;
    assert_eq!(r.status, OK);
    r.temp_pack
}

/// (slot, item) of the bag.
fn slots(pack: &Option<pb::TempPack>) -> Vec<(u32, u32)> {
    let pack = pack.as_ref().expect("the bag");
    assert_eq!(pack.max_size, 53);
    let slot = |i: &pb::ItemInfo| (i.temp_pack_index, i.item_id);
    pack.item_infos.iter().map(slot).collect()
}

/// A slot thrown away is empty for good and the others keep their places; sorting closes the gaps,
/// gear first, then the better quality.
#[tokio::test]
async fn slots_are_thrown_away_and_sorted() {
    let (srv, players) = server_with(&["a", "empty"], |db, p| packed(db, p[0].player_id)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r: pb::TempPackItemDropRsp = ask(&mut c, &pb::TempPackItemDropReq { index: 0 }).await;
    assert_eq!(r.status, OK);
    let left = [(2, CHEST.0), (3, RARE), (5, WEAPON.0)];
    assert_eq!(slots(&r.temp_pack), left);
    for empty in [0, 1, 99] {
        let r: pb::TempPackItemDropRsp =
            ask(&mut c, &pb::TempPackItemDropReq { index: empty }).await;
        assert_eq!(r.status, Status::BadReq as i32, "slot {empty}");
    }
    let order = [(0, WEAPON.0), (1, CHEST.0), (2, RARE)];
    assert_eq!(slots(&sorted(&mut c).await), order);
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(slots(&sorted(&mut c).await), order, "kept");

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(slots(&sorted(&mut c).await), []);
}

/// Storing moves everything into the inventory at once, stacks onto what is there.
#[tokio::test]
async fn the_bag_is_stored_into_the_inventory() {
    let (srv, players) = server_with(&["a"], |db, p| {
        packed(db, p[0].player_id);
        give(db, p[0].player_id, RARE, 5);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    c.send(&pb::TempPackItemStoreReq {}).await;
    let n: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    let r: pb::TempPackItemStoreRsp = next_named(&mut c, "TempPackItemStoreRsp").await.msg();
    assert!(n.is_clear_temp_pack);
    assert_eq!((r.status, &r.items), (OK, &n.items));
    let want = [COMMON, RARE, WEAPON.0, CHEST.0];
    assert_eq!(item_ids(r.items), want);
    assert_eq!(slots(&sorted(&mut c).await), []);

    let r: pb::TempPackItemStoreRsp = ask(&mut c, &pb::TempPackItemStoreReq {}).await;
    assert_eq!((r.status, r.items.len()), (OK, 0), "nothing left");
    let more = try_named(&mut c, "PackNotice", 200).await;
    assert!(more.is_none());
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, frames) = login(srv.gate, row, token).await;
    assert_eq!((held(&frames, RARE), held(&frames, COMMON)), (7, 3));
}

/// What CHAR wears of the packed pieces, the armor piece in this slot.
fn wear(weapon: u32, equip_type: pb::EEquipType) -> pb::CharacterEquipUpdateReq {
    pb::CharacterEquipUpdateReq {
        char_id: CHAR,
        equipment_preset: Some(pb::EquipmentPreset {
            weapon,
            armors: vec![pb::ArmorInfo {
                equip_type: equip_type as i32,
                armor_id: CHEST.1,
            }],
            ..Default::default()
        }),
    }
}

/// (slot, wearer) of gear.
fn wearers(items: &[pb::ItemInfo]) -> Vec<(u32, u32)> {
    use pb::item_info::Item as Kind;
    let wearer = |i: &pb::ItemInfo| match i.item.as_ref()? {
        Kind::Weapon(w) => Some((i.temp_pack_index, w.wearer_id)),
        Kind::Armor(a) => Some((i.temp_pack_index, a.wearer_id)),
        _ => None,
    };
    items.iter().filter_map(wearer).collect()
}

/// Gear is worn while it waits in the bag: it keeps its slot, can't be thrown away until it is
/// taken off, others see it, and it comes to the inventory still worn.
#[tokio::test]
async fn gear_is_worn_in_the_bag() {
    let (srv, players) = server_with(&["a", "watcher"], |db, p| packed(db, p[0].player_id)).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(WEAPON.1, pb::EEquipType::Head)).await;
    assert_eq!(r.status, Status::BadReq as i32, "in another slot");
    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(WEAPON.1, pb::EEquipType::Chest)).await;
    let items: Vec<_> = (r.items.into_iter()).filter_map(|d| d.main_item).collect();
    assert_eq!(
        (r.status, wearers(&items)),
        (OK, vec![(5, CHAR), (2, CHAR)])
    );
    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    auto_join(&mut other, true).await;
    other
        .send(&pb::ChangeSceneChannelReq {
            scene_id: 1,
            ..Default::default()
        })
        .await;
    let n: pb::SceneDataNotice = next_named(&mut other, "SceneDataNotice").await.msg();
    let there = n.data.unwrap().players;
    let seen = there.iter().find(|p| p.player_id == row.player_id);
    let seen = seen.unwrap().team.clone().unwrap().char1.unwrap();
    assert_eq!(
        (seen.weapon_id, seen.armors[0].armor_id),
        (WEAPON.0, CHEST.0),
        "as others see it"
    );
    for index in [2, 5] {
        let r: pb::TempPackItemDropRsp = ask(&mut c, &pb::TempPackItemDropReq { index }).await;
        assert_eq!(r.status, Status::BadReq as i32, "worn in slot {index}");
    }

    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(0, pb::EEquipType::Chest)).await;
    assert_eq!(r.status, OK, "the weapon taken off");
    let bag = sorted(&mut c).await.unwrap();
    assert_eq!(wearers(&bag.item_infos), [(0, 0), (1, CHAR)]);
    let r: pb::TempPackItemDropRsp = ask(&mut c, &pb::TempPackItemDropReq { index: 0 }).await;
    assert_eq!(r.status, OK, "thrown away now");

    go_home(&mut c).await;
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, frames) = login(srv.gate, row, token).await;
    let pack = login_pack(&frames);
    let owned: Vec<_> = (pack.items.into_iter())
        .filter_map(|d| d.main_item)
        .collect();
    let chest: Vec<_> = (owned.into_iter())
        .filter(|i| i.item_id == CHEST.0)
        .collect();
    assert_eq!(wearers(&chest), [(0, CHAR)], "in the inventory, still worn");
}

/// Nothing in the bag can be improved or dismantled, worn or not: "Cannot enhance items in the
/// exploration bag". Once back in the plaza it can.
#[tokio::test]
async fn nothing_in_the_bag_is_improved() {
    const IMPRINT: (u32, u32) = (10_010, 702);
    const ATTACHMENT: u32 = 20_001;
    let (srv, players) = server_with(&["a"], |db, p| {
        let id = p[0].player_id;
        packed(db, id);
        let imprint = pb::PosterInstance {
            poster_id: IMPRINT.0,
            instance_id: IMPRINT.1,
            star: 1,
            ..Default::default()
        };
        waiting(db, id, 6, IMPRINT.0, pb::item_info::Item::Poster(imprint));
        give(db, id, 101, 1_000_000);
        give(db, id, 270, 1000);
        give(db, id, 250, 1000);
        give(db, id, ATTACHMENT, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(WEAPON.1, pb::EEquipType::Chest)).await;
    assert_eq!(r.status, OK);
    let refused = Status::BadReq as i32;
    let strengthen = pb::WeaponStrengthReq {
        weapon_instance_id: WEAPON.1,
    };
    let armor = pb::ArmorStrengthReq {
        armor_instance_id: CHEST.1,
    };
    let r: pb::WeaponStrengthRsp = ask(&mut c, &strengthen).await;
    assert_eq!(r.status, refused);
    let r: pb::ArmorStrengthRsp = ask(&mut c, &armor).await;
    assert_eq!(r.status, refused);
    let dismantle = pb::EquipDisassembleReq {
        weapon_ids: vec![WEAPON.1],
        armor_ids: vec![CHEST.1],
    };
    let r: pb::EquipDisassembleRsp = ask(&mut c, &dismantle).await;
    assert_ne!(r.status, OK);
    let stars = pb::PosterStarUpReq {
        poster_instance_id: IMPRINT.1,
        ..Default::default()
    };
    let r: pb::PosterStarUpRsp = ask(&mut c, &stars).await;
    assert_ne!(r.status, OK);
    let install = pb::WeaponInscriptionInlaidReq {
        weapon_instance_id: WEAPON.1,
        inscription_id: ATTACHMENT,
    };
    let r: pb::WeaponInscriptionInlaidRsp = ask(&mut c, &install).await;
    assert_ne!(r.status, OK);
    let kept = wearers(&sorted(&mut c).await.unwrap().item_infos);
    assert_eq!(kept, [(0, CHAR), (1, CHAR)], "as they were");

    go_home(&mut c).await;
    let r: pb::ArmorStrengthRsp = ask(&mut c, &armor).await;
    assert_ne!(r.status, refused, "in the inventory");
}
