//! Using items: vitality and energy potions, gift bags, gifts for friends; other items cannot be
//! used (food: tests/integration/buffs.rs; Agentia potions: tests/integration/potions.rs).

use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{
    Client, Frame, give, give_weapon, held, item, login, login_main, next_named, server_with,
};

async fn use_item(c: &mut Client, item_id: u32, num: u32) -> pb::ItemUseRsp {
    c.send(&pb::ItemUseReq {
        item_id,
        num,
        ..Default::default()
    })
    .await;
    next_named(c, "ItemUseRsp").await.msg()
}

fn got(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect()
}

#[tokio::test]
async fn potions_bags_and_gifts_are_used_up() {
    let (srv, players) = server_with(&["a", "friend"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, 181, 2); // Vitality +60 each
        give(db, pid, 172, 1); // Energy +200
        give(db, pid, 6_000_010, 1); // A gift bag: 5 of item 413 and one 5131
        give(db, pid, 1502, 1); // A gift: +10 intimacy
        give(db, pid, 471, 1); // Hide-and-Seek Potion: a global buff (tests/integration/potions.rs)
        give(db, pid, 5_012_001, 1); // A cooked ingredient: SYS_ERR
        let friend = pb::FriendBriefInfo {
            friend_intimacy: 7934,
            ..Default::default()
        };
        db.put_record(
            pid,
            System::Friends,
            pb::FriendListType::Friend as i64,
            rows[1].player_id.into(),
            &friend.encode_to_vec(),
        )
        .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let friend = players[1].0.player_id; // Friends are Bugfield players (migration 16)

    let r = use_item(&mut c, 181, 2).await;
    assert_eq!(
        (r.status, got(&r.items)),
        (Status::Ok as i32, vec![(10, 120)])
    );
    assert_eq!(
        use_item(&mut c, 181, 1).await.status,
        Status::ItemNotEnough as i32,
        "used up"
    );

    // The client's request as Bugfield logged it: ItemUseReq{item_id 172, num 1}
    let r = use_item(&mut c, 172, 1).await;
    assert_eq!(
        (r.status, got(&r.items)),
        (Status::Ok as i32, vec![(11, 200)])
    );

    let r = use_item(&mut c, 6_000_010, 1).await;
    assert_eq!(r.status, Status::Ok as i32);
    let g = got(&r.items);
    assert!(
        g.contains(&(413, 5)) && g.iter().any(|(i, _)| *i == 5131),
        "{g:?}"
    );

    assert_eq!(use_item(&mut c, 471, 1).await.status, Status::Ok as i32);
    assert_eq!(
        use_item(&mut c, 471, 1).await.status,
        Status::ItemNotEnough as i32,
        "the potion used up"
    );
    assert_eq!(
        use_item(&mut c, 5_012_001, 1).await.status,
        Status::SysErr as i32,
        "not usable"
    );

    for (item_id, friend_id, status, intimacy) in [
        (1502, 7, Status::PlayerNotFound, 0), // Not a friend: nothing spent
        (181, friend, Status::BadReq, 0),     // No gift
        (1502, friend, Status::Ok, 7944),
        (1502, friend, Status::ItemNotEnough, 0),
    ] {
        c.send(&pb::UseItemFriendIntimacyReq { item_id, friend_id })
            .await;
        let r = next_named(&mut c, "UseItemFriendIntimacyRsp")
            .await
            .msg::<pb::UseItemFriendIntimacyRsp>();
        assert_eq!(
            (r.status, r.intimacy),
            (status as i32, intimacy),
            "gift {item_id} to {friend_id}"
        );
    }
}

/// A random gift bag ("Modern Alley": "Randomly obtain one of the following Furniture") gives
/// one piece of its list per bag opened.
#[tokio::test]
async fn a_random_gift_bag_gives_one_of_its_list_per_bag() {
    const ALLEY: u32 = 6_000_040;
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, ALLEY, 3);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let list = crate::common::game_data().items.reward_item_ids(ALLEY);
    assert_eq!(list.len(), 7);
    let r = use_item(&mut c, ALLEY, 3).await;
    assert_eq!(r.status, Status::Ok as i32);
    let pieces: i64 = got(&r.items)
        .iter()
        .inspect(|(id, _)| assert!(list.contains(id), "{id}"))
        .map(|(_, n)| n)
        .sum();
    assert_eq!(pieces, 3, "{:?}", got(&r.items));
    assert_eq!(
        use_item(&mut c, ALLEY, 1).await.status,
        Status::ItemNotEnough as i32,
        "three bags used"
    );
}

