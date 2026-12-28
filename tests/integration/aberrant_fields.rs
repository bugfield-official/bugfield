//! Aberrant Fields: the chests their levels place (listed on entry, opened by index, opened for
//! good), the boss chest after the boss on every visit, the hidden chest's own item, Yellow Stars,
//! and DungeonView.

use bugfield::proto::{Status, pb};

use crate::common::{
    CHAR, Client, enter_field, game_data, held_in, login, next_named, reply_named, server,
    try_named, until_quiet,
};

/// Bridges Under Verdant Shade: chests 0-3 in the open, 4 the boss's, 5 sealed, 6 hidden; four
/// Yellow Stars.
pub(crate) const FIELD: u32 = 11_101;
pub(crate) const BOSS: u32 = 4;
pub(crate) const SEALED: u32 = 5;
pub(crate) const HIDDEN: u32 = 6;
pub(crate) const STARS: u32 = 4;
/// The hidden chest's item (pool 3000001) and the boss chest's Regular ticket.
const BIG_BAGUETTE: u32 = 1_101_305;
const RECRUIT_TICKET: u32 = 104;
/// An EXP book, in what the boss chest pays from the second time on.
const EXP_BOOK: u32 = 191;
/// A field whose level lists no chests (its config names no chest prefab).
const UNREAD_FIELD: u32 = 11_108;

pub(crate) async fn enter(c: &mut Client, dungeon_id: u32) -> pb::DungeonEnterRsp {
    c.send(&pb::DungeonEnterReq {
        dungeon_id,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    reply_named(c, "DungeonEnterRsp").await.msg()
}

pub(crate) async fn finish(c: &mut Client) {
    c.send(&pb::DungeonFinishReq::default()).await;
    reply_named(c, "DungeonFinishRsp").await;
}

pub(crate) async fn exit(c: &mut Client) {
    c.send(&pb::DungeonExitReq::default()).await;
    reply_named(c, "DungeonExitRsp").await;
}

pub(crate) async fn open(c: &mut Client, index: u32) -> pb::TreasureBoxOpenRsp {
    c.send(&pb::TreasureBoxOpenReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        treasure_box_index: index,
        ..Default::default()
    })
    .await;
    reply_named(c, "TreasureBoxOpenRsp").await.msg()
}

async fn pick_up(c: &mut Client, index: u32, pick_index: i32) -> pb::TreasureBoxPickupRsp {
    c.send(&pb::TreasureBoxPickupReq {
        loc_type: pb::TreasureBoxLocType::Dungeon as i32,
        box_index: index,
        pick_index,
        ..Default::default()
    })
    .await;
    reply_named(c, "TreasureBoxPickupRsp").await.msg()
}

pub(crate) async fn collect(c: &mut Client, coin_index: u32) -> pb::CollectCoinRsp {
    c.send(&pb::CollectCoinReq { coin_index }).await;
    reply_named(c, "CollectCoinRsp").await.msg()
}

pub(crate) async fn view(c: &mut Client, dungeon_id: u32) -> pb::DungeonViewRsp {
    c.send(&pb::DungeonViewReq { dungeon_id }).await;
    reply_named(c, "DungeonViewRsp").await.msg()
}

fn ids(items: &[pb::ItemDetail]) -> Vec<u32> {
    let mut ids: Vec<u32> = items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect();
    ids.sort_unstable();
    ids
}

fn waiting(items: &[pb::ItemDetail]) -> bool {
    items
        .iter()
        .all(|d| d.pack_type == pb::item_detail::PackType::TempStorageArea as i32)
}

/// (index, chest id, open) of each chest an entry lists.
fn listed(rsp: &pb::DungeonEnterRsp) -> Vec<(u32, u32, bool)> {
    let open = pb::TreasureBoxState::Open as i32;
    rsp.treasure_boxes
        .iter()
        .map(|b| (b.index, b.box_id, b.state == open))
        .collect()
}

#[tokio::test]
async fn entering_lists_the_fields_chests_and_an_opened_one_stays_open() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let first = enter(&mut c, FIELD).await;
    assert_eq!(first.status, Status::Ok as i32);
    let chests = &game_data().dungeons[&FIELD].chests;
    let want: Vec<_> = (0..).zip(chests).map(|(i, &b)| (i, b, false)).collect();
    assert_eq!(listed(&first), want);
    assert_eq!(chests[BOSS as usize], 21_110_101);
    open(&mut c, 0).await;
    exit(&mut c).await;
    let again = enter(&mut c, FIELD).await;
    assert!(listed(&again)[0].2, "opened for good");
    assert!(listed(&again)[1..].iter().all(|l| !l.2));
    exit(&mut c).await;
    let unread = enter(&mut c, UNREAD_FIELD).await;
    assert_eq!(unread.status, Status::Ok as i32);
    assert!(
        unread.treasure_boxes.is_empty(),
        "a level not read lists none"
    );
}

