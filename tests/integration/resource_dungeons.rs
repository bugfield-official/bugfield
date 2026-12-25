//! Resource dungeons (the Sequence, Training, Model and Phantom Moon Fields): which stages open,
//! the final box a clear offers (paid in Stamina, shown, picked up), and sweeps.

use bugfield::proto::{Status, pb};

use crate::common::{
    CHAR, Client, Frame, game_data, give, held, held_in, login, next_named, no_event_quests,
    reply_named, server_with, try_named,
};

/// Stamina: what a resource stage's box or sweep costs.
const STAMINA: u32 = 10;
/// Drills for New Records (a Sequence Field), stages 1-3: levels 1, 10, 15; each 30 Stamina.
const DRILLS_1: u32 = 120101;
const DRILLS_2: u32 = 120102;
const DRILLS_3: u32 = 120103;
/// Its stage 8: not open (and level 60).
const DRILLS_8: u32 = 120108;
/// Starcoin Retrieval stages 1-2 (levels 1, 10): pay gold.
const STARCOIN_1: u32 = 120201;
const STARCOIN_2: u32 = 120202;
/// An Aberrant Field: a dungeon, no resource stage.
const ABERRANT: u32 = 11101;
const COST: i64 = 30;
const GOLD: u32 = 101;
const PLAYER_EXP: u32 = 1;
/// Drills stage 1's pool: 8-9 of these EXP books and 300 player EXP.
const EXP_BOOK: u32 = 191;

async fn enter(c: &mut Client, dungeon_id: u32) -> i32 {
    c.send(&pb::DungeonEnterReq {
        dungeon_id,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    reply_named(c, "DungeonEnterRsp")
        .await
        .msg::<pb::DungeonEnterRsp>()
        .status
}

/// Enter (must be allowed) and finish a dungeon; the finish's reply.
async fn clear(c: &mut Client, dungeon_id: u32) -> pb::DungeonFinishRsp {
    assert_eq!(
        enter(c, dungeon_id).await,
        Status::Ok as i32,
        "enter {dungeon_id}"
    );
    c.send(&pb::DungeonFinishReq::default()).await;
    reply_named(c, "DungeonFinishRsp").await.msg()
}

async fn exit(c: &mut Client) {
    c.send(&pb::DungeonExitReq::default()).await;
    reply_named(c, "DungeonExitRsp").await;
}

async fn open_box(c: &mut Client) -> pb::TreasureBoxOpenRsp {
    c.send(&pb::TreasureBoxOpenReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        ..Default::default()
    })
    .await;
    reply_named(c, "TreasureBoxOpenRsp").await.msg()
}

async fn pick_up(c: &mut Client, pick_index: i32) -> pb::TreasureBoxPickupRsp {
    c.send(&pb::TreasureBoxPickupReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        pick_index,
        ..Default::default()
    })
    .await;
    reply_named(c, "TreasureBoxPickupRsp").await.msg()
}

async fn sweep(c: &mut Client, dungeon_id: u32) -> pb::DungeonSweepRsp {
    c.send(&pb::DungeonSweepReq { dungeon_id }).await;
    reply_named(c, "DungeonSweepRsp").await.msg()
}

/// The item ids a reply lists, and whether any waits in the chest (TempStorageArea).
fn ids(items: &[pb::ItemDetail]) -> (Vec<u32>, bool) {
    let mut ids: Vec<u32> = items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect();
    ids.sort_unstable();
    let waiting = items
        .iter()
        .any(|d| d.pack_type == pb::item_detail::PackType::TempStorageArea as i32);
    (ids, waiting)
}

/// The count of an item a reply lists.
fn num(items: &[pb::ItemDetail], item: u32) -> i64 {
    held_in(
        &pb::PackNotice {
            items: items.to_vec(),
            ..Default::default()
        },
        item,
    )
}

