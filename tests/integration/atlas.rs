//! The Astral Atlas on Garden Day's page (1): boxes bought with its star key (301) and the order
//! of refusals, what they give (the Lumber Axe from box 1), the goals' keys and the page's
//! reward.

use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, Frame, enter_field, found_before, game_data, give, held, login, login_pack,
    reply_named, server_with,
};

const PAGE: u32 = 1;
const KEY: u32 = 301;
const ATLAS: u32 = 100_000_008; // "Unlock Star Key": opens the Atlas
const DOUBLE_JUMP: u32 = 101_000_000;
const LUMBER_AXE: u32 = 1_002_001;
const GOAL: u32 = 50_101_010; // Condition 3 (chests opened in Garden Day) x20
const NEXT_GOAL: u32 = 50_101_011;
const OK: i32 = Status::Ok as i32;

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn buy(c: &mut Client, page: u32, box_id: u32) -> pb::AbilityBadgePageBoxActiveRsp {
    ask(c, &pb::AbilityBadgePageBoxActiveReq { page, box_id }).await
}

async fn page_reward(c: &mut Client, page: u32) -> pb::AbilityBadgePageRewardRsp {
    ask(c, &pb::AbilityBadgePageRewardReq { page }).await
}

async fn claim(c: &mut Client, achieve_ids: Vec<u32>) -> pb::AbilityBadgeAchieveRewardRsp {
    ask(c, &pb::AbilityBadgeAchieveRewardReq { achieve_ids }).await
}

fn ids(items: &[pb::ItemDetail]) -> Vec<u32> {
    items
        .iter()
        .filter_map(|d| d.main_item.as_ref().map(|m| m.item_id))
        .collect()
}

fn bag_size(frames: &[Frame]) -> u32 {
    login_pack(frames).temp_pack_max_size
}

fn put(db: &Db, pid: u32, kind: i64, id: u32, msg: &impl Message) {
    db.put_record(
        pid,
        System::AbilityBadges,
        kind,
        id.into(),
        &msg.encode_to_vec(),
    )
    .unwrap();
}

#[tokio::test]
async fn boxes_are_bought_in_order_with_the_fields_keys() {
    let (srv, players) = server_with(&["a", "poor", "no atlas"], |db, rows| {
        give(db, rows[0].player_id, ATLAS, 1);
        give(db, rows[0].player_id, KEY, 10);
        give(db, rows[1].player_id, ATLAS, 1);
        give(db, rows[2].player_id, KEY, 5);
    })
    .await;
    for (i, status, why) in [
        (1, Status::ItemNotEnough, "the Atlas but no key"),
        (2, Status::AbilityBadgeNotUnlock, "keys but no Atlas"),
    ] {
        let (mut o, _) = login(srv.gate, &players[i].0, &players[i].1).await;
        assert_eq!(buy(&mut o, PAGE, 31).await.status, status as i32, "{why}");
    }
    let (row, token) = &players[0];
    let (mut c, frames) = login(srv.gate, row, token).await;
    let (start, keys) = (bag_size(&frames), held(&frames, KEY));

    assert_eq!(
        buy(&mut c, PAGE, 3).await.status,
        Status::CfgNotFound as i32,
        "an empty slot"
    );
    assert_eq!(
        buy(&mut c, PAGE, 2).await.status,
        Status::AbilityBadgeActivePreConditionNotFinish as i32,
        "box 1, its neighbour, is not bought"
    );
    assert_eq!(
        buy(&mut c, PAGE, 1).await.status,
        Status::AbilityBadgeActivePreConditionNotFinish as i32,
        "box 1 asks for Double Jump held"
    );
    let r = buy(&mut c, PAGE, 31).await;
    assert_eq!((r.status, r.page, r.box_id), (OK, PAGE, 31));
    assert_eq!(
        ids(&r.items),
        [DOUBLE_JUMP],
        "Double Jump's box gives its unlock"
    );
    assert_eq!(
        buy(&mut c, PAGE, 31).await.status,
        Status::AbilityBadgeBoxAlreadyActive as i32
    );
    let r = buy(&mut c, PAGE, 1).await;
    assert_eq!((r.status, ids(&r.items)), (OK, vec![LUMBER_AXE]), "box 1");

    // 31 -> 34 (Lucky Chest) -> 38 (Bag Expansion I: one more exploration bag slot).
    let page = &game_data().atlas.pages[&PAGE];
    for b in [34, 38] {
        assert_eq!(buy(&mut c, PAGE, b).await.status, OK, "box {b}");
    }
    let list: pb::AbilityBadgeListRsp = ask(&mut c, &pb::AbilityBadgeListReq { scene_id: 1 }).await;
    assert_eq!(list.ability_badge_pages[0].active_box_ids, [31, 1, 34, 38]);
    assert_eq!(
        page_reward(&mut c, PAGE).await.status,
        Status::AbilityBadgePageBoxActiveLimit as i32,
        "4 of the page's boxes bought"
    );
    assert_eq!(
        page_reward(&mut c, 2).await.status,
        Status::AbilityBadgeNotUnlock as i32,
        "nothing bought there"
    );

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, frames) = login(srv.gate, row, token).await;
    assert_eq!(bag_size(&frames), start + page.boxes[&38].bag_slots);
    let spent: i64 = [31, 1, 34, 38].iter().map(|b| page.boxes[b].cost).sum();
    assert_eq!(held(&frames, KEY), keys - spent, "each box paid its keys");
}