#[tokio::test]
async fn quick_obtaining_spends_vitality_and_gives_exp() {
    let (srv, players) = server_with(&["a"], |db, rows| give(db, rows[0].player_id, 10, 100)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (item_id, count, is_sweep, status, rewards) in [
        (190, 30, true, Status::Ok, vec![(190, 30), (1, 150)]), // 2 per vitality at level 10
        (1003, 1, true, Status::ItemNotEnough, vec![]),         // 216 vitality, 85 left
        (190, 0, true, Status::BadReq, vec![]),
    ] {
        c.send(&pb::ItemSweepReq {
            item_id,
            count,
            is_sweep,
        })
        .await;
        let r = next_named(&mut c, "ItemSweepRsp")
            .await
            .msg::<pb::ItemSweepRsp>();
        assert_eq!(
            (r.status, got(&r.rewards)),
            (status as i32, rewards),
            "{count} of {item_id}"
        );
    }
}

/// Quick obtaining with Starstones (is_sweep false): the batch's Starstones and no player EXP,
/// Rhombites for those short, one each; the Stamina stays. Refused, with nothing taken: too few
/// of both, part of a batch, none, an item the table does not have.
#[tokio::test]
async fn quick_obtaining_spends_starstones_then_rhombites() {
    const STAMINA: u32 = 10;
    const STARSTONE: u32 = 102;
    const RHOMBITE: u32 = 108;
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        for (item, n) in [(STAMINA, 100), (STARSTONE, 300), (RHOMBITE, 100)] {
            give(db, pid, item, n);
        }
    })
    .await;
    let (row, token) = &players[0];
    let has = async || {
        let (_c, _, notices) = login_main(srv.gate, row, token).await;
        [STARSTONE, RHOMBITE, STAMINA].map(|item| held(&notices, item))
    };
    let buy = async |item_id, count| {
        let (mut c, _) = login(srv.gate, row, token).await;
        c.send(&pb::ItemSweepReq {
            item_id,
            count,
            is_sweep: false,
        })
        .await;
        let r: pb::ItemSweepRsp = next_named(&mut c, "ItemSweepRsp").await.msg();
        (r.status, got(&r.rewards))
    };
    let ok = Status::Ok as i32;
    // Level 10: 270 Starstones for one of 1003, 1 for two of 190.
    assert_eq!(buy(1003, 1).await, (ok, vec![(1003, 1)]));
    assert_eq!(has().await, [30, 100, 100], "the Stamina stays");
    assert_eq!(buy(190, 80).await, (ok, vec![(190, 80)]), "40: 30 and 10");
    assert_eq!(has().await, [0, 90, 100]);
    assert_eq!(buy(190, 2).await, (ok, vec![(190, 2)]), "Rhombites alone");
    assert_eq!(has().await, [0, 89, 100]);
    for (item, count, status) in [
        (1003, 1, Status::ItemNotEnough),
        (190, 3, Status::BadReq),
        (190, 0, Status::BadReq),
        (12_345, 1, Status::CfgNotFound),
    ] {
        assert_eq!(
            buy(item, count).await,
            (status as i32, vec![]),
            "{count} of {item}"
        );
    }
    assert_eq!(has().await, [0, 89, 100], "nothing taken");
}