#[tokio::test]
async fn a_stage_opens_with_its_field_the_players_level_and_the_stage_before() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 100)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        enter(&mut c, DRILLS_8).await,
        Status::DungeonUnlock as i32,
        "a stage its field does not open"
    );
    assert_eq!(
        enter(&mut c, DRILLS_2).await,
        Status::DungeonUnlock as i32,
        "stage 1 not cleared yet"
    );
    // A refused entry changes nothing: no record, not in the dungeon.
    c.send(&pb::DungeonViewReq {
        dungeon_id: DRILLS_2,
    })
    .await;
    let seen = reply_named(&mut c, "DungeonViewRsp")
        .await
        .msg::<pb::DungeonViewRsp>();
    assert_eq!(seen.dungeon_data.unwrap().enter_times, 0);
    assert_eq!(
        open_box(&mut c).await.status,
        Status::PlayerNotInDungeon as i32
    );
    clear(&mut c, DRILLS_1).await;
    exit(&mut c).await;
    assert_eq!(
        enter(&mut c, STARCOIN_2).await,
        Status::DungeonUnlock as i32,
        "each series opens on its own"
    );
    assert_eq!(
        enter(&mut c, DRILLS_2).await,
        Status::Ok as i32,
        "level 10, exactly the stage's own"
    );
    c.send(&pb::DungeonFinishReq::default()).await;
    reply_named(&mut c, "DungeonFinishRsp").await;
    exit(&mut c).await;
    assert_eq!(
        enter(&mut c, DRILLS_3).await,
        Status::DungeonUnlock as i32,
        "level 15 needed, the player is 10"
    );
    assert_eq!(
        enter(&mut c, ABERRANT).await,
        Status::Ok as i32,
        "other dungeons are not resource stages"
    );
}

/// The map's data lists the player's stages of that map, as their records have them now: the
/// client opens the stage after a cleared one from it. An old copy in the stored map data gives
/// way; a stage only seen stays.
#[tokio::test]
async fn a_map_lists_the_stages_cleared_so_far() {
    use bugfield::proto::Message;
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, STAMINA, 100);
        let seen = |dungeon_id| pb::DungeonData {
            dungeon_id,
            ..Default::default()
        };
        let data = pb::SceneData {
            scene_id: 1,
            dungeons: vec![seen(DRILLS_2), seen(DRILLS_1)],
            ..Default::default()
        };
        let row = bugfield::store::SceneRow {
            scene_id: 1,
            process: 0,
            pos: None,
            rot: None,
            data: data.encode_to_vec(),
            source: "capture".into(),
        };
        db.put_scene(pid, &row).unwrap();
        // A stage of another field.
        let elsewhere = pb::DungeonData {
            dungeon_id: 220_201,
            finish_times: 1,
            ..Default::default()
        };
        db.put_dungeon(pid, 220_201, &elsewhere.encode_to_vec())
            .unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let listed = async |c: &mut Client, scene_id: u32| -> Vec<(u32, u32)> {
        c.send(&pb::ChangeSceneChannelReq {
            scene_id,
            ..Default::default()
        })
        .await;
        loop {
            let data = (next_named(c, "SceneDataNotice").await)
                .msg::<pb::SceneDataNotice>()
                .data
                .unwrap();
            if data.scene_id == scene_id {
                let of = data.dungeons.iter();
                return of.map(|d| (d.dungeon_id, d.finish_times)).collect();
            }
        }
    };
    assert_eq!(
        listed(&mut c, 1).await,
        [(DRILLS_1, 0), (DRILLS_2, 0)],
        "nothing cleared"
    );
    clear(&mut c, DRILLS_1).await;
    exit(&mut c).await;
    assert_eq!(
        listed(&mut c, 1).await,
        [(DRILLS_1, 1), (DRILLS_2, 0)],
        "stage 1 cleared"
    );
    assert_eq!(enter(&mut c, DRILLS_2).await, Status::Ok as i32);
    exit(&mut c).await;
    assert_eq!(listed(&mut c, 2).await, [(220_201, 1)], "the other field's");
}