#[tokio::test]
async fn a_chest_shows_its_pool_and_is_picked_up_into_the_bag() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        open(&mut c, 0).await.status,
        Status::PlayerNotInDungeon as i32
    );
    enter(&mut c, FIELD).await;
    assert_eq!(
        open(&mut c, 7).await.status,
        Status::TreasureBoxNotExist as i32,
        "7 chests"
    );
    assert_eq!(
        pick_up(&mut c, 0, -1).await.status,
        Status::TreasureBoxNotExist as i32,
        "not opened"
    );
    let shown = open(&mut c, 0).await;
    assert_eq!(shown.status, Status::Ok as i32);
    assert!(
        !shown.items.is_empty() && waiting(&shown.items),
        "shown, not yet in the bag"
    );
    let pool = game_data().items.reward_item_ids(3_010_151);
    assert!(
        ids(&shown.items).iter().all(|i| pool.contains(i)),
        "pool 3010151: {:?}",
        ids(&shown.items)
    );
    assert_eq!(
        open(&mut c, 0).await.items,
        shown.items,
        "the same until picked up"
    );
    let taken = pick_up(&mut c, 0, -1).await;
    assert_eq!(
        (taken.status, ids(&taken.items)),
        (Status::Ok as i32, ids(&shown.items))
    );
    assert!(!waiting(&taken.items), "in the bag");
    assert_eq!(
        pick_up(&mut c, 0, -1).await.status,
        Status::TreasureBoxNotExist as i32,
        "emptied"
    );
    assert_eq!(
        open(&mut c, 0).await.status,
        Status::TreasureBoxNotExist as i32,
        "opened before"
    );
}

#[tokio::test]
async fn the_boss_chest_waits_for_the_boss_and_pays_a_regular_ticket() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    assert_eq!(
        open(&mut c, BOSS).await.status,
        Status::DungeonCantReward as i32,
        "boss not beaten"
    );
    finish(&mut c).await;
    let boss = open(&mut c, BOSS).await;
    assert_eq!(boss.status, Status::Ok as i32);
    assert!(
        ids(&boss.items).contains(&RECRUIT_TICKET),
        "{:?}",
        ids(&boss.items)
    );
}

