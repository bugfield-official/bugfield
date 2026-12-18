//! Lost items.
//!
//! What the drops left behind hold (a dropped chest, opened or not, or a kill's drop on the
//! ground) comes by mail, one mail each, in the order they dropped (the chests', then the
//! kills'), once the player is back home or after leaving the game. A field's own chests keep
//! what they hold.

use std::collections::HashSet;

use bugfield::config::{BattleSettings, Settings};
use bugfield::gamedata::PLAZA;
use bugfield::gamedata::chests::{DROP_BOX, pools};
use bugfield::proto::Status;
use bugfield::proto::pb::{self, BattleState, MailOperateType, TreasureBoxType};
use bugfield::store::Db;

use crate::chests::{gear, open, pickup};
use crate::common::{
    Client, Frame, enter_field, field_chests, game_data, give, login, next_named, reply_named,
    server_on_settings, settings,
};

const KILL_POINTS: u32 = 116;
/// A normal monster of the Garden.
const MONSTER: u32 = 1009;
/// A field chest of the Garden (scene 1).
const FIELD_CHEST: u32 = 74;
const LEFTOVERS_MAIL: u32 = 2;

/// Every kill drops; every encounter carries a chest.
fn every_drop() -> Settings {
    Settings {
        battle: BattleSettings {
            kill_drop_percent: 100,
            encounter_chest_percent: 100,
            ..settings().battle
        },
        ..settings()
    }
}

/// A server whose player has kill points and the Garden chest FIELD_CHEST, logged in, in the
/// Garden.
async fn in_the_garden() -> (
    crate::common::TestServer,
    Vec<(bugfield::store::PlayerRow, String)>,
    Client,
) {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        every_drop(),
        |db, rows| {
            give(db, rows[0].player_id, KILL_POINTS, 1_000);
            field_chests(db, rows[0].player_id, [FIELD_CHEST]);
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    (srv, players, c)
}

/// A won encounter's dropped chest index.
async fn win(c: &mut Client, encounter_id: u32) -> u32 {
    for state in [BattleState::Start, BattleState::Finish] {
        c.send(&pb::BattleEncounterStateUpdateReq {
            encounter_id,
            battle_state: state as i32,
        })
        .await;
    }
    next_named(c, "BattleEncounterStateUpdateRsp").await;
    let won: pb::BattleEncounterStateUpdateRsp =
        next_named(c, "BattleEncounterStateUpdateRsp").await.msg();
    won.dynamic_treasure_box_base_info.expect("a chest").index
}

/// A kill's drop.
async fn kill(c: &mut Client) -> pb::DropItem {
    c.send(&pb::MonsterDeadReq {
        monster_id: MONSTER,
        ..Default::default()
    })
    .await;
    let rsp: pb::MonsterDeadRsp = next_named(c, "MonsterDeadRsp").await.msg();
    rsp.drop_item.expect("a drop")
}

async fn pick_drop(c: &mut Client, drop_item_index: u32) {
    c.send(&pb::PickupReq {
        drop_item_index,
        pick_index: -1,
    })
    .await;
    let r: pb::PickupRsp = reply_named(c, "PickupRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
}

/// Pick up one item of a dropped chest.
async fn pick_one(c: &mut Client, index: u32, pick_index: i32) {
    c.send(&pb::TreasureBoxPickupReq {
        box_type: TreasureBoxType::Dynamic as i32,
        box_index: index,
        pick_index,
        ..Default::default()
    })
    .await;
    let r: pb::TreasureBoxPickupRsp = next_named(c, "TreasureBoxPickupRsp").await.msg();
    assert_eq!(r.status, Status::Ok as i32);
}

/// The frames that come until the server goes quiet.
async fn until_quiet(c: &mut Client) -> Vec<Frame> {
    let mut got = Vec::new();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        got.push(f);
    }
    got
}

/// Into the plaza; the mails the trip delivered.
async fn go_home(c: &mut Client) -> Vec<pb::MailBriefData> {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: PLAZA,
        ..Default::default()
    })
    .await;
    (until_quiet(c).await.iter())
        .filter(|f| f.name == "ReceiveMailNotice")
        .map(|f| f.msg::<pb::ReceiveMailNotice>().mail.unwrap())
        .collect()
}

fn ids(items: &[pb::ItemDetail]) -> Vec<u32> {
    let mut ids: Vec<u32> = (items.iter())
        .filter_map(|d| d.main_item.as_ref().map(|i| i.item_id))
        .collect();
    ids.sort_unstable();
    ids
}

fn as_rolled(items: &[pb::ItemDetail]) -> Vec<(u32, u32, u32)> {
    items.iter().filter_map(gear).collect()
}

/// Every item the Garden's dropped chests can hold.
fn garden_drop_items() -> HashSet<u32> {
    let items = &game_data().items;
    (pools(items, DROP_BOX, 1).into_iter())
        .flat_map(|p| items.reward_item_ids(p))
        .collect()
}

