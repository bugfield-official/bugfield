//! What the nature of the pet that follows does for its player (game::pets::change): slots in the
//! exploration bag, the chance in handicraft, the gold in chests.

use std::collections::BTreeSet;

use bugfield::gamedata::chests::{gold, pools};
use bugfield::gamedata::life::Recipe;
use bugfield::proto::pb::{self, LifeType, TreasureBoxType, item_info::Item as Kind};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, System};

use crate::chests::{open, pickup};
use crate::common::{
    Client, enter_field, field_chests, game_data, give, login, put_pet, reply_named, server_with,
};

const OK: i32 = Status::Ok as i32;
const PUP: u32 = 200_001_205;
const GOLD: u32 = 101;
/// The box_id of `field_chests`, in this scene.
const CHEST: u32 = 10_105;
const FIELD: u32 = 1;
const CHESTS: u32 = 60;
/// The exploration bag of the players here.
const SLOTS: u32 = 30;
const FLAWLESS: u32 = 100_000;
const NOT_BAD: u32 = 100_030;
const NOT_QUITE: u32 = 100_040;
const INCOMPLETE: u32 = 100_050;
/// Neither better nor worse at anything here: action points and the fishing rod.
const ELSEWHERE: u32 = 151;

/// Pet number `instance_id` with this nature and grade.
fn pet(db: &Db, player_id: u32, instance_id: u32, nature_id: u32, integrity_id: u32) {
    let pet = pb::PetInstance {
        item_id: PUP,
        instance_id,
        level: 1,
        nature_id,
        integrity_id,
        ..Default::default()
    };
    put_pet(db, player_id, pet);
}

/// Pet number `pet_instance_id` follows (0: none).
async fn follow(c: &mut Client, pet_instance_id: u32) {
    c.send(&pb::ChangePetReq { pet_instance_id }).await;
    let r: pb::ChangePetRsp = reply_named(c, "ChangePetRsp").await.msg();
    assert_eq!((r.status, r.pet_instance_id), (OK, pet_instance_id));
}

