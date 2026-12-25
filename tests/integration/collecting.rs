//! Field collectibles: picking one up records it in the current scene's collection of its type;
//! its reward is claimed once, in its own scene.

use bugfield::proto::{Status, pb};

use bugfield::gamedata::{PLAZA, TUTORIAL};

use crate::common::{Client, enter_field, found_before, login, next_named, server, server_with};

/// The tutorial field's: a crystal (type 8, no reward) and a document (type 1, reward 101).
const CRYSTAL: u32 = 10_800_001;
const DOCUMENT: u32 = 10_100_001;
/// Garden Day's area 1001 (scene 1): a document.
const GARDEN_DOCUMENT: u32 = 10_101_015;
/// A plaza document: in no area, no reward.
const PLAZA_DOCUMENT: u32 = 10_199_001;

fn level(c: &pb::CollectionData) -> (u32, u32) {
    (c.level, c.exp)
}

/// Crystals found raise the field's crystal level (Level.json CrystalLevel, scene 1: level 1
/// needs 1, level 2 needs 3), in the pickup's reply and in the scene's data; a collection saved
/// without level/exp is shown with them (64 crystals in Garden Day = level 10, exp 7).
#[tokio::test]
async fn crystals_found_raise_the_fields_crystal_level() {
    let (srv, players) = server_with(&["a", "b"], |db, p| {
        found_before(db, p[1].player_id, 1, 8, 10_801_001..10_801_065);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    for (id, want) in [
        (10_801_001, (2, 0)),
        (10_801_002, (2, 1)),
        (10_801_002, (2, 1)),
    ] {
        c.send(&pb::CollectingReq { item_id: id }).await;
        let r = next_named(&mut c, "CollectingRsp")
            .await
            .msg::<pb::CollectingRsp>();
        assert_eq!(r.status, Status::Ok as i32);
        assert_eq!(level(&r.collections[0]), want, "after {id}");
    }

    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    b.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let data = next_named(&mut b, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let crystals = data.collections.iter().find(|c| c.r#type == 8).unwrap();
    assert_eq!((crystals.item_map.len(), level(crystals)), (64, (10, 7)));

    // The 65th: the reply lists it alone (the client toasts every item listed), with the
    // collection's level.
    b.send(&pb::CollectingReq {
        item_id: 10_801_065,
    })
    .await;
    let r = next_named(&mut b, "CollectingRsp")
        .await
        .msg::<pb::CollectingRsp>();
    let col = &r.collections[0];
    assert_eq!(
        col.item_map.keys().copied().collect::<Vec<_>>(),
        [10_801_065]
    );
    assert_eq!(level(col), (10, 8));
}

#[tokio::test]
async fn collectibles_are_recorded_once() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for _ in 0..2 {
        c.send(&pb::CollectingReq { item_id: CRYSTAL }).await;
        let r = next_named(&mut c, "CollectingRsp")
            .await
            .msg::<pb::CollectingRsp>();
        assert_eq!(r.status, Status::Ok as i32);
        assert_eq!(r.collections.len(), 1);
        let col = &r.collections[0];
        assert_eq!(col.r#type, 8);
        assert_eq!(col.item_map.len(), 1, "picking it up again adds nothing");
        assert_eq!(
            col.item_map[&CRYSTAL].status,
            pb::RewardStatus::NotReward as i32
        );
    }
    c.send(&pb::CollectingReq { item_id: 1 }).await;
    let r = next_named(&mut c, "CollectingRsp")
        .await
        .msg::<pb::CollectingRsp>();
    assert_eq!(r.status, Status::CfgNotFound as i32);
}

async fn claim(c: &mut Client, item_id: u32) -> pb::CollectionRewardRsp {
    c.send(&pb::CollectionRewardReq { item_id }).await;
    next_named(c, "CollectionRewardRsp").await.msg()
}

/// A reward is claimed in the item's own scene only, once: elsewhere BAD_REQ, collected or not
/// (an uncollected item's scene is its area's); not collected NOT_COLLECTED (an item in no area,
/// as the plaza's, too); an item without a reward answers OK, Reward, no items. From the
/// plaza: its own 10199001/4 OK, 10199002/3/5 NOT_COLLECTED, the tutorial's and Garden's BAD_REQ.
#[tokio::test]
async fn rewards_are_claimed_once_in_the_items_own_scene() {
    let (srv, players) = server_with(&["tutorial", "plaza"], |db, p| {
        db.set_location(p[0].player_id, TUTORIAL, p[0].player_id)
            .unwrap();
        found_before(db, p[1].player_id, TUTORIAL, 1, [DOCUMENT]);
        found_before(db, p[1].player_id, PLAZA, 1, [PLAZA_DOCUMENT]);
    })
    .await;
    let reward = pb::RewardStatus::Reward as i32;

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for (id, status, why) in [
        (0, Status::BadReq, "none named"),
        (1, Status::BadReq, "no such item"),
        (DOCUMENT, Status::NotCollected, "not collected"),
        (
            GARDEN_DOCUMENT,
            Status::BadReq,
            "Garden's, from the tutorial",
        ),
        (
            PLAZA_DOCUMENT,
            Status::NotCollected,
            "in no area, not collected",
        ),
    ] {
        let r = claim(&mut c, id).await;
        assert_eq!(r.status, status as i32, "{why}");
        assert_eq!(
            (r.collection_reward_data, r.items.len()),
            (None, 0),
            "{why}"
        );
    }
    for id in [DOCUMENT, CRYSTAL] {
        c.send(&pb::CollectingReq { item_id: id }).await;
        next_named(&mut c, "CollectingRsp").await;
    }
    let paid = claim(&mut c, DOCUMENT).await;
    assert_eq!(paid.status, Status::Ok as i32);
    assert!(!paid.items.is_empty(), "reward 101 pays");
    let none = claim(&mut c, CRYSTAL).await;
    assert_eq!(none.status, Status::Ok as i32, "no reward: OK all the same");
    assert!(none.items.is_empty());
    for (r, id) in [(&paid, DOCUMENT), (&none, CRYSTAL)] {
        let d = r.collection_reward_data.unwrap();
        assert_eq!((d.item_id, d.status), (id, reward));
        assert_eq!(
            claim(&mut c, id).await.status,
            Status::CollectionAlreadyRewarded as i32,
            "{id} once"
        );
    }

    // The plaza: its own collected item OK; one collected in the tutorial BAD_REQ there.
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let r = claim(&mut c, PLAZA_DOCUMENT).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.collection_reward_data.map(|d| d.status), Some(reward));
    assert!(r.items.is_empty(), "plaza documents have no reward");
    let r = claim(&mut c, DOCUMENT).await;
    assert_eq!(r.status, Status::BadReq as i32, "collected in the tutorial");
    assert!(r.items.is_empty());
}
