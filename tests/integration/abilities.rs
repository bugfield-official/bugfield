//! The Laplace tree: crystals picked up pay Stein Crystals (and those found before are paid at
//! login), an ability opens with its item and goes up a level for Stein Crystals, each level
//! giving its item; with the request bodies the client sends.

use std::collections::BTreeSet;

use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, enter_field, found_before, game_data, give, held, login, next_named, server_with,
};

const STEIN_CRYSTAL: u32 = 103;
const CRYSTALS: u32 = 8; // ECollectionType
/// Ability 1010: opened by 102000001; levels cost 10, 20, 30 Stein Crystals and give
/// 110001011, 110001012, 110001013.
const ABILITY: u32 = 1010;
const OPENS_IT: u32 = 102_000_001;
/// Ability 1020 (opened by 102000002): five levels.
const OTHER: u32 = 1020;
const OPENS_OTHER: u32 = 102_000_002;

fn raised(db: &Db, pid: u32, ability_id: u32, level: u32) {
    let a = pb::PlayerAbility { ability_id, level };
    db.put_record(
        pid,
        System::Abilities,
        0,
        ability_id.into(),
        &a.encode_to_vec(),
    )
    .unwrap();
}

async fn level_up(c: &mut Client, ability_id: u32) -> pb::PlayerAbilityLevelUpRsp {
    c.send(&pb::PlayerAbilityLevelUpReq { ability_id }).await;
    next_named(c, "PlayerAbilityLevelUpRsp").await.msg()
}

fn items(rsp: &[pb::ItemDetail]) -> Vec<u32> {
    (rsp.iter())
        .filter_map(|d| d.main_item.as_ref().map(|m| m.item_id))
        .collect()
}

/// Crystals found equal the Stein Crystals held plus those the player's abilities cost.
#[tokio::test]
async fn a_crystal_found_pays_a_stein_crystal() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await; // Garden Day (scene 1)
    for (crystal, paid) in [(10_800_001, vec![STEIN_CRYSTAL]), (10_800_001, vec![])] {
        c.send(&pb::CollectingReq { item_id: crystal }).await;
        let r: pb::CollectingRsp = next_named(&mut c, "CollectingRsp").await.msg();
        assert_eq!((r.status, items(&r.items)), (Status::Ok as i32, paid));
    }
}

/// Crystals found before pickups were paid: what is owed (found, less held and spent on
/// levels) is paid at login, once.
#[tokio::test]
async fn crystals_found_before_are_paid_at_login() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        found_before(db, pid, 1, CRYSTALS, 1..=30);
        give(db, pid, STEIN_CRYSTAL, 5);
        give(db, pid, OPENS_IT, 1);
        raised(db, pid, ABILITY, 1); // Cost 10
    })
    .await;
    let (row, token) = &players[0];
    let (c, frames) = login(srv.gate, row, token).await;
    assert_eq!(
        held(&frames, STEIN_CRYSTAL),
        20,
        "30 found: 5 held, 10 spent, 15 paid"
    );
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, frames) = login(srv.gate, row, token).await;
    assert_eq!(held(&frames, STEIN_CRYSTAL), 20, "nothing more owed");
}

/// An ability is listed once its item is held (level 0 until raised); raising it spends the
/// level's Stein Crystals and gives the level's item; the refusals.
#[tokio::test]
async fn abilities_open_with_their_item_and_rise_for_stein_crystals() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, OPENS_IT, 1);
        give(db, pid, OPENS_OTHER, 1);
        give(db, pid, STEIN_CRYSTAL, 25);
        raised(db, pid, OTHER, 5);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::PlayerAbilityListReq {}).await;
    let list: pb::PlayerAbilityListRsp = next_named(&mut c, "PlayerAbilityListRsp").await.msg();
    let got: Vec<(u32, u32)> = (list.ability_list.iter())
        .map(|a| (a.ability_id, a.level))
        .collect();
    assert_eq!(got, [(ABILITY, 0), (OTHER, 5)]);

    let r = level_up(&mut c, ABILITY).await;
    assert_eq!(r.status, Status::Ok as i32);
    let a = r.ability.unwrap();
    assert_eq!((a.ability_id, a.level), (ABILITY, 1));
    assert_eq!(items(&r.items), [110_001_011], "level 1's item");
    for (id, status, why) in [
        (ABILITY, Status::ItemNotEnough, "level 2 costs 20, 15 left"),
        (OTHER, Status::AbilityLevelLimit, "at its last level"),
        (1030, Status::AbilityNotUnlock, "its item not held"),
        (0, Status::AbilityNotUnlock, "none named"),
    ] {
        assert_eq!(level_up(&mut c, id).await.status, status as i32, "{why}");
    }
}