/// An exploration bag of `slots` slots with this many of them taken.
fn bag(db: &Db, player_id: u32, slots: u32, taken: u32) {
    db.set_temp_pack_max(player_id, slots).unwrap();
    for slot in 0..taken {
        let info = pb::ItemInfo {
            item_id: 1_102_202,
            item_tag: pb::EBagItemTag::Weapon as i32,
            temp_pack_index: slot,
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
}

/// The next chest from `from` on with one thing that takes a slot.
async fn next_with_a_slot(c: &mut Client, from: u32) -> u32 {
    let currency = pb::EBagItemTag::Currency as i32;
    for index in from..CHESTS {
        let items = open(c, TreasureBoxType::Static, index).await.items;
        let slots = (items.iter().filter_map(|d| d.main_item.as_ref()))
            .filter(|i| i.item_tag != currency)
            .count();
        if slots == 1 {
            return index;
        }
    }
    panic!("no chest from {from} on takes one slot");
}

/// The bag has the slots the client counts: the change cut to whole slots, with the slots of
/// the Atlas in it. The last one can be filled, and none after it.
#[tokio::test]
async fn the_bag_grows_and_shrinks() {
    let cases = [
        ("none", SLOTS, 0, 0, 30),
        ("elsewhere", SLOTS, ELSEWHERE, FLAWLESS, 30),
        ("better", SLOTS, 110, FLAWLESS, 36),
        ("better, poor", SLOTS, 113, INCOMPLETE, 33),
        ("better, cut", SLOTS, 111, NOT_QUITE, 33),
        ("worse", SLOTS, 120, FLAWLESS, 27),
        ("worse, poor", SLOTS, 150, INCOMPLETE, 24),
        ("worse, cut", SLOTS, 130, NOT_BAD, 26),
        ("better, larger", 53, 111, NOT_QUITE, 59),
        ("worse, larger", 53, 130, NOT_BAD, 45),
    ];
    let names: Vec<String> = (0..cases.len()).map(|n| format!("p{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (row, (_, slots, nature, grade, fits)) in rows.iter().zip(cases) {
            field_chests(db, row.player_id, 0..CHESTS);
            bag(db, row.player_id, slots, fits - 1);
            if nature > 0 {
                pet(db, row.player_id, 1, nature, grade);
            }
        }
    })
    .await;
    for ((row, token), (name, _, nature, ..)) in players.iter().zip(cases) {
        let (mut c, _) = login(srv.gate, row, token).await;
        if nature > 0 {
            follow(&mut c, 1).await;
        }
        enter_field(&mut c).await;
        let last = next_with_a_slot(&mut c, 0).await;
        let r = pickup(&mut c, TreasureBoxType::Static, last).await;
        assert_eq!(r.status, OK, "{name}: the last slot");
        // A stack may join one that waits; a weapon or armor piece never does.
        let mut from = last + 1;
        loop {
            let index = next_with_a_slot(&mut c, from).await;
            let r = pickup(&mut c, TreasureBoxType::Static, index).await;
            if r.status != OK {
                assert_eq!(r.status, Status::TempPackIsFull as i32, "{name}");
                break;
            }
            let joined = (r.items.iter().filter_map(|d| d.main_item.as_ref()))
                .all(|i| matches!(i.item, Some(Kind::BaseItem(_))));
            assert!(joined, "{name}: one slot too many");
            from = index + 1;
        }
    }
}

/// The pet counts while it follows: not before, not when it is put away, and another one
/// brings its own nature.
#[tokio::test]
async fn only_the_pet_that_follows_counts() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let id = rows[0].player_id;
        field_chests(db, id, 0..CHESTS);
        bag(db, id, SLOTS, SLOTS);
        pet(db, id, 1, 110, FLAWLESS);
        pet(db, id, 2, 120, FLAWLESS);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let index = next_with_a_slot(&mut c, 0).await;
    let full = Status::TempPackIsFull as i32;
    for (number, status) in [(0, full), (2, full), (1, OK)] {
        follow(&mut c, number).await;
        let r = pickup(&mut c, TreasureBoxType::Static, index).await;
        assert_eq!(r.status, status, "pet {number}");
    }
    follow(&mut c, 0).await;
    let index = next_with_a_slot(&mut c, index + 1).await;
    let r = pickup(&mut c, TreasureBoxType::Static, index).await;
    assert_eq!(r.status, full, "put away again");
}

/// A level 1 recipe anyone can make, with this chance.
fn recipe(t: LifeType, chance: f64) -> &'static Recipe {
    let recipes = &game_data().life.skill(t).unwrap().recipes;
    let mut open: Vec<_> = (recipes.values())
        .filter(|r| r.chance == chance && r.level == 1 && r.needs.is_none())
        .filter(|r| r.opens.is_none() && r.closes.is_none())
        .collect();
    open.sort_unstable_by_key(|r| r.id);
    open[0]
}

/// How many of `TRIES` succeed.
async fn made(c: &mut Client, t: LifeType, id: u32) -> usize {
    let mut made = 0;
    for _ in 0..TRIES {
        let result = if t == LifeType::Sewing {
            c.send(&pb::SewingReq { sewing_id: id }).await;
            let r: pb::SewingRsp = reply_named(c, "SewingRsp").await.msg();
            r.life_common_result
        } else {
            c.send(&pb::HandicraftReq { handicraft_id: id }).await;
            let r: pb::HandicraftRsp = reply_named(c, "HandicraftRsp").await.msg();
            r.life_common_result
        };
        made += usize::from(result.expect("made").is_success);
    }
    made
}

/// Enough that a chance of 0.9 all but surely fails once (1 in 10 million that it does not).
const TRIES: usize = 150;