/// An unopened dropped chest, an opened one and a kill's drop left behind: three mails once home.
///
/// They come in that order (the unopened chest rolled then, the opened one as shown, the drop
/// as dropped), each a Mail row 2 kept 30 days. Gear is claimed as it was shown, and nothing
/// comes the next time.
#[tokio::test]
async fn each_drop_left_behind_comes_in_its_own_mail_once_home() {
    let (_srv, _players, mut c) = in_the_garden().await;
    win(&mut c, 1001).await; // Never opened
    let opened = win(&mut c, 1002).await;
    let shown = open(&mut c, TreasureBoxType::Dynamic, opened).await.items;
    let dropped = kill(&mut c).await;

    let mails = go_home(&mut c).await;
    assert_eq!(mails.len(), 3, "{mails:?}");
    for m in &mails {
        assert_eq!((m.model_id, m.overdue_day), (LEFTOVERS_MAIL, 30));
    }
    let rolled = ids(&mails[0].reward);
    assert!(!rolled.is_empty(), "the unopened chest, rolled");
    let pool = garden_drop_items();
    assert!(
        rolled.iter().all(|i| pool.contains(i)),
        "{rolled:?} from the chest's pool"
    );
    assert_eq!(
        ids(&mails[1].reward),
        ids(&shown),
        "the opened chest as shown"
    );
    assert_eq!(as_rolled(&mails[1].reward), as_rolled(&shown));
    assert_eq!(
        ids(&mails[2].reward),
        ids(&dropped.items),
        "the kill's drop"
    );

    c.send(&pb::OperateMailsReq {
        operate_type: MailOperateType::Claim as i32,
        mail_id: mails[1].mail_id,
    })
    .await;
    let claimed: pb::OperateMailsRsp = next_named(&mut c, "OperateMailsRsp").await.msg();
    assert_eq!(
        as_rolled(&claimed.claim_result),
        as_rolled(&shown),
        "gear claimed as it was shown"
    );

    enter_field(&mut c).await;
    assert!(go_home(&mut c).await.is_empty(), "nothing the second time");
}

/// What was picked up is not mailed: a chest picked up whole or a drop picked up sends nothing;
/// a chest picked up in part mails the rest.
#[tokio::test]
async fn only_what_was_not_picked_up_is_mailed() {
    let (_srv, _players, mut c) = in_the_garden().await;
    let whole = win(&mut c, 1001).await;
    open(&mut c, TreasureBoxType::Dynamic, whole).await;
    assert_eq!(
        pickup(&mut c, TreasureBoxType::Dynamic, whole).await.status,
        Status::Ok as i32
    );
    let picked = kill(&mut c).await;
    pick_drop(&mut c, picked.index).await;
    assert!(go_home(&mut c).await.is_empty(), "all picked up");

    // A chest with more than one item, its first one picked up.
    enter_field(&mut c).await;
    let mut ids_left = None;
    for encounter in [1002, 1003, 1004, 1005, 1006, 1007, 1008] {
        let index = win(&mut c, encounter).await;
        let shown = open(&mut c, TreasureBoxType::Dynamic, index).await.items;
        if shown.len() > 1 {
            pick_one(&mut c, index, 0).await;
            ids_left = Some(ids(&shown[1..]));
            break;
        }
        assert_eq!(
            pickup(&mut c, TreasureBoxType::Dynamic, index).await.status,
            Status::Ok as i32
        );
    }
    let left = ids_left.expect("a chest with two items or more");
    let mails = go_home(&mut c).await;
    assert_eq!(mails.len(), 1);
    assert_eq!(ids(&mails[0].reward), left, "the rest");
}

/// A field chest opened and left keeps what it holds: no mail, and it gives it on coming back.
#[tokio::test]
async fn a_field_chest_keeps_what_was_not_picked_up() {
    let (_srv, _players, mut c) = in_the_garden().await;
    let shown = open(&mut c, TreasureBoxType::Static, FIELD_CHEST).await;
    assert_eq!(shown.status, Status::Ok as i32);
    assert!(go_home(&mut c).await.is_empty());
    enter_field(&mut c).await;
    let p = pickup(&mut c, TreasureBoxType::Static, FIELD_CHEST).await;
    assert_eq!(p.status, Status::Ok as i32);
    assert_eq!(ids(&p.items), ids(&shown.items));
}

/// Leaving the game in a field: the drops left behind wait in the mailbox, one mail each, at the
/// next login; the field chest keeps its own.
#[tokio::test]
async fn leaving_the_game_mails_the_drops_left_behind() {
    let (srv, players, mut c) = in_the_garden().await;
    win(&mut c, 1001).await;
    let dropped = kill(&mut c).await;
    let picked = kill(&mut c).await;
    pick_drop(&mut c, picked.index).await;
    let field = open(&mut c, TreasureBoxType::Static, FIELD_CHEST)
        .await
        .items;
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    c.send(&pb::GetMailsReq::default()).await;
    let box_: pb::GetMailsRsp = next_named(&mut c, "GetMailsRsp").await.msg();
    let lost: Vec<&pb::MailBriefData> = (box_.mails.iter())
        .filter(|m| m.model_id == LEFTOVERS_MAIL)
        .collect();
    assert_eq!(lost.len(), 2, "the chest and the drop: {lost:?}");
    assert!(!lost[0].reward.is_empty(), "the unopened chest, rolled");
    assert_eq!(ids(&lost[1].reward), ids(&dropped.items));
    assert!(
        lost.iter()
            .all(|m| m.mail_state == pb::MailState::Unread as i32)
    );

    enter_field(&mut c).await;
    let p = pickup(&mut c, TreasureBoxType::Static, FIELD_CHEST).await;
    assert_eq!(ids(&p.items), ids(&field), "the field chest kept its own");
}