#[tokio::test]
async fn a_cleared_stage_offers_its_final_box_and_other_dungeons_none() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    clear(&mut c, DRILLS_1).await;
    let notice = next_named(&mut c, "DungeonOpenFinalBoxNotice")
        .await
        .msg::<pb::DungeonOpenFinalBoxNotice>();
    assert_eq!(
        (notice.status, notice.dungeon_id),
        (Status::Ok as i32, DRILLS_1)
    );
    exit(&mut c).await;
    clear(&mut c, ABERRANT).await;
    assert!(
        try_named(&mut c, "DungeonOpenFinalBoxNotice", 300)
            .await
            .is_none()
    );
    let chest_0 = open_box(&mut c).await;
    assert_eq!(
        chest_0.status,
        Status::Ok as i32,
        "an Aberrant Field's own chest 0"
    );
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "no Stamina paid: no final box"
    );
}

#[tokio::test]
async fn the_final_box_is_paid_once_and_shows_the_stages_pool() {
    let (srv, players) =
        server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, COST + 10)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        open_box(&mut c).await.status,
        Status::PlayerNotInDungeon as i32
    );
    assert_eq!(enter(&mut c, DRILLS_1).await, Status::Ok as i32);
    assert_eq!(
        open_box(&mut c).await.status,
        Status::DungeonCantReward as i32,
        "not cleared yet"
    );
    c.send(&pb::DungeonFinishReq::default()).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;

    let first = open_box(&mut c).await;
    assert_eq!(first.status, Status::Ok as i32);
    assert_eq!(
        ids(&first.items),
        (vec![PLAYER_EXP, EXP_BOOK], true),
        "shown, not yet in the bag"
    );
    assert!((8..=9).contains(&num(&first.items, EXP_BOOK)));
    assert_eq!(num(&first.items, PLAYER_EXP), 300);
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(held_in(&pack, STAMINA), 10, "the cost paid");
    let again = open_box(&mut c).await;
    assert_eq!(
        again.items, first.items,
        "opening again shows the same, unpaid"
    );
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "nothing more spent"
    );
    exit(&mut c).await;

    // Too little Stamina: refused, nothing taken, the box still waits.
    clear(&mut c, DRILLS_1).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    for _ in 0..2 {
        assert_eq!(open_box(&mut c).await.status, Status::ItemNotEnough as i32);
    }
    assert_eq!(
        pick_up(&mut c, -1).await.status,
        Status::TreasureBoxNotExist as i32,
        "nothing opened"
    );
    exit(&mut c).await;
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "an unpaid box gives nothing"
    );
}

#[tokio::test]
async fn the_final_box_is_picked_up_into_the_bag_one_item_or_all() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 100)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    clear(&mut c, DRILLS_1).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    let shown = open_box(&mut c).await.items;
    assert_eq!(
        pick_up(&mut c, 2).await.status,
        Status::TreasureBoxNotExist as i32,
        "two items shown"
    );
    let one = pick_up(&mut c, 0).await;
    assert_eq!(one.status, Status::Ok as i32);
    assert_eq!(one.items.len(), 1);
    assert_eq!(
        one.items[0].main_item.as_ref().unwrap().item_id,
        shown[0].main_item.as_ref().unwrap().item_id
    );
    let rest = pick_up(&mut c, -1).await;
    assert_eq!((rest.status, rest.items.len()), (Status::Ok as i32, 1));
    assert!(!ids(&rest.items).1, "in the bag now");
    assert_eq!(
        pick_up(&mut c, -1).await.status,
        Status::TreasureBoxNotExist as i32,
        "emptied"
    );
    assert_eq!(
        open_box(&mut c).await.status,
        Status::DungeonCantReward as i32,
        "taken: no box waits"
    );
    drop(c);
    let (_, frames) = login(srv.gate, p, token).await;
    assert_eq!(
        held(&frames, EXP_BOOK),
        num(&shown, EXP_BOOK),
        "the books shown, now held"
    );
}

