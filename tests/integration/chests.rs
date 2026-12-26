//! Chests: a field chest opens once until it refreshes and its contents reach the bag on the
//! pickup; a won encounter drops a chest that opens the same way; a big chest's reward is fixed.

use bugfield::proto::Status;
use bugfield::proto::pb::{self, BattleState, TreasureBoxType, item_detail};

use crate::common::{Client, enter_field, field_chests, login, next_named, server_with};

const CHEST: u32 = 74; // Index 74 of scene 1, chest 10105

pub async fn open(c: &mut Client, box_type: TreasureBoxType, index: u32) -> pb::TreasureBoxOpenRsp {
    c.send(&pb::TreasureBoxOpenReq {
        box_type: box_type as i32,
        treasure_box_index: index,
        ..Default::default()
    })
    .await;
    next_named(c, "TreasureBoxOpenRsp").await.msg()
}

pub async fn pickup(
    c: &mut Client,
    box_type: TreasureBoxType,
    index: u32,
) -> pb::TreasureBoxPickupRsp {
    c.send(&pb::TreasureBoxPickupReq {
        box_type: box_type as i32,
        box_index: index,
        pick_index: -1,
        ..Default::default()
    })
    .await;
    next_named(c, "TreasureBoxPickupRsp").await.msg()
}

fn ids(items: &[pb::ItemDetail]) -> Vec<u32> {
    items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect()
}

#[tokio::test]
async fn a_field_chest_opens_once_and_its_contents_reach_the_bag() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        field_chests(db, rows[0].player_id, [CHEST])
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let o = open(&mut c, TreasureBoxType::Static, CHEST).await;
    assert_eq!(o.status, Status::Ok as i32);
    assert_eq!(ids(&o.items)[0], 101, "the currency first");
    assert!(
        (1..=8).contains(&o.items.len()),
        "and at most two modules, three materials, a weapon and drinks"
    );
    assert!(
        o.next_refresh_time > 0,
        "CollectionTreasureBox: back in 4 h"
    );
    assert_eq!(
        ids(&open(&mut c, TreasureBoxType::Static, CHEST).await.items),
        ids(&o.items),
        "opened again before the pickup: the same contents"
    );

    let p = pickup(&mut c, TreasureBoxType::Static, CHEST).await;
    assert_eq!(
        (p.status, ids(&p.items)),
        (Status::Ok as i32, ids(&o.items))
    );
    assert_eq!(
        open(&mut c, TreasureBoxType::Static, CHEST).await.status,
        Status::TreasureBoxNotExist as i32,
        "open until it refreshes"
    );
    assert_eq!(
        pickup(&mut c, TreasureBoxType::Static, CHEST).await.status,
        Status::TreasureBoxNotExist as i32
    );
    assert_eq!(
        open(&mut c, TreasureBoxType::Static, 9).await.status,
        Status::TreasureBoxNotExist as i32,
        "no chest there"
    );
}

/// On a field, the Snowdome (1001) and the hotpot map (1002).
#[tokio::test]
async fn a_won_encounter_drops_a_chest_on_every_kind_of_map() {
    for (scene_id, encounter_id) in [(1, 1001), (1001, 1_001_001), (1002, 1_002_001)] {
        let (srv, players) = server_with(&["a"], |_, _| {}).await;
        let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        enter_field(&mut c).await;
        if scene_id != 1 {
            c.send(&pb::ChangeSceneChannelReq {
                scene_id,
                ..Default::default()
            })
            .await;
            let moved: pb::ChangeSceneChannelRsp =
                next_named(&mut c, "ChangeSceneChannelRsp").await.msg();
            assert_eq!(moved.status, Status::Ok as i32, "map {scene_id}");
        }
        for state in [BattleState::Start, BattleState::Finish] {
            c.send(&pb::BattleEncounterStateUpdateReq {
                encounter_id,
                battle_state: state as i32,
            })
            .await;
        }
        next_named(&mut c, "BattleEncounterStateUpdateRsp").await;
        let won = next_named(&mut c, "BattleEncounterStateUpdateRsp")
            .await
            .msg::<pb::BattleEncounterStateUpdateRsp>();
        assert_eq!(
            won.encounter.unwrap().state,
            BattleState::Finish as i32,
            "a won fight finishes the encounter"
        );
        let chest = won.dynamic_treasure_box_base_info.expect("a dropped chest");
        assert_eq!(chest.box_id, 300_000);

        let o = open(&mut c, TreasureBoxType::Dynamic, chest.index).await;
        assert_eq!(o.status, Status::Ok as i32, "map {scene_id}");
        assert!(!o.items.is_empty(), "map {scene_id}");
        let p = pickup(&mut c, TreasureBoxType::Dynamic, chest.index).await;
        assert_eq!(ids(&p.items), ids(&o.items), "map {scene_id}");
        assert_eq!(
            open(&mut c, TreasureBoxType::Dynamic, chest.index)
                .await
                .status,
            Status::TreasureBoxNotExist as i32,
            "gone after the pickup"
        );
    }
}