/// The boss chest is back on every visit: closed on entry, opened again once the boss is beaten
/// again, once a run, also after a new login. From the second time on it pays its other pool
/// (3010171: gold and EXP books, no ticket). The other chests stay open.
#[tokio::test]
async fn the_boss_chest_is_back_on_every_visit() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let (not_beaten, gone) = (
        Status::DungeonCantReward as i32,
        Status::TreasureBoxNotExist as i32,
    );
    enter(&mut c, FIELD).await;
    open(&mut c, 0).await;
    for visit in 1..=3 {
        assert_eq!(open(&mut c, BOSS).await.status, not_beaten, "visit {visit}");
        finish(&mut c).await;
        let boss = open(&mut c, BOSS).await;
        assert_eq!(boss.status, Status::Ok as i32, "visit {visit}");
        let paid = ids(&boss.items);
        assert_eq!(paid.contains(&RECRUIT_TICKET), visit == 1, "{paid:?}");
        assert_eq!(paid.contains(&EXP_BOOK), visit > 1, "{paid:?}");
        let shown = open(&mut c, BOSS).await;
        assert_eq!(ids(&shown.items), paid, "still shown");
        assert_eq!(pick_up(&mut c, BOSS, -1).await.status, Status::Ok as i32);
        assert_eq!(open(&mut c, BOSS).await.status, gone, "once a run");
        exit(&mut c).await;
        if visit == 2 {
            c = login(srv.gate, p, token).await.0;
        }
        let again = listed(&enter(&mut c, FIELD).await);
        let open_ones: Vec<u32> = (again.iter().filter(|l| l.2)).map(|l| l.0).collect();
        assert_eq!(open_ones, [0], "visit {visit}");
        assert_eq!(open(&mut c, 0).await.status, gone, "opened for good");
    }
}

#[tokio::test]
async fn the_hidden_chest_pays_its_fields_own_item_and_marks_the_field() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert!(
        !view(&mut c, FIELD)
            .await
            .dungeon_data
            .unwrap()
            .is_open_secret_box
    );
    enter(&mut c, FIELD).await;
    let hidden = open(&mut c, HIDDEN).await;
    assert_eq!(
        (hidden.status, ids(&hidden.items)),
        (Status::Ok as i32, vec![BIG_BAGUETTE])
    );
    let weapon = hidden.items[0].main_item.as_ref().unwrap();
    assert!(
        matches!(weapon.item, Some(pb::item_info::Item::Weapon(_))),
        "shown whole: {weapon:?}"
    );
    assert!(
        view(&mut c, FIELD)
            .await
            .dungeon_data
            .unwrap()
            .is_open_secret_box
    );
    let sealed = open(&mut c, SEALED).await;
    let weapons = game_data().items.reward_item_ids(3_010_161);
    assert!(
        ids(&sealed.items).iter().all(|i| weapons.contains(i)),
        "pool 3010161"
    );
}

#[tokio::test]
async fn leaving_hands_over_what_opened_chests_still_show() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    let shown = open(&mut c, HIDDEN).await;
    assert!(
        try_named(&mut c, "PackNotice", 300).await.is_none(),
        "shown only"
    );
    exit(&mut c).await;
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    let listed: Vec<u32> = pack
        .items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect();
    assert_eq!(listed, ids(&shown.items), "the baguette, in the bag");
    assert_eq!(held_in(&pack, BIG_BAGUETTE), 1);
}

#[tokio::test]
async fn yellow_stars_are_collected_once_each() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        collect(&mut c, 0).await.status,
        Status::PlayerNotInDungeon as i32
    );
    enter(&mut c, FIELD).await;
    let star = collect(&mut c, 2).await;
    assert_eq!((star.status, star.coin_index), (Status::Ok as i32, 2));
    assert_eq!(
        collect(&mut c, 2).await.status,
        Status::AlreadyCollected as i32
    );
    assert_eq!(
        collect(&mut c, STARS).await.status,
        Status::CfgNotFound as i32,
        "four stars: 0-3"
    );
    assert_eq!(collect(&mut c, 0).await.status, Status::Ok as i32);
    exit(&mut c).await;
    drop(c);
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        view(&mut c, FIELD).await.dungeon_data.unwrap().coins,
        [2, 0],
        "kept"
    );
}

#[tokio::test]
async fn a_dungeon_view_is_the_players_record() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    assert_eq!(
        view(&mut c, 12_345_678).await.status,
        Status::CfgNotFound as i32
    );
    let never = view(&mut c, FIELD).await;
    assert_eq!(never.status, Status::Ok as i32);
    assert_eq!(
        never.dungeon_data,
        Some(pb::DungeonData {
            dungeon_id: FIELD,
            ..Default::default()
        }),
        "its id alone"
    );
    enter(&mut c, FIELD).await;
    finish(&mut c).await;
    exit(&mut c).await;
    let seen = view(&mut c, FIELD).await.dungeon_data.unwrap();
    assert_eq!(
        (seen.enter_times, seen.finish_times, seen.exit_times),
        (1, 1, 1)
    );
}

