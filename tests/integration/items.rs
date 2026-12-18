//! Using items: vitality and energy potions, gift bags, gifts for friends; other items cannot be
//! used (food: tests/integration/buffs.rs; Agentia potions: tests/integration/potions.rs).

use bugfield::proto::{Message, Status, pb};
use bugfield::store::System;

use crate::common::{Client, Frame, give, give_weapon, login, next_named, server_with};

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
        (190, 1, false, Status::ModuleClose, vec![]),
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