/// The gear of an item shown in a chest: (instance id, level, stats), if it is gear.
pub fn gear(d: &pb::ItemDetail) -> Option<(u32, u32, u32)> {
    match d.main_item.as_ref()?.item.as_ref()? {
        pb::item_info::Item::Weapon(w) => Some((w.instance_id, w.level, w.attack)),
        pb::item_info::Item::Armor(a) => Some((a.instance_id, a.level, a.main_property_val)),
        _ => None,
    }
}

/// Gear is rolled when the chest opens and shown whole; the pickup gives that piece.
#[tokio::test]
async fn chest_gear_is_shown_whole_and_picked_up_as_shown() {
    const CHESTS: u32 = 15; // Their things fit into the exploration bag
    let (srv, players) = server_with(&["a"], |db, rows| {
        field_chests(db, rows[0].player_id, 0..CHESTS)
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let (mut seen, mut kinds) = (Vec::new(), Vec::new());
    for index in 0..CHESTS {
        let o = open(&mut c, TreasureBoxType::Static, index).await;
        assert_eq!(o.status, Status::Ok as i32);
        let shown: Vec<_> = o.items.iter().filter_map(gear).collect();
        if shown.is_empty() {
            continue;
        }
        assert!(
            shown
                .iter()
                .all(|(id, level, stat)| *id > 0 && *level > 0 && *stat > 0),
            "rolled whole at the opening: {shown:?}"
        );
        let p = pickup(&mut c, TreasureBoxType::Static, index).await;
        assert_eq!(p.status, Status::Ok as i32);
        let got: Vec<_> = p.items.iter().filter_map(gear).collect();
        assert_eq!(got, shown, "the pickup gives the pieces shown");
        seen.extend(shown);
        let pieces = (o.items.iter()).filter(|d| gear(d).is_some());
        kinds.extend(
            pieces
                .filter_map(|d| d.main_item.as_ref())
                .map(|m| m.item_id),
        );
    }
    assert!(!seen.is_empty(), "{CHESTS} chests rolled no gear");
    let mut ids: Vec<u32> = seen.iter().map(|g| g.0).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), seen.len(), "an instance id is given once");

    // Home, the pieces reach the bag and are collected for good (the client's "new" marks,
    // the weapon families they open).
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: bugfield::gamedata::PLAZA,
        ..Default::default()
    })
    .await;
    next_named(&mut c, "ChangeSceneChannelRsp").await;
    c.send(&pb::GetCollectItemIdsReq::default()).await;
    let ever = next_named(&mut c, "GetCollectItemIdsRsp")
        .await
        .msg::<pb::GetCollectItemIdsRsp>();
    let missing: Vec<u32> = (kinds.iter())
        .filter(|k| !ever.item_ids.contains(k))
        .copied()
        .collect();
    assert!(missing.is_empty(), "not collected: {missing:?}");
}

/// Orison School (scene 1003): its two big chests' fixed rewards, from pools 1653101 / 1653102.
///
/// A big chest's reward goes straight into the bag, not the exploration bag: the first, the
/// Happy Cheers action item, unlocks the action at once, told after the bag's PackNotice.
#[tokio::test]
async fn a_big_chest_gives_its_fixed_reward_and_an_action_item_unlocks_the_action() {
    const ORISON: u32 = 1003;
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: ORISON,
        ..Default::default()
    })
    .await;
    c.recv(4).await;

    let cheers = open(&mut c, TreasureBoxType::Static, 0).await;
    assert_eq!(
        (cheers.status, ids(&cheers.items)),
        (Status::Ok as i32, vec![713_265])
    );
    let set = open(&mut c, TreasureBoxType::Static, 1).await;
    assert_eq!(
        ids(&set.items),
        [4_200_651, 4_200_652, 4_200_653],
        "the whole Summer Secret set"
    );
    let into_bag = |p: &pb::TreasureBoxPickupRsp| {
        p.status == Status::Ok as i32
            && (p.items.iter()).all(|d| d.pack_type != item_detail::PackType::TempPack as i32)
    };
    let p = pickup(&mut c, TreasureBoxType::Static, 0).await;
    assert!(into_bag(&p), "{p:?}");
    let unlocks = next_named(&mut c, "AchieveActionUnLockNotice")
        .await
        .msg::<pb::AchieveActionUnLockNotice>();
    assert!(unlocks.action_id_lst.contains(&3265), "{unlocks:?}");
    let p = pickup(&mut c, TreasureBoxType::Static, 1).await;
    assert!(into_bag(&p), "{p:?}");
}