/// What the client hears of Atlas progress after a request: every AchieveNotice's 50… goals until
/// the reply of a list asked for after it (so notices sent after the request's reply count).
async fn heard<Q: MsgId>(c: &mut Client, req: &Q) -> Vec<(u32, u64)> {
    c.send(req).await;
    c.send(&pb::AbilityBadgeListReq { scene_id: 1 }).await;
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        match f.name {
            "AbilityBadgeListRsp" => return got,
            "AchieveNotice" => got.extend(
                (f.msg::<pb::AchieveNotice>().achieves.iter())
                    .map(|a| (a.achieve_id, a.count))
                    .filter(|(id, _)| id / 1_000_000 == 50),
            ),
            _ => {}
        }
    }
}

/// The client asks for the list only at login, so what moves in play is told to it as it moves
/// (AchieveNotice): its Atlas and red dot update from that.
#[tokio::test]
async fn progress_in_play_is_told_as_it_moves() {
    const MONSTERS_50: u32 = 50_101_170;
    const MONSTERS_100: u32 = 50_101_171;
    const MONSTERS_200: u32 = 50_101_172;
    const DOCUMENTS_4: u32 = 50_101_020;
    const DOCUMENTS_7: u32 = 50_101_021;
    const DOCUMENTS_14: u32 = 50_101_022;
    const HOLD_DOUBLE_JUMP: u32 = 50_001_001;
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, ATLAS, 1);
        give(db, rows[0].player_id, KEY, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await; // Garden Day (scene 1)

    let kill = pb::MonsterDeadReq {
        monster_id: 1,
        ..Default::default()
    };
    assert_eq!(
        heard(&mut c, &kill).await,
        [(MONSTERS_50, 1), (MONSTERS_100, 1), (MONSTERS_200, 1)],
        "each tier"
    );
    let document = pb::CollectingReq {
        item_id: 10_100_001,
    };
    assert_eq!(
        heard(&mut c, &document).await,
        [(DOCUMENTS_4, 1), (DOCUMENTS_7, 1), (DOCUMENTS_14, 1)],
        "what the field holds now"
    );
    assert_eq!(
        heard(&mut c, &document).await,
        [],
        "found again: nothing moved"
    );
    let double_jump = pb::AbilityBadgePageBoxActiveReq {
        page: PAGE,
        box_id: 31,
    };
    assert_eq!(
        heard(&mut c, &double_jump).await,
        [(HOLD_DOUBLE_JUMP, 1)],
        "box 1's condition met"
    );
}

/// A condition's count in the list, if listed.
fn listed(list: &pb::AbilityBadgeListRsp, id: u32) -> Option<u64> {
    list.ability_badge_achieves
        .iter()
        .find(|a| a.achieve_id == id)
        .map(|a| a.count)
}