#[tokio::test]
async fn leaving_hands_over_a_paid_box_and_closes_an_unpaid_one() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 100)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    clear(&mut c, DRILLS_1).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    let shown = open_box(&mut c).await.items;
    let books = num(&shown, EXP_BOOK);
    next_named(&mut c, "PackNotice").await; // The cost
    exit(&mut c).await;
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(
        held_in(&pack, EXP_BOOK),
        books,
        "the paid box's items in the bag"
    );

    // An unpaid box: gone once left, and a new run offers none until cleared.
    clear(&mut c, DRILLS_1).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    exit(&mut c).await;
    assert_eq!(enter(&mut c, DRILLS_1).await, Status::Ok as i32);
    assert_eq!(
        open_box(&mut c).await.status,
        Status::DungeonCantReward as i32
    );
}

#[tokio::test]
async fn a_sweep_pays_a_cleared_stage_without_the_run() {
    let (srv, players) = server_with(&["a"], |db, p| {
        give(db, p[0].player_id, STAMINA, 2 * COST + 10)
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        sweep(&mut c, 12_345_678).await.status,
        Status::CfgNotFound as i32
    );
    assert_eq!(
        sweep(&mut c, ABERRANT).await.status,
        Status::Fail as i32,
        "not a resource stage"
    );
    assert_eq!(
        sweep(&mut c, STARCOIN_1).await.status,
        Status::Fail as i32,
        "never cleared"
    );
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "refusals spend nothing"
    );

    let first = clear(&mut c, STARCOIN_1).await;
    assert_eq!(first.dungeon_data.unwrap().finish_times, 1);
    exit(&mut c).await; // Its box left unopened: unpaid
    let swept = sweep(&mut c, STARCOIN_1).await;
    assert_eq!(swept.status, Status::Ok as i32);
    assert_eq!(
        ids(&swept.rewards),
        (vec![PLAYER_EXP, GOLD], false),
        "straight into the bag"
    );
    assert_eq!(num(&swept.rewards, GOLD), 7200);
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(held_in(&pack, STAMINA), COST + 10);
    assert_eq!(
        sweep(&mut c, STARCOIN_1).await.status,
        Status::Ok as i32,
        "again while Stamina lasts"
    );
    assert_eq!(
        sweep(&mut c, STARCOIN_1).await.status,
        Status::ItemNotEnough as i32,
        "10 left"
    );

    let next = clear(&mut c, STARCOIN_1).await;
    assert_eq!(
        next.dungeon_data.unwrap().finish_times,
        2,
        "sweeps are not finishes"
    );
}

#[test]
fn every_open_resource_stage_has_a_box_that_pays() {
    let data = game_data();
    let stages: Vec<_> = data.dungeons.values().filter(|d| d.is_resource()).collect();
    assert_eq!(stages.len(), 142);
    let open: Vec<_> = stages.iter().filter(|d| d.open).collect();
    assert_eq!(open.len(), 90);
    for d in open {
        let pool = d
            .final_box
            .unwrap_or_else(|| panic!("stage {} has no box", d.id));
        assert!(d.sweepable, "{}", d.id);
        assert!(
            matches!(d.cost, Some((STAMINA, 20 | 30))),
            "{} {:?}",
            d.id,
            d.cost
        );
        for level in [1, 30, 60] {
            let gains = data.items.roll_reward(pool, level, 0, &|_| true);
            assert!(
                !gains.is_empty(),
                "stage {} pool {pool} at level {level}",
                d.id
            );
            let draws = data.items.pool_groups(pool, 0).len();
            assert!(
                gains.len() <= draws,
                "stage {}: {} items from {draws} groups",
                d.id,
                gains.len()
            );
            assert!(
                bugfield::game::inventory::can_grant(data, &gains).is_ok(),
                "{} {gains:?}",
                d.id
            );
        }
    }
    assert_eq!(
        data.dungeons[&120107].final_box,
        Some(4_010_007),
        "stage 120107's final box"
    );
    assert!(!data.dungeons[&DRILLS_8].open);
    assert_eq!(data.dungeons[&DRILLS_2].previous, Some(DRILLS_1));
}