/// Armor made without random properties gets those it should have had at the next login, in the
/// inventory and in the exploration bag, and keeps the rest of itself; low pieces and those of the
/// lowest quality get none, one that has some keeps them. Once: a piece without any that comes
/// later stays so.
#[tokio::test]
async fn armor_without_random_properties_is_mended_once() {
    let piece = |armor_id, instance_id, level| pb::ArmorInstance {
        armor_id,
        instance_id,
        main_property_type: pb::EPropertyType::CriticalRatio as i32,
        main_property_val: 42,
        level,
        strength_level: 3,
        property_index: 11,
        wearer_id: 0,
        ..Default::default()
    };
    let own = vec![pb::RandomProperty {
        property_type: pb::EPropertyType::Defense as i32,
        value: 7,
    }];
    let whole = pb::ArmorInstance {
        random_property: own.clone(),
        ..piece(2_115_002, 9_004, 100)
    };
    let info = |a: &pb::ArmorInstance| pb::ItemInfo {
        item_id: a.armor_id,
        item_tag: pb::EBagItemTag::Armor as i32,
        item: Some(pb::item_info::Item::Armor(a.clone())),
        ..Default::default()
    };
    let bag = [
        piece(2_115_001, 9_001, 100), // The highest quality: two or three
        piece(2_115_001, 9_002, 9),   // Below level 10
        piece(2_111_001, 9_003, 100), // The lowest quality
        whole,
    ];
    let waiting = piece(2_114_001, 9_005, 50);
    let (srv, players) = server_with(&["a"], |db, ps| {
        let pid = ps[0].player_id;
        for a in &bag {
            item(db, pid, info(a), a.instance_id);
        }
        db.put_record(pid, System::TempPack, 0, 0, &info(&waiting).encode_to_vec())
            .unwrap();
    })
    .await;
    let pid = players[0].0.player_id;
    let armor = |info: pb::ItemInfo| match info.item {
        Some(pb::item_info::Item::Armor(a)) if a.instance_id > 9_000 => Some(a),
        _ => None,
    };
    let stored = async || {
        let (items, slots) = (srv.store)
            .call(move |db| {
                let items = db.load_player_data(pid)?.items;
                Ok((items, db.records(pid, System::TempPack)?))
            })
            .await
            .unwrap();
        let rows = items.into_iter().map(|i| i.data);
        let mut all: Vec<pb::ArmorInstance> = (rows.chain(slots.into_iter().map(|s| s.2)))
            .map(|b| pb::ItemInfo::decode(b.as_slice()).unwrap())
            .filter_map(armor)
            .collect();
        all.sort_by_key(|a| a.instance_id);
        all
    };

    drop(login(srv.gate, &players[0].0, &players[0].1).await);
    let mended = stored().await;
    let counts: Vec<usize> = mended.iter().map(|a| a.random_property.len()).collect();
    assert!((2..=3).contains(&counts[0]), "{counts:?}");
    assert_eq!(counts[1..4], [0, 0, 1]);
    assert!(
        (1..=2).contains(&counts[4]),
        "in the exploration bag: {counts:?}"
    );
    assert_eq!(mended[3].random_property, own);
    for (now, before) in mended.iter().zip(bag.iter().chain([&waiting])) {
        let but_random = |a: &pb::ArmorInstance| pb::ArmorInstance {
            random_property: vec![],
            ..a.clone()
        };
        assert_eq!(but_random(now), but_random(before), "the rest stays");
    }

    let late = info(&piece(2_115_001, 9_006, 100));
    (srv.store)
        .call(move |db| {
            item(db, pid, late, 9_006);
            Ok(())
        })
        .await
        .unwrap();
    drop(login(srv.gate, &players[0].0, &players[0].1).await);
    let again = stored().await;
    assert_eq!(again[..5], mended, "once");
    assert!(again[5].random_property.is_empty(), "once");
}