fn into_exploration_bag(items: &[pb::ItemDetail]) -> bool {
    let currency = pb::EBagItemTag::Currency as i32;
    let temp = pb::item_detail::PackType::TempPack as i32;
    (items.iter())
        .filter(|d| d.main_item.as_ref().is_some_and(|i| i.item_tag != currency))
        .all(|d| d.pack_type == temp)
}

#[tokio::test]
async fn chests_pay_into_the_exploration_bag_and_the_hidden_chest_straight_into_the_bag() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    open(&mut c, 0).await;
    let armor = pick_up(&mut c, 0, -1).await;
    assert_eq!(armor.status, Status::Ok as i32);
    assert!(into_exploration_bag(&armor.items), "{:?}", armor.items);
    finish(&mut c).await;
    open(&mut c, BOSS).await;
    let boss = pick_up(&mut c, BOSS, -1).await;
    assert!(
        into_exploration_bag(&boss.items),
        "the boss chest as any other: {:?}",
        boss.items
    );
    open(&mut c, HIDDEN).await;
    let hidden = pick_up(&mut c, HIDDEN, -1).await;
    let temp = pb::item_detail::PackType::TempPack as i32;
    assert_eq!(ids(&hidden.items), vec![BIG_BAGUETTE]);
    assert!(
        hidden.items.iter().all(|d| d.pack_type != temp),
        "straight into the bag"
    );
}

#[tokio::test]
async fn a_full_exploration_bag_refuses_a_chest_but_not_the_hidden_one() {
    use bugfield::proto::Message;
    use bugfield::store::System;
    let (srv, players) = crate::common::server_with(&["a"], |db, rows| {
        for slot in 0..53u32 {
            let info = pb::ItemInfo {
                item_id: 1_102_202,
                item_tag: pb::EBagItemTag::Weapon as i32,
                temp_pack_index: slot,
                ..Default::default()
            };
            db.put_record(
                rows[0].player_id,
                System::TempPack,
                0,
                slot.into(),
                &info.encode_to_vec(),
            )
            .unwrap();
        }
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    let shown = open(&mut c, 0).await;
    assert_eq!(
        pick_up(&mut c, 0, -1).await.status,
        Status::TempPackIsFull as i32
    );
    assert_eq!(
        open(&mut c, 0).await.items,
        shown.items,
        "still shown, nothing taken"
    );
    open(&mut c, HIDDEN).await;
    assert_eq!(
        pick_up(&mut c, HIDDEN, -1).await.status,
        Status::Ok as i32,
        "no bag room needed"
    );
}

/// The rewards of the mails these frames deliver.
fn mailed(frames: &[crate::common::Frame]) -> Vec<Vec<u32>> {
    (frames.iter())
        .filter(|f| f.name == "ReceiveMailNotice")
        .map(|f| ids(&f.msg::<pb::ReceiveMailNotice>().mail.unwrap().reward))
        .collect()
}

/// Entered from a field: what an opened chest still shows waits until the player is home.
#[tokio::test]
async fn a_chests_leftovers_are_mailed_once_home() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter_field(&mut c).await;
    enter(&mut c, FIELD).await;
    let shown = open(&mut c, 0).await;
    exit(&mut c).await;
    let left = until_quiet(&mut c).await;
    assert!(mailed(&left).is_empty(), "back in the field: no mail yet");
    assert!(
        left.iter().all(|f| f.name != "PackNotice"),
        "nor handed over"
    );
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: bugfield::gamedata::PLAZA,
        ..Default::default()
    })
    .await;
    assert_eq!(
        mailed(&until_quiet(&mut c).await),
        [ids(&shown.items)],
        "the chest's leftovers, home"
    );
}

