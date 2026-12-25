//! Locked weapons (gamedata::weapon_locks, game::rolls).
//!
//! Random rolls give a weapon of a locked family only to a player who ever had a tier of it.
//! The family table matches what the game's reward previews give, and boss chests are checked
//! as a player with no family and one with all of them see them.

use std::collections::{BTreeSet, HashSet};

use bugfield::game::PlayerState;
use bugfield::game::rolls::may_get;
use bugfield::gamedata::dungeons::DungeonChest;
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, System};

use crate::aberrant_fields::{enter, exit, open};
use crate::common::{
    Client, game_data, insert_named_player, login, past_the_story, reply_named, server_with,
};

/// Big Baguette (the hidden chest of 11101) and the family it opens: its five quality tiers.
const BIG_BAGUETTE: u32 = 1_101_305;
const BAGUETTE_FAMILY: [u32; 5] = [1_101_105, 1_101_205, 1_101_305, 1_101_405, 1_101_505];
/// A weapon of another locked family.
const ANOTHER_FAMILY: u32 = 1_102_504;
const GOLD: u32 = 101;

/// Items the player has had: the client's list of everything ever collected.
const EVER: i64 = 0;

/// A player in a fresh database who ever had these items, as the server loads them.
fn player_who_had(items: &[u32]) -> PlayerState {
    let db = Db::open_in_memory().unwrap();
    let row = insert_named_player(&db, "captain");
    for &i in items {
        db.put_record(row.player_id, System::CollectedItems, EVER, i.into(), &[])
            .unwrap();
    }
    let data = db.load_player_data(row.player_id).unwrap();
    PlayerState::load(row, data).unwrap()
}

/// The 24 weapons the Aberrant Fields' hidden chests hold (pools 3000001-3000416).
fn hidden_chest_weapons() -> BTreeSet<u32> {
    let items = &game_data().items;
    (3_000_001..=3_000_416)
        .flat_map(|p| items.reward_item_ids(p))
        .filter(|&i| items.tag(i) == Some(pb::EBagItemTag::Weapon as i32))
        .collect()
}

#[test]
fn the_table_locks_48_weapon_families_of_five_tiers() {
    let locks = &game_data().weapon_locks;
    let locked: Vec<u32> = locks.locked().collect();
    assert_eq!(locked.len(), 192);
    let families: BTreeSet<Vec<u32>> = (locked.iter())
        .map(|&i| locks.family(i).unwrap().to_vec())
        .collect();
    assert_eq!(families.len(), 48);
    for f in &families {
        // One weapon (type TTTT, index NN) at quality 1-5: TTTT Q NN.
        let tiers: Vec<u32> = f.iter().map(|i| i / 100 % 10).collect();
        assert_eq!(tiers, [1, 2, 3, 4, 5], "{f:?}");
        assert!(
            f.iter()
                .all(|i| i / 1000 == f[0] / 1000 && i % 100 == f[0] % 100),
            "{f:?}"
        );
    }
    for &i in &locked {
        assert!(
            locks.family(i).unwrap().contains(&i),
            "{i} in its own family"
        );
    }
    assert_eq!(locks.family(BIG_BAGUETTE), Some(&BAGUETTE_FAMILY[..]));
    assert_eq!(locks.family(GOLD), None);
}

#[test]
fn every_hidden_chest_weapon_opens_a_family() {
    let locks = &game_data().weapon_locks;
    let hidden = hidden_chest_weapons();
    assert_eq!(hidden.len(), 24);
    for &w in &hidden {
        assert!(locks.family(w).is_some(), "{w}");
    }
    let opened: HashSet<&[u32]> = hidden.iter().filter_map(|&w| locks.family(w)).collect();
    assert_eq!(
        opened.len(),
        24,
        "one family each; the other 24 open elsewhere"
    );
}