/// In every series (stage ids SSSSNN) stage 1 opens alone and stage n once stage n-1 is
/// cleared, at a level never below the stage before's.
#[test]
fn every_resource_series_opens_stage_by_stage() {
    let data = game_data();
    let mut series = std::collections::BTreeSet::new();
    for d in data.dungeons.values().filter(|d| d.is_resource()) {
        series.insert(d.id / 100);
        match d.id % 100 {
            1 => assert_eq!(d.previous, None, "{}", d.id),
            _ => {
                assert_eq!(d.previous, Some(d.id - 1), "{}", d.id);
                let before = &data.dungeons[&(d.id - 1)];
                assert!(
                    before.need_level <= d.need_level,
                    "{}: level {} after {}",
                    d.id,
                    d.need_level,
                    before.need_level
                );
            }
        }
    }
    assert_eq!(series.len(), 17);
}

/// The beginner event's "clear a resource dungeon" condition (EAchieveCondition 117, once).
const CLEAR_A_RESOURCE_STAGE: u32 = 80_100_309;

/// Whether frames hold a QuestNotice with this condition completed.
fn completed(frames: &[Frame], condition: u32) -> bool {
    frames.iter().filter(|f| f.name == "QuestNotice").any(|f| {
        let n = f.msg::<pb::QuestNotice>();
        n.quests
            .iter()
            .flat_map(|q| &q.conditions)
            .any(|c| c.condition_id == condition && c.status == pb::QuestStatus::Completed as i32)
    })
}