/// The client shows a box's condition met only from the list (MoonStoneData.IsUnlockAchieve):
/// it carries every box condition where it stands, stopped at its target (50001000 player
/// level x5, 50001001 Double Jump held x1).
#[tokio::test]
async fn the_list_says_where_box_conditions_stand() {
    const HOLD_DOUBLE_JUMP: u32 = 50_001_001;
    const PLAYER_LEVEL_5: u32 = 50_001_000;
    let (srv, players) = server_with(&["a"], |db, rows| {
        give(db, rows[0].player_id, ATLAS, 1);
        give(db, rows[0].player_id, KEY, 1);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let req = pb::AbilityBadgeListReq { scene_id: 1 };

    let list: pb::AbilityBadgeListRsp = ask(&mut c, &req).await;
    assert_eq!(
        listed(&list, HOLD_DOUBLE_JUMP),
        None,
        "Double Jump not held"
    );
    let level = u64::from(row.level.min(5));
    assert_eq!(listed(&list, PLAYER_LEVEL_5), (level > 0).then_some(level));

    assert_eq!(buy(&mut c, PAGE, 31).await.status, OK, "Double Jump's box");
    let list: pb::AbilityBadgeListRsp = ask(&mut c, &req).await;
    assert_eq!(
        listed(&list, HOLD_DOUBLE_JUMP),
        Some(1),
        "box 1 (Lumber Axe) shows open"
    );
}

#[tokio::test]
async fn a_finished_goal_gives_one_key_once() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        put(
            db,
            pid,
            1,
            GOAL,
            &pb::Achieve {
                achieve_id: GOAL,
                count: 20,
            },
        );
        put(
            db,
            pid,
            1,
            NEXT_GOAL,
            &pb::Achieve {
                achieve_id: NEXT_GOAL,
                count: 25,
            },
        );
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    let r = claim(&mut c, vec![GOAL, GOAL]).await;
    assert_eq!(
        (r.status, r.achieve_ids.clone()),
        (OK, vec![GOAL]),
        "asked twice, once"
    );
    let keys = r.items[0].main_item.as_ref().unwrap();
    assert_eq!(keys.item_id, KEY);
    assert_eq!(
        claim(&mut c, vec![GOAL]).await.status,
        Status::AbilityBadgeAchieveRewarded as i32
    );
    assert_eq!(
        claim(&mut c, vec![NEXT_GOAL]).await.status,
        Status::AbilityBadgeAchieveNotComplete as i32,
        "25 of 40"
    );
    assert_eq!(
        claim(&mut c, vec![123]).await.status,
        Status::CfgNotFound as i32
    );
    assert_eq!(claim(&mut c, vec![]).await.status, OK, "none asked is OK");
}

#[tokio::test]
async fn a_finished_page_gives_its_reward_once() {
    let page = &game_data().atlas.pages[&PAGE];
    let bought: Vec<u32> = page.boxes.keys().copied().take(page.to_finish).collect();
    let (srv, players) = server_with(&["a"], move |db, rows| {
        let info = pb::AbilityBadgePageInfo {
            page: PAGE,
            is_reward: false,
            active_box_ids: bought.clone(),
        };
        put(db, rows[0].player_id, 0, PAGE, &info);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = page_reward(&mut c, PAGE).await;
    assert_eq!(r.status, OK);
    let want: Vec<u32> = page.reward.iter().map(|g| g.0).collect();
    assert_eq!(ids(&r.items), want, "the page's reward (10 tickets)");
    assert_eq!(
        page_reward(&mut c, PAGE).await.status,
        Status::AbilityBadgePageRewarded as i32
    );
}

/// What is done in a field counts on its goals, each tier stopping at its target (42 chests
/// show 20/20, 40/40, 42/70, 42/100); a finished goal's key can then be claimed.
#[tokio::test]
async fn deeds_in_a_field_count_on_its_goals() {
    const MONSTERS_50: u32 = 50_101_170;
    const MONSTERS_100: u32 = 50_101_171;
    const DOCUMENTS_4: u32 = 50_101_020;
    const CRYSTALS_50: u32 = 50_101_060;
    const SCENIC_3: u32 = 50_101_070;
    const EVENT_QUESTS_5: u32 = 50_101_150;
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await; // Garden Day (scene 1)

    for _ in 0..51 {
        c.send(&pb::MonsterDeadReq {
            monster_id: 1,
            ..Default::default()
        })
        .await;
        reply_named(&mut c, "MonsterDeadRsp").await;
    }
    // A document twice (found once) and a crystal (the tutorial field's, found here).
    for id in [10_100_001, 10_100_001, 10_800_001] {
        let _: pb::CollectingRsp = ask(&mut c, &pb::CollectingReq { item_id: id }).await;
    }
    // A scenic spot opened twice is one discovered; a field battle is no event quest.
    for (battle_id, kind) in [
        (8_001, pb::EMissionType::ScenicSpot),
        (8_001, pb::EMissionType::ScenicSpot),
        (8_002, pb::EMissionType::NormalBattle),
    ] {
        let req = pb::FlagBattleStateUpdateReq {
            battle_id,
            battle_state: pb::BattleState::Finish as i32,
            mission_type: kind as i32,
        };
        let _: pb::FlagBattleStateUpdateRsp = ask(&mut c, &req).await;
    }
    let list: pb::AbilityBadgeListRsp = ask(&mut c, &pb::AbilityBadgeListReq { scene_id: 1 }).await;
    let count = |goal: u32| {
        list.ability_badge_achieves
            .iter()
            .find(|a| a.achieve_id == goal)
            .map_or(0, |a| a.count)
    };
    assert_eq!(
        [
            MONSTERS_50,
            MONSTERS_100,
            DOCUMENTS_4,
            CRYSTALS_50,
            SCENIC_3,
            EVENT_QUESTS_5
        ]
        .map(count),
        [50, 51, 1, 1, 1, 0]
    );

    let r = claim(&mut c, vec![MONSTERS_50]).await;
    assert_eq!((r.status, ids(&r.items)), (OK, vec![KEY]));
    assert_eq!(
        claim(&mut c, vec![MONSTERS_100]).await.status,
        Status::AbilityBadgeAchieveNotComplete as i32
    );
}

/// Collectibles goals show what the field's collection holds, finds from before included (64
/// crystals in Garden Day show 50/50, 64/100, 64/200); a met one gives its key, one not met is
/// refused.
#[tokio::test]
async fn collectibles_goals_show_what_was_found_before() {
    const CRYSTALS: [u32; 3] = [50_101_060, 50_101_061, 50_101_062];
    let (srv, players) = server_with(&["a"], |db, p| {
        found_before(db, p[0].player_id, 1, 8, 10_801_001..10_801_065);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let list: pb::AbilityBadgeListRsp = ask(&mut c, &pb::AbilityBadgeListReq { scene_id: 1 }).await;
    let count = |goal: u32| {
        list.ability_badge_achieves
            .iter()
            .find(|a| a.achieve_id == goal)
            .map_or(0, |a| a.count)
    };
    assert_eq!(CRYSTALS.map(count), [50, 64, 64]);
    assert_eq!(
        list.ability_badge_achieves
            .iter()
            .filter(|a| CRYSTALS.contains(&a.achieve_id))
            .count(),
        3,
        "each goal listed once"
    );

    let r = claim(&mut c, vec![CRYSTALS[0]]).await;
    assert_eq!((r.status, ids(&r.items)), (OK, vec![KEY]));
    assert_eq!(
        claim(&mut c, vec![CRYSTALS[1]]).await.status,
        Status::AbilityBadgeAchieveNotComplete as i32
    );
}

/// The rift coordinates' boxes give the item that opens their field's areas to investigate, also
/// at the next login to a player who bought one that did not; a box of other pages gives none.
#[tokio::test]
async fn rift_boxes_open_their_fields_areas() {
    const BEHAIM: (u32, u32, u32) = (2, 32, 100_001_502);
    const SAKURABA: (u32, u32, u32) = (3, 33, 100_001_503);
    let boxes = |page: u32| &game_data().atlas.pages[&page].boxes;
    for (page, b, item) in [BEHAIM, SAKURABA, (4, 32, 100_001_504)] {
        assert_eq!(boxes(page)[&b].items, [(item, 1)], "page {page}");
    }
    let (srv, players) = server_with(&["had", "bought", "none"], |db, rows| {
        for (row, (page, b, _)) in rows.iter().zip([BEHAIM, SAKURABA, (PAGE, 33, 0)]) {
            let info = pb::AbilityBadgePageInfo {
                page,
                is_reward: false,
                active_box_ids: vec![b],
            };
            put(db, row.player_id, 0, page, &info);
        }
        give(db, rows[0].player_id, BEHAIM.2, 1);
    })
    .await;
    for (player, want) in players.iter().zip([[1, 0], [0, 1], [0, 0]]) {
        for again in [false, true] {
            let (c, frames) = login(srv.gate, &player.0, &player.1).await;
            let have = [BEHAIM.2, SAKURABA.2].map(|item| held(&frames, item));
            assert_eq!(have, want, "{} again: {again}", player.0.name);
            drop(c);
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }
}