#[test]
fn a_locked_weapon_rolls_only_for_a_player_who_had_its_family() {
    let data = game_data();
    let fresh = player_who_had(&[]);
    assert!(!may_get(&fresh, data, 1_101_505));
    assert!(!may_get(&fresh, data, ANOTHER_FAMILY));
    assert!(may_get(&fresh, data, GOLD), "currency is never locked");
    let open_weapon = (data.items.reward_item_ids(3_010_121).into_iter())
        .find(|&i| {
            data.items.tag(i) == Some(pb::EBagItemTag::Weapon as i32)
                && data.weapon_locks.family(i).is_none()
        })
        .unwrap();
    assert!(
        may_get(&fresh, data, open_weapon),
        "{open_weapon}: in no family"
    );

    for tier in BAGUETTE_FAMILY {
        let had = player_who_had(&[tier]);
        for t in BAGUETTE_FAMILY {
            assert!(may_get(&had, data, t), "had {tier}: {t} rolls");
        }
        assert!(
            !may_get(&had, data, ANOTHER_FAMILY),
            "another family stays locked"
        );
    }
}

/// The Global main fields with a boss chest, and its index in each one's list.
fn boss_chests() -> Vec<(u32, u32)> {
    let data = game_data();
    let mut fields: Vec<(u32, u32)> = (data.dungeons.values())
        .filter(|d| [1, 2, 3, 5].contains(&(d.id / 10_000)) && !d.objectives.is_empty())
        .filter_map(|d| {
            let i = (d.chests.iter())
                .position(|&b| data.dungeon_chests.kind(b) == Some(DungeonChest::Boss))?;
            Some((d.id, i as u32))
        })
        .collect();
    fields.sort_unstable();
    fields
}

/// Every item the boss chests of these fields show.
async fn boss_chest_items(c: &mut Client, fields: &[(u32, u32)]) -> Vec<u32> {
    let mut seen = vec![];
    for &(field, boss) in fields {
        enter(c, field).await;
        c.send(&pb::DungeonFinishReq::default()).await;
        reply_named(c, "DungeonFinishRsp").await;
        let shown = open(c, boss).await;
        assert_eq!(shown.status, Status::Ok as i32, "{field}");
        seen.extend(
            shown
                .items
                .iter()
                .filter_map(|d| d.main_item.as_ref())
                .map(|m| m.item_id),
        );
        exit(c).await;
    }
    seen
}

/// Each boss chest draws two weapons from a group where most are locked: twelve chests show
/// none to a player with no family, and some to one who had them all.
#[tokio::test]
async fn boss_chests_give_locked_weapons_only_to_who_had_their_family() {
    let every_tier: Vec<u32> = (game_data().weapon_locks.locked()).collect();
    let (srv, players) = server_with(&["fresh", "veteran"], |db, rows| {
        for row in rows {
            past_the_story(db, row.player_id);
        }
        for &i in &every_tier {
            db.put_record(
                rows[1].player_id,
                System::CollectedItems,
                EVER,
                i.into(),
                &[],
            )
            .unwrap();
        }
    })
    .await;
    let fields: Vec<(u32, u32)> = boss_chests().into_iter().take(12).collect();
    assert_eq!(fields.len(), 12);
    let locks = &game_data().weapon_locks;
    let locked = |items: &[u32]| items.iter().filter(|&&i| locks.family(i).is_some()).count();

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let fresh = boss_chest_items(&mut c, &fields).await;
    assert!(fresh.len() >= 12 * 5, "{} items", fresh.len());
    assert_eq!(locked(&fresh), 0, "no family had: no locked weapon");

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let veteran = boss_chest_items(&mut c, &fields).await;
    assert!(
        locked(&veteran) > 0,
        "every family had: locked weapons roll"
    );
}

/// Picking up a hidden chest's weapon records it among the items ever collected, which opens
/// its family.
#[tokio::test]
async fn a_hidden_chest_opens_its_family() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter(&mut c, 11_101).await;
    open(&mut c, 6).await;
    c.send(&pb::TreasureBoxPickupReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        box_index: 6,
        pick_index: -1,
        ..Default::default()
    })
    .await;
    reply_named(&mut c, "TreasureBoxPickupRsp").await;
    c.send(&pb::GetCollectItemIdsReq::default()).await;
    let ever = reply_named(&mut c, "GetCollectItemIdsRsp")
        .await
        .msg::<pb::GetCollectItemIdsRsp>();
    assert!(ever.item_ids.contains(&BIG_BAGUETTE));
    let had = player_who_had(&ever.item_ids);
    assert!(
        BAGUETTE_FAMILY
            .iter()
            .all(|&t| may_get(&had, game_data(), t))
    );
}