#[tokio::test]
async fn a_sweep_counts_as_a_cleared_resource_stage_for_quests() {
    use prost::Message;
    let (srv, players) = server_with(&["a"], |db, p| {
        let pid = p[0].player_id;
        give(db, pid, STAMINA, 100);
        no_event_quests(db, pid); // The beginner event's quests start unclaimed
        let cleared = pb::DungeonData {
            dungeon_id: STARCOIN_1,
            enter_times: 1,
            exit_times: 1,
            finish_times: 1,
            ..Default::default()
        };
        db.put_dungeon(pid, STARCOIN_1, &cleared.encode_to_vec())
            .unwrap();
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    c.send(&pb::DungeonSweepReq {
        dungeon_id: STARCOIN_1,
    })
    .await;
    let mut frames = vec![reply_named(&mut c, "DungeonSweepRsp").await];
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        frames.push(f);
    }
    assert_eq!(
        frames[0].msg::<pb::DungeonSweepRsp>().status,
        Status::Ok as i32
    );
    assert!(
        completed(&frames, CLEAR_A_RESOURCE_STAGE),
        "{:?}",
        frames.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn entering_a_stage_lists_its_final_box_as_chest_0() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let entered = |dungeon_id| pb::DungeonEnterReq {
        dungeon_id,
        char1: CHAR,
        ..Default::default()
    };
    c.send(&entered(DRILLS_1)).await;
    let rsp = reply_named(&mut c, "DungeonEnterRsp")
        .await
        .msg::<pb::DungeonEnterRsp>();
    let listed: Vec<_> = (rsp.treasure_boxes.iter())
        .map(|b| (b.index, b.box_id, b.r#type, b.state))
        .collect();
    let normal = pb::ETreasureBoxType::Normal as i32;
    assert_eq!(
        listed,
        [(0, 3_120_101, normal, 0)],
        "one closed box of the stage's own pool"
    );
    exit(&mut c).await;
    c.send(&entered(ABERRANT)).await;
    let rsp = reply_named(&mut c, "DungeonEnterRsp")
        .await
        .msg::<pb::DungeonEnterRsp>();
    let own: Vec<u32> = rsp.treasure_boxes.iter().map(|b| b.box_id).collect();
    assert_eq!(
        own,
        game_data().dungeons[&ABERRANT].chests,
        "an Aberrant Field lists its own chests, no final box"
    );
}

// The start screen's ×2 / ×3 (GenericGameAReq DUNGEON_MULTI).

const DUNGEON_MULTI: u32 = 2;
/// An event dungeon paid in an event item (6008), not Stamina.
const EVENT_STAGE: u32 = 9600102;

/// Asks for a stage's next run to count several times; the reply's status.
async fn times(c: &mut Client, params: &[i64]) -> i32 {
    c.send(&pb::GenericGameAReq {
        generic_msg_id: DUNGEON_MULTI,
        params: params
            .iter()
            .map(|&int_value| pb::CommonParam {
                int_value,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    })
    .await;
    reply_named(c, "GenericGameARsp")
        .await
        .msg::<pb::GenericGameARsp>()
        .status
}

/// Clears a stage and opens its final box; the box's reply and the Stamina left after paying.
async fn clear_and_open(c: &mut Client, dungeon_id: u32) -> (pb::TreasureBoxOpenRsp, i64) {
    clear(c, dungeon_id).await;
    next_named(c, "DungeonOpenFinalBoxNotice").await;
    let opened = open_box(c).await;
    assert_eq!(opened.status, Status::Ok as i32, "box of {dungeon_id}");
    let pack = next_named(c, "PackNotice").await.msg::<pb::PackNotice>();
    (opened, held_in(&pack, STAMINA))
}

/// How many entries of an item a reply lists.
fn entries(items: &[pb::ItemDetail], item: u32) -> usize {
    items
        .iter()
        .filter(|d| d.main_item.as_ref().is_some_and(|m| m.item_id == item))
        .count()
}

#[tokio::test]
async fn times_are_refused_unless_a_stamina_stage_may_be_played_that_often() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 100)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let d1 = i64::from(DRILLS_1);
    for (params, status, why) in [
        (vec![], Status::BadReq, "no params"),
        (vec![d1], Status::BadReq, "no times"),
        (vec![d1, 2, 1], Status::BadReq, "a third param"),
        (vec![d1, 0], Status::BadReq, "times 0"),
        (vec![d1, 4], Status::BadReq, "times past the screen's 3"),
        (vec![d1, -1], Status::BadReq, "negative times"),
        (vec![-5, 2], Status::CfgNotFound, "a negative stage"),
        (vec![999_999, 2], Status::CfgNotFound, "no such stage"),
        (
            vec![i64::from(EVENT_STAGE), 2],
            Status::BadReq,
            "paid in an event item",
        ),
        (
            vec![i64::from(ABERRANT), 2],
            Status::BadReq,
            "not a resource stage",
        ),
        (
            vec![i64::from(DRILLS_8), 2],
            Status::DungeonUnlock,
            "not open",
        ),
        (
            vec![i64::from(DRILLS_2), 2],
            Status::DungeonUnlock,
            "stage 1 not cleared",
        ),
    ] {
        assert_eq!(times(&mut c, &params).await, status as i32, "{why}");
    }
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "asking spends nothing"
    );
    // Refused asks leave the next run as it is: once.
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(left, 100 - COST);
}

#[tokio::test]
async fn times_need_stamina_for_all_of_them_exactly_at_the_cost_is_enough() {
    let (srv, players) = server_with(&["full", "short"], |db, p| {
        give(db, p[0].player_id, STAMINA, 3 * COST);
        give(db, p[1].player_id, STAMINA, 3 * COST - 1);
    })
    .await;
    let d1 = i64::from(DRILLS_1);
    let (mut full, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(times(&mut full, &[d1, 3]).await, Status::Ok as i32);
    let (mut short, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        times(&mut short, &[d1, 3]).await,
        Status::ItemNotEnough as i32,
        "one short of 3 x the cost"
    );
    assert_eq!(
        times(&mut short, &[d1, 2]).await,
        Status::Ok as i32,
        "2 x fits"
    );
    assert_eq!(
        times(&mut short, &[d1, 1]).await,
        Status::Ok as i32,
        "1 x fits"
    );
}

#[tokio::test]
async fn a_run_counting_three_times_rolls_three_times_for_three_times_the_cost() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 200)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        times(&mut c, &[i64::from(DRILLS_1), 3]).await,
        Status::Ok as i32
    );
    let (opened, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(left, 200 - 3 * COST, "3 x the cost, in one spend");
    assert_eq!(ids(&opened.items), (vec![PLAYER_EXP, EXP_BOOK], true));
    assert_eq!(num(&opened.items, PLAYER_EXP), 3 * 300, "3 rolls of 300");
    let books = num(&opened.items, EXP_BOOK);
    assert!((24..=27).contains(&books), "3 rolls of 8-9: {books}");
    assert_eq!(
        entries(&opened.items, EXP_BOOK),
        1,
        "the same item added together"
    );
    assert_eq!(entries(&opened.items, PLAYER_EXP), 1);
    // Opened again: the same, nothing more paid; picked up whole.
    assert_eq!(open_box(&mut c).await.items, opened.items);
    assert!(try_named(&mut c, "PackNotice", 300).await.is_none());
    assert_eq!(pick_up(&mut c, -1).await.status, Status::Ok as i32);
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(held_in(&pack, EXP_BOOK), books);
    exit(&mut c).await;

    // Twice: 2 rolls for 2 x the cost.
    assert_eq!(
        times(&mut c, &[i64::from(DRILLS_1), 2]).await,
        Status::Ok as i32
    );
    let (opened, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(left, 200 - 5 * COST);
    assert_eq!(num(&opened.items, PLAYER_EXP), 2 * 300);
    assert!((16..=18).contains(&num(&opened.items, EXP_BOOK)));
}

#[tokio::test]
async fn times_count_for_the_next_entry_of_that_stage_only() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 500)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let d1 = i64::from(DRILLS_1);
    let mut stamina = 500;
    // Asked, then the stage played twice: the first run counts 3 times, the second once.
    assert_eq!(times(&mut c, &[d1, 3]).await, Status::Ok as i32);
    for expect in [3, 1] {
        let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
        assert_eq!(stamina - left, expect * COST, "run counting {expect}");
        stamina = left;
        exit(&mut c).await;
    }
    // The last ask counts: 3 then 2.
    assert_eq!(times(&mut c, &[d1, 3]).await, Status::Ok as i32);
    assert_eq!(times(&mut c, &[d1, 2]).await, Status::Ok as i32);
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(stamina - left, 2 * COST);
    stamina = left;
    exit(&mut c).await;
    // 1 asked: once.
    assert_eq!(times(&mut c, &[d1, 1]).await, Status::Ok as i32);
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(stamina - left, COST);
    stamina = left;
    exit(&mut c).await;
    // Asked for one stage, another entered: it counts once there, and the ask is gone.
    assert_eq!(times(&mut c, &[d1, 3]).await, Status::Ok as i32);
    clear(&mut c, DRILLS_2).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    open_box(&mut c).await;
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(stamina - held_in(&pack, STAMINA), COST, "stage 2 once");
    stamina = held_in(&pack, STAMINA);
    exit(&mut c).await;
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(
        stamina - left,
        COST,
        "the ask for stage 1 went with stage 2's entry"
    );
    exit(&mut c).await;
    // An Aberrant Field entered after an ask also takes it away.
    assert_eq!(times(&mut c, &[d1, 3]).await, Status::Ok as i32);
    stamina = left;
    assert_eq!(enter(&mut c, ABERRANT).await, Status::Ok as i32);
    exit(&mut c).await;
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(stamina - left, COST);
}

#[tokio::test]
async fn a_sweep_counts_once_and_leaves_the_ask_for_the_next_entry() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 500)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let (_, mut stamina) = clear_and_open(&mut c, DRILLS_1).await;
    exit(&mut c).await;
    assert_eq!(
        times(&mut c, &[i64::from(DRILLS_1), 3]).await,
        Status::Ok as i32
    );
    let swept = sweep(&mut c, DRILLS_1).await;
    assert_eq!(swept.status, Status::Ok as i32);
    assert_eq!(num(&swept.rewards, PLAYER_EXP), 300, "one roll");
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    assert_eq!(stamina - held_in(&pack, STAMINA), COST, "one cost");
    stamina = held_in(&pack, STAMINA);
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(
        stamina - left,
        3 * COST,
        "the next entry still counts 3 times"
    );
}