/// An Atlas box that gives an ability's item opens it: the client is told
/// (PlayerAbilityUnlockNotice), and the ability is listed.
#[tokio::test]
async fn an_atlas_box_opens_an_ability() {
    const ATLAS: u32 = 100_000_008;
    const KEY: u32 = 301;
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, ATLAS, 1);
        give(db, rows[0].player_id, KEY, 3);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // Double Jump's box (31), then box 11, which asks for Double Jump and gives 120010001;
    // everything heard until the list's reply.
    for box_id in [31, 11] {
        c.send(&pb::AbilityBadgePageBoxActiveReq { page: 1, box_id })
            .await;
    }
    c.send(&pb::PlayerAbilityListReq {}).await;
    let mut told = Vec::new();
    loop {
        let f = c.recv_one().await;
        match f.name {
            "AbilityBadgePageBoxActiveRsp" => {
                let r: pb::AbilityBadgePageBoxActiveRsp = f.msg();
                assert_eq!(r.status, Status::Ok as i32, "box {}", r.box_id);
            }
            "PlayerAbilityUnlockNotice" => {
                told.push(f.msg::<pb::PlayerAbilityUnlockNotice>().ability_id);
            }
            "PlayerAbilityListRsp" => {
                let list: pb::PlayerAbilityListRsp = f.msg();
                assert_eq!(told, [10010], "told once, for 120010001's ability");
                assert_eq!(
                    (list.ability_list.iter())
                        .map(|a| (a.ability_id, a.level))
                        .collect::<Vec<_>>(),
                    [(10010, 0)]
                );
                return;
            }
            _ => {}
        }
    }
}

async fn list(c: &mut Client) -> Vec<(u32, u32)> {
    c.send(&pb::PlayerAbilityListReq {}).await;
    let r: pb::PlayerAbilityListRsp = next_named(c, "PlayerAbilityListRsp").await.msg();
    (r.ability_list.iter())
        .map(|a| (a.ability_id, a.level))
        .collect()
}

/// Every map's Astral Atlas page, as a player plays it: every box bought in an order the tree
/// allows opens exactly the abilities its items open (told once each, listed at level 0), and
/// each of them rises to its last level for Stein Crystals. A player who opened none lists
/// none (so no ability can light the Ability tab).
#[tokio::test]
async fn every_atlas_page_opens_its_abilities() {
    let data = game_data();
    let mut pages: Vec<_> = data.atlas.pages.values().collect();
    pages.sort_by_key(|p| p.id);
    let (srv, players) = server_with(&["all", "none"], |db, rows| {
        let pid = rows[0].player_id;
        for p in &pages {
            give(db, pid, p.opener, 1);
            give(db, pid, p.key, p.boxes.values().map(|b| b.cost).sum());
        }
        give(db, pid, STEIN_CRYSTAL, 100_000);
    })
    .await;

    let (mut none, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(list(&mut none).await, [], "no ability item held");

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut opened = BTreeSet::new();
    for page in &pages {
        let mut left: BTreeSet<u32> = page.boxes.keys().copied().collect();
        let mut told = Vec::new();
        // Buy what the tree allows until nothing more can be bought.
        while !left.is_empty() {
            let mut bought = Vec::new();
            for &box_id in &left {
                c.send(&pb::AbilityBadgePageBoxActiveReq {
                    page: page.id,
                    box_id,
                })
                .await;
                loop {
                    let f = c.recv_one().await;
                    match f.name {
                        "PlayerAbilityUnlockNotice" => {
                            told.push(f.msg::<pb::PlayerAbilityUnlockNotice>().ability_id);
                        }
                        "AbilityBadgePageBoxActiveRsp" => {
                            let r: pb::AbilityBadgePageBoxActiveRsp = f.msg();
                            if r.status == Status::Ok as i32 {
                                bought.push(box_id);
                            }
                            break;
                        }
                        _ => {}
                    }
                }
            }
            assert!(
                !bought.is_empty(),
                "page {}: boxes {left:?} never open",
                page.id
            );
            for b in bought {
                left.remove(&b);
            }
        }
        let expected: BTreeSet<u32> = (page.boxes.values())
            .flat_map(|b| &b.items)
            .filter_map(|&(item, _)| data.abilities.opened_by(item))
            .map(|a| a.id)
            .collect();
        told.sort_unstable();
        assert_eq!(
            told,
            expected.iter().copied().collect::<Vec<_>>(),
            "page {}: each ability its boxes open, told once",
            page.id
        );
        opened.extend(expected);
    }
    assert_eq!(opened.len(), 63, "the 63 abilities the Atlas boxes open");
    assert_eq!(
        list(&mut c).await,
        opened.iter().map(|&id| (id, 0)).collect::<Vec<_>>()
    );

    for &id in &opened {
        let ability = data.abilities.get(id).unwrap();
        for (n, level) in ability.levels.iter().enumerate() {
            let r = level_up(&mut c, id).await;
            assert_eq!(
                r.status,
                Status::Ok as i32,
                "ability {id} to level {}",
                n + 1
            );
            assert_eq!(
                items(&r.items),
                [level.gives],
                "ability {id} level {}'s item",
                n + 1
            );
        }
        assert_eq!(
            level_up(&mut c, id).await.status,
            Status::AbilityLevelLimit as i32,
            "ability {id} at its last level"
        );
    }
    let maxed: Vec<(u32, u32)> = (opened.iter())
        .map(|&id| (id, data.abilities.get(id).unwrap().levels.len() as u32))
        .collect();
    assert_eq!(list(&mut c).await, maxed);
}