/// Entered from the plaza: leaving lands at home, so the leftovers come as the player leaves;
/// a chest picked up empty leaves nothing.
#[tokio::test]
async fn leaving_for_the_plaza_mails_the_leftovers_at_once() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    let shown = open(&mut c, 0).await;
    open(&mut c, 1).await;
    assert_eq!(pick_up(&mut c, 1, -1).await.status, Status::Ok as i32);
    c.send(&pb::DungeonExitReq::default()).await;
    let left = until_quiet(&mut c).await;
    assert!(left.iter().any(|f| f.name == "DungeonExitRsp"));
    assert_eq!(mailed(&left), [ids(&shown.items)], "chest 0 only");
}

/// "Challenge Again" in an Aberrant Field: its boss chest is back once the boss is beaten again,
/// an opened chest stays open, and what one still showed is mailed home as on leaving.
#[tokio::test]
async fn a_field_challenged_again_brings_back_its_boss_chest_alone() {
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    enter(&mut c, FIELD).await;
    open(&mut c, 0).await;
    pick_up(&mut c, 0, -1).await;
    finish(&mut c).await;
    assert_eq!(open(&mut c, BOSS).await.status, Status::Ok as i32);
    c.send(&pb::DungeonRepeatEnterReq {
        char1: CHAR,
        ..Default::default()
    })
    .await;
    let r: pb::DungeonRepeatEnterRsp = reply_named(&mut c, "DungeonRepeatEnterRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
    let opened = pb::TreasureBoxState::Open as i32;
    let open_ones: Vec<u32> = (r.treasure_boxes.iter())
        .filter(|b| b.state == opened)
        .map(|b| b.index)
        .collect();
    assert_eq!(open_ones, [0]);
    let not_beaten = Status::DungeonCantReward as i32;
    assert_eq!(open(&mut c, BOSS).await.status, not_beaten);
    finish(&mut c).await;
    assert_eq!(open(&mut c, BOSS).await.status, Status::Ok as i32);
}

/// Hot Pot's fourth field (season world 1002): its nine chests are listed and open, the last one
/// too; the hidden chest pays its field's own item; its five Yellow Stars are collected, no sixth.
#[tokio::test]
async fn a_hot_pot_fields_chests_and_yellow_stars_are_there() {
    use bugfield::gamedata::dungeons::DungeonChest;
    const HOT_POT: u32 = 521_104;
    let data = game_data();
    let chests = &data.dungeons[&HOT_POT].chests;
    assert_eq!((chests.len(), data.dungeons[&HOT_POT].coins), (9, 5));
    let hidden = (0..)
        .zip(chests)
        .find(|(_, b)| data.dungeon_chests.kind(**b) == Some(DungeonChest::Hidden))
        .map(|(i, _)| i)
        .unwrap();
    let (srv, players) = server(&["a"]).await;
    let (p, token) = &players[0];
    let (mut c, _) = login(srv.gate, p, token).await;
    let entered = enter(&mut c, HOT_POT).await;
    assert_eq!(entered.status, Status::Ok as i32);
    let want: Vec<_> = (0..).zip(chests).map(|(i, &b)| (i, b, false)).collect();
    assert_eq!(listed(&entered), want);

    let last = open(&mut c, 8).await;
    assert_eq!(last.status, Status::Ok as i32);
    assert!(!last.items.is_empty(), "chest 8 pays");
    let paid = open(&mut c, hidden).await;
    let own = data.items.reward_item_ids(3_005_104);
    assert_eq!(paid.status, Status::Ok as i32);
    assert!(
        ids(&paid.items).iter().all(|i| own.contains(i)),
        "pool 3005104"
    );
    for star in 0..5 {
        assert_eq!(
            collect(&mut c, star).await.status,
            Status::Ok as i32,
            "star {star}"
        );
    }
    assert_eq!(
        collect(&mut c, 5).await.status,
        Status::CfgNotFound as i32,
        "five stars"
    );
}