/// Weapons likewise: those of the qualities that were made without random properties get theirs
/// once and keep the rest; low ones, the lowest quality and tools get none, one that has some
/// keeps them.
#[tokio::test]
async fn weapons_without_random_properties_are_mended_once() {
    let weapon = |weapon_id, instance_id, level| pb::WeaponInstance {
        weapon_id,
        instance_id,
        attack: 11,
        damage_balance: 22,
        critical_ratio: 33,
        level,
        star: 2,
        strength_level: 4,
        property_index: 1,
        durability: if weapon_id == 1_001_001 { 60 } else { 0 },
        ..Default::default()
    };
    let own = vec![pb::RandomProperty {
        property_type: pb::EPropertyType::CriticalRatio as i32,
        value: 9,
    }];
    let mut bag: Vec<pb::WeaponInstance> = vec![
        weapon(1_101_301, 9_001, 100), // Quality 2: one or two
        weapon(1_101_301, 9_002, 9),   // Below level 10
        weapon(1_000_001, 9_003, 100), // The lowest quality
        weapon(1_001_001, 9_004, 100), // A tool
        pb::WeaponInstance {
            random_property: own.clone(),
            ..weapon(1_101_501, 9_005, 100)
        },
    ];
    // Quality 1: three in four get one. Of so many, some do and some do not.
    bag.extend((0..60).map(|n| weapon(1_101_201, 9_100 + n, 100)));
    let info = |w: &pb::WeaponInstance| pb::ItemInfo {
        item_id: w.weapon_id,
        item_tag: pb::EBagItemTag::Weapon as i32,
        item: Some(pb::item_info::Item::Weapon(w.clone())),
        ..Default::default()
    };
    let (srv, players) = server_with(&["a"], |db, ps| {
        for w in &bag {
            item(db, ps[0].player_id, info(w), w.instance_id);
        }
    })
    .await;
    let pid = players[0].0.player_id;
    let stored = async || {
        let items = (srv.store)
            .call(move |db| Ok(db.load_player_data(pid)?.items))
            .await
            .unwrap();
        let mut all: Vec<pb::WeaponInstance> = (items.into_iter())
            .filter_map(|i| pb::ItemInfo::decode(i.data.as_slice()).unwrap().item)
            .filter_map(|i| match i {
                pb::item_info::Item::Weapon(w) if w.instance_id > 9_000 => Some(w),
                _ => None,
            })
            .collect();
        all.sort_by_key(|w| w.instance_id);
        all
    };

    drop(login(srv.gate, &players[0].0, &players[0].1).await);
    let mended = stored().await;
    let counts: Vec<usize> = mended.iter().map(|w| w.random_property.len()).collect();
    assert!((1..=2).contains(&counts[0]), "{counts:?}");
    assert_eq!(counts[1..5], [0, 0, 0, 1]);
    assert_eq!(mended[4].random_property, own);
    let with_one = counts[5..].iter().filter(|&&n| n == 1).count();
    assert!((25..60).contains(&with_one), "about 45 of 60: {with_one}");
    assert!(counts[5..].iter().all(|&n| n <= 1));
    for (now, before) in mended.iter().zip(&bag) {
        let but_random = |w: &pb::WeaponInstance| pb::WeaponInstance {
            random_property: vec![],
            ..w.clone()
        };
        assert_eq!(but_random(now), but_random(before), "the rest stays");
    }

    // Those left without one are not drawn again.
    drop(login(srv.gate, &players[0].0, &players[0].1).await);
    assert_eq!(stored().await, mended, "once");
}

/// Tools made before durability was set (0, shown locked in the client's gathering menu) get
/// their table durability at login, kept from then on: one tool of each kind.
#[tokio::test]
async fn tools_without_durability_are_mended_at_login() {
    const WANT: [(u32, u32); 7] = [
        (1_001_001, 100),  // Harvest Gloves
        (1_002_001, 100),  // Lumber Axe
        (1_003_001, 100),  // Mining Hammer
        (1_004_001, 100),  // Bug Net
        (1_005_001, 100),  // Water Bottle
        (1_006_001, 1000), // Fishing Pole
        (1_006_005, 1500), // Green Leaf Fishing Rod
    ];
    let (srv, players) = server_with(&["a"], |db, ps| {
        for (n, (id, _)) in WANT.into_iter().enumerate() {
            give_weapon(db, ps[0].player_id, id, 9_001 + n as u32, 0);
        }
    })
    .await;
    let durabilities = |frames: &[Frame]| {
        let mut got: Vec<(u32, u32)> = frames
            .iter()
            .filter(|f| f.name == "PackNotice")
            .flat_map(|f| f.msg::<pb::PackNotice>().items)
            .filter_map(|d| match d.main_item?.item? {
                pb::item_info::Item::Weapon(w) if w.instance_id > 9_000 => {
                    Some((w.weapon_id, w.durability))
                }
                _ => None,
            })
            .collect();
        got.sort();
        got
    };
    for _ in 0..2 {
        let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
        assert_eq!(durabilities(&frames), WANT);
    }
}