/// Ten points more make a chance of 0.9 sure, ten less a sure one 0.9. Other natures and other
/// skills change nothing.
#[tokio::test]
async fn handicraft_gets_easier_and_harder() {
    let (hard, sure) = (
        recipe(LifeType::Handicraft, 0.9),
        recipe(LifeType::Handicraft, 1.0),
    );
    let sewn = recipe(LifeType::Sewing, 1.0);
    let (srv, players) = server_with(&["a"], |db, rows| {
        let id = rows[0].player_id;
        for (number, nature, grade) in [
            (1, 130, FLAWLESS),
            (2, 111, INCOMPLETE),
            (3, ELSEWHERE, FLAWLESS),
        ] {
            pet(db, id, number, nature, grade);
        }
        let mut needs: Vec<(u32, i64)> = vec![];
        for r in [hard, sure, sewn] {
            for (item, n) in r.cost.into_iter().chain(r.ingredients.iter().copied()) {
                match needs.iter_mut().find(|(i, _)| *i == item) {
                    Some((_, all)) => *all += n,
                    None => needs.push((item, n)),
                }
            }
        }
        for (item, n) in needs {
            give(db, id, item, n * TRIES as i64 * 4);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    follow(&mut c, 1).await;
    assert_eq!(made(&mut c, LifeType::Handicraft, hard.id).await, TRIES);
    follow(&mut c, 3).await;
    assert!(made(&mut c, LifeType::Handicraft, hard.id).await < TRIES);
    assert_eq!(made(&mut c, LifeType::Handicraft, sure.id).await, TRIES);
    follow(&mut c, 2).await;
    assert!(made(&mut c, LifeType::Handicraft, sure.id).await < TRIES);
    assert_eq!(made(&mut c, LifeType::Sewing, sewn.id).await, TRIES);
}

/// The gold a chest shows, and what comes with it.
fn split(items: &[pb::ItemDetail]) -> (i64, Vec<u32>) {
    let (mut gold, mut rest) = (0, vec![]);
    for info in items.iter().filter_map(|d| d.main_item.as_ref()) {
        match &info.item {
            Some(Kind::BaseItem(b)) if info.item_id == GOLD => gold += b.num,
            _ => rest.push(info.item_id),
        }
    }
    (gold, rest)
}

/// A chest holds more or less gold, to the nearest whole piece, and gives what it shows, also
/// when the pet is put away before the pickup.
#[tokio::test]
async fn chests_hold_more_and_less_gold() {
    let cases = [
        ("none", 0, 0, 1.0),
        ("elsewhere", ELSEWHERE, FLAWLESS, 1.0),
        ("better", 140, FLAWLESS, 1.2),
        ("better, poor", 143, INCOMPLETE, 1.1),
        ("worse", 112, FLAWLESS, 0.9),
        ("worse, poor", 153, INCOMPLETE, 0.8),
    ];
    let names: Vec<String> = (0..cases.len()).map(|n| format!("p{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (row, (_, nature, grade, _)) in rows.iter().zip(cases) {
            field_chests(db, row.player_id, 0..10);
            if nature > 0 {
                pet(db, row.player_id, 1, nature, grade);
            }
        }
    })
    .await;
    let items = &game_data().items;
    let level = players[0].0.level;
    let plain: BTreeSet<i64> = (pools(items, CHEST, FIELD).into_iter())
        .flat_map(|pool| (0..500).flat_map(move |_| gold(items, pool, level, 0)))
        .filter(|(item, _)| *item == GOLD)
        .map(|(_, n)| n)
        .collect();
    assert!(!plain.is_empty());
    for ((row, token), (name, nature, _, times)) in players.iter().zip(cases) {
        let want: BTreeSet<i64> = (plain.iter())
            .map(|&n| (n as f64 * times).round() as i64)
            .collect();
        let (mut c, _) = login(srv.gate, row, token).await;
        enter_field(&mut c).await;
        for index in 0..10 {
            if nature > 0 {
                follow(&mut c, 1).await;
            }
            let shown = split(&open(&mut c, TreasureBoxType::Static, index).await.items);
            assert!(want.contains(&shown.0), "{name}: {} of {want:?}", shown.0);
            follow(&mut c, 0).await;
            let r = pickup(&mut c, TreasureBoxType::Static, index).await;
            assert_eq!((r.status, split(&r.items)), (OK, shown), "{name}");
        }
    }
}