#[tokio::test]
async fn stamina_spent_after_asking_makes_the_box_wait_unpaid() {
    let (srv, players) =
        server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 4 * COST)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let (_, _) = clear_and_open(&mut c, DRILLS_1).await; // 3 x the cost left
    exit(&mut c).await;
    assert_eq!(
        times(&mut c, &[i64::from(DRILLS_1), 3]).await,
        Status::Ok as i32
    );
    assert_eq!(sweep(&mut c, DRILLS_1).await.status, Status::Ok as i32); // 2 x left
    next_named(&mut c, "PackNotice").await;
    clear(&mut c, DRILLS_1).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    for _ in 0..2 {
        assert_eq!(open_box(&mut c).await.status, Status::ItemNotEnough as i32);
    }
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "nothing taken"
    );
}

#[tokio::test]
async fn times_asked_are_forgotten_with_the_session() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 200)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        times(&mut c, &[i64::from(DRILLS_1), 3]).await,
        Status::Ok as i32
    );
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    let (_, left) = clear_and_open(&mut c, DRILLS_1).await;
    assert_eq!(left, 200 - COST, "a new session's run counts once");
}

/// "Challenge Again": the new run's box waits for its own win and costs its own Stamina; what
/// the paid box of the run before still showed goes into the bag, an unpaid one is gone.
#[tokio::test]
async fn a_stage_challenged_again_is_a_run_of_its_own() {
    let (srv, players) = server_with(&["a"], |db, p| give(db, p[0].player_id, STAMINA, 500)).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let not_won = Status::DungeonCantReward as i32;
    let again = pb::DungeonRepeatEnterReq {
        char1: CHAR,
        ..Default::default()
    };
    // Paid and left in the box.
    clear(&mut c, DRILLS_1).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    let books = num(&open_box(&mut c).await.items, EXP_BOOK);
    assert!(books > 0);
    next_named(&mut c, "PackNotice").await; // The cost
    c.send(&again).await;
    let mut boxes = vec![];
    let mut bag = None;
    while boxes.is_empty() || bag.is_none() {
        let f = c.recv_one().await;
        match f.name {
            "DungeonRepeatEnterRsp" => {
                let r: pb::DungeonRepeatEnterRsp = f.msg();
                assert_eq!(r.status, Status::Ok as i32);
                boxes = r.treasure_boxes;
            }
            "PackNotice" => bag = Some(f.msg::<pb::PackNotice>()),
            _ => {}
        }
    }
    assert_eq!(held_in(&bag.unwrap(), EXP_BOOK), books, "handed over");
    let open = pb::TreasureBoxState::Open as i32;
    assert!(boxes.iter().all(|b| b.state != open), "{boxes:?}");
    assert_eq!(open_box(&mut c).await.status, not_won);
    // Won, not paid, and challenged again: that box is gone. Asked for twice the rewards, the
    // run started from within counts twice.
    c.send(&pb::DungeonFinishReq::default()).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    let asked = times(&mut c, &[i64::from(DRILLS_1), 2]).await;
    assert_eq!(asked, Status::Ok as i32);
    c.send(&again).await;
    let r: pb::DungeonRepeatEnterRsp = reply_named(&mut c, "DungeonRepeatEnterRsp").await.msg();
    assert_eq!(r.dungeon_data.unwrap().enter_times, 3);
    assert_eq!(open_box(&mut c).await.status, not_won);
    c.send(&pb::DungeonFinishReq::default()).await;
    next_named(&mut c, "DungeonOpenFinalBoxNotice").await;
    assert_eq!(open_box(&mut c).await.status, Status::Ok as i32);
    let pack: pb::PackNotice = next_named(&mut c, "PackNotice").await.msg();
    assert_eq!(held_in(&pack, STAMINA), 500 - COST - 2 * COST);
}
