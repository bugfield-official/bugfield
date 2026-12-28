//! The profile card: the pictures a player has (UnlockHeadListReq), choosing one
//! (ChangeHeadReq), the status line (ChangeSignReq), background, phone case, gender, a new name
//! and what is hidden, and how others see them afterwards.

use bugfield::proto::{Message, Status, pb};
use bugfield::store::Db;

use crate::common::{
    SECOND, enter_field, enter_field_seeing, game_data, give, login_main, next_named, server_with,
    try_named,
};

/// The picture every account has (Head 41101, no condition).
const FREE: u32 = 41_101;
/// Head items (bag tag Head): 9004 unlocks head 9004, 9114 head 9114.
const ITEM_HEAD: u32 = 9_004;
const OTHER_ITEM_HEAD: u32 = 9_114;
/// Character heads: 101002's (41102), SECOND's (202002: 42202), 401001's (44101); each needs
/// its character at level 20.
const BELOW_HEAD: u32 = 41_102;
const SECOND_HEAD: u32 = 42_202;
const UNOWNED_HEAD: u32 = 44_101;

fn character(db: &Db, pid: u32, character_id: u32, level: u32) {
    let ch = pb::Character {
        character_id,
        level,
        max_level: 100,
        ..Default::default()
    };
    db.put_character(pid, character_id, &ch.encode_to_vec())
        .unwrap();
}

async fn heads(c: &mut crate::common::Client) -> Vec<u32> {
    c.send(&pb::UnlockHeadListReq {}).await;
    let r = next_named(c, "UnlockHeadListRsp")
        .await
        .msg::<pb::UnlockHeadListRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    r.heads
}

async fn choose_head(c: &mut crate::common::Client, head: u32) -> (i32, u32) {
    c.send(&pb::ChangeHeadReq { head }).await;
    let r = next_named(c, "ChangeHeadRsp")
        .await
        .msg::<pb::ChangeHeadRsp>();
    (r.status, r.head)
}

async fn write_sign(c: &mut crate::common::Client, sign: &str) -> (i32, String) {
    c.send(&pb::ChangeSignReq { sign: sign.into() }).await;
    let r = next_named(c, "ChangeSignRsp")
        .await
        .msg::<pb::ChangeSignRsp>();
    (r.status, r.sign)
}

async fn card(c: &mut crate::common::Client, player_id: u32) -> pb::PlayerBriefInfo {
    c.send(&pb::OtherPlayerInfoReq { player_id }).await;
    let r = next_named(c, "OtherPlayerInfoRsp")
        .await
        .msg::<pb::OtherPlayerInfoRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    r.other_info.unwrap()
}

/// Characters 101001 Lv 4, 102001 Lv 20, 102002 Lv 2, 103002 Lv 2, 202001 Lv 3, 401001 Lv 20,
/// 403002 Lv 2 and head items 9004 and 9114: exactly these five, in this order. Owning a
/// character below level 20 unlocks nothing.
#[tokio::test]
async fn head_list_is_what_the_player_unlocked() {
    let (srv, players) = server_with(&["alt"], |db, ps| {
        let pid = ps[0].player_id;
        for (ch, level) in [
            (101_001, 4),
            (102_001, 20),
            (102_002, 2),
            (103_002, 2),
            (202_001, 3),
            (401_001, 20),
            (403_002, 2),
        ] {
            character(db, pid, ch, level);
        }
        give(db, pid, 9_004, 1);
        give(db, pid, 9_114, 1);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    assert_eq!(heads(&mut c).await, [41_101, 41_201, 44_101, 9_004, 9_114]);
}

/// The stock player: CHAR (101001, whose head is the free one) at 10 and SECOND at 5, no head
/// items: only the free picture. Every head the table has is one of the two kinds the rules
/// read, and exactly one is free.
#[tokio::test]
async fn new_players_have_the_free_head_only() {
    let profile = &game_data().profile;
    assert_eq!(profile.free_head(), Some(FREE));
    assert_eq!(profile.heads.len(), 201);
    let (srv, players) = server_with(&["new"], |_, _| {}).await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    assert_eq!(heads(&mut c).await, [FREE]);
}

/// Level 20 exactly unlocks a character's head, 19 does not; a head item unlocks its head,
/// another one stays locked; a character never owned unlocks nothing.
#[tokio::test]
async fn head_list_edges() {
    let (srv, players) = server_with(&["edges"], |db, ps| {
        let pid = ps[0].player_id;
        character(db, pid, SECOND, 20);
        character(db, pid, 101_002, 19);
        give(db, pid, ITEM_HEAD, 1);
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    let list = heads(&mut c).await;
    assert_eq!(list, [FREE, SECOND_HEAD, ITEM_HEAD]);
    for locked in [BELOW_HEAD, UNOWNED_HEAD, OTHER_ITEM_HEAD] {
        assert!(!list.contains(&locked), "{locked}");
    }
}

/// Choosing a picture: every refusal answers with the picture the player has now and changes
/// nothing; an unlocked one is kept, shown to others and still there after a new login.
#[tokio::test]
async fn change_head() {
    let (srv, players) = server_with(&["me", "friend"], |db, ps| {
        let pid = ps[0].player_id;
        db.set_head(pid, FREE).unwrap();
        character(db, pid, SECOND, 20);
        character(db, pid, 101_002, 19);
        give(db, pid, ITEM_HEAD, 1);
    })
    .await;
    let (me, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.head, FREE);

    // Head 0 -> CFG_NOT_FOUND with the current picture.
    for (head, status) in [
        (0, Status::CfgNotFound),
        (12_345, Status::CfgNotFound),
        (BELOW_HEAD, Status::HeadNotUnlock),
        (UNOWNED_HEAD, Status::HeadNotUnlock),
        (OTHER_ITEM_HEAD, Status::HeadNotUnlock),
    ] {
        assert_eq!(
            choose_head(&mut c, head).await,
            (status as i32, FREE),
            "head {head}"
        );
    }

    for head in [ITEM_HEAD, SECOND_HEAD, SECOND_HEAD, FREE, ITEM_HEAD] {
        assert_eq!(choose_head(&mut c, head).await, (Status::Ok as i32, head));
    }
    // A refusal now answers with the new picture.
    assert_eq!(
        choose_head(&mut c, BELOW_HEAD).await,
        (Status::HeadNotUnlock as i32, ITEM_HEAD)
    );

    // Others see it at once, and it is kept.
    let (friend, friend_token) = &players[1];
    let (mut f, _, _) = login_main(srv.gate, friend, friend_token).await;
    assert_eq!(card(&mut f, me.player_id).await.head, ITEM_HEAD);
    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.head, ITEM_HEAD);
}

/// The status line: "OF" and an empty line are taken; up to Player_Sign_Text_Cout (60)
/// characters, counted as characters, not bytes; one more is ILLEGAL_LEN and changes nothing.
#[tokio::test]
async fn change_sign() {
    let max = game_data().profile.sign_max;
    assert_eq!(max, 60);
    let (srv, players) = server_with(&["me", "friend"], |_, _| {}).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;

    let full = "x".repeat(max);
    let wide = "星".repeat(max); // 180 bytes, 60 characters
    for sign in ["OF", "", full.as_str(), wide.as_str(), "OF"] {
        assert_eq!(
            write_sign(&mut c, sign).await,
            (Status::Ok as i32, sign.to_string())
        );
    }
    for sign in ["x".repeat(max + 1), "星".repeat(max + 1)] {
        assert_eq!(write_sign(&mut c, &sign).await.0, Status::IllegalLen as i32);
    }

    let (friend, friend_token) = &players[1];
    let (mut f, _, _) = login_main(srv.gate, friend, friend_token).await;
    assert_eq!(card(&mut f, me.player_id).await.sign, "OF");
    drop(c);
    let (mut c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.sign, "OF");

    // Emptied again, and kept empty.
    assert_eq!(
        write_sign(&mut c, "").await,
        (Status::Ok as i32, String::new())
    );
    assert_eq!(card(&mut f, me.player_id).await.sign, "");
    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.sign, "");
}

/// A head item bought in a shop unlocks its picture at once, without a new login: shop 300's
/// grid 3 sells head item 9005 for 20 of currency 108.
#[tokio::test]
async fn a_bought_head_item_unlocks_its_picture() {
    const HEAD: u32 = 9_005;
    let (srv, players) = server_with(&["buyer"], |db, ps| give(db, ps[0].player_id, 108, 20)).await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    assert!(!heads(&mut c).await.contains(&HEAD));
    assert_eq!(
        choose_head(&mut c, HEAD).await.0,
        Status::HeadNotUnlock as i32
    );

    c.send(&pb::ShopBuyReq {
        shop_id: 300,
        grid_id: 3,
        buy_times: 1,
        item_id: HEAD,
    })
    .await;
    let bought = next_named(&mut c, "ShopBuyRsp")
        .await
        .msg::<pb::ShopBuyRsp>();
    assert_eq!(bought.status, Status::Ok as i32);
    assert!(heads(&mut c).await.contains(&HEAD));
    assert_eq!(choose_head(&mut c, HEAD).await, (Status::Ok as i32, HEAD));
}

/// The same for a wishing tree's box: every tree running until 2027-02-13 has a head item
/// among its boxes (118: box 41, 9359). Locked until that box opens, then unlocked at once.
#[tokio::test]
async fn a_wishing_tree_head_item_unlocks_its_picture() {
    use bugfield::gamedata::profile::Unlock;
    let profile = &game_data().profile;
    let head_of = |item: u32| {
        (profile.heads.iter())
            .find(|(_, u)| *u == Unlock::Item(item))
            .map(|(h, _)| *h)
    };
    let (tree, order) = crate::bless_trees::running();
    let at = order
        .iter()
        .position(|b| head_of(b.reward.0).is_some())
        .unwrap_or_else(|| panic!("tree {}: no head box", tree.id));
    let head = head_of(order[at].reward.0).unwrap();
    let path = order[..=at].to_vec();
    let (srv, players) = server_with(&["wisher"], |db, ps| {
        for b in &path {
            give(db, ps[0].player_id, b.cost.0, b.cost.1);
        }
    })
    .await;
    let (p, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, p, token).await;
    for b in &order[..at] {
        let r = crate::bless_trees::open(&mut c, tree.id, b.id).await;
        assert_eq!(r.status, Status::Ok as i32, "box {}", b.id);
    }
    assert!(!heads(&mut c).await.contains(&head));
    assert_eq!(
        choose_head(&mut c, head).await.0,
        Status::HeadNotUnlock as i32
    );
    let r = crate::bless_trees::open(&mut c, tree.id, order[at].id).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert!(heads(&mut c).await.contains(&head));
    assert_eq!(choose_head(&mut c, head).await, (Status::Ok as i32, head));
}

/// Starting look (gamedata::new_player): the first wallpaper and badge.
const START_WALLPAPER: u32 = 8_000;
const START_BADGE: u32 = 5_000;
/// Held by the "look" players below (frame 7245, pendant 7108 and background 8074 worn);
/// 8001 / 7201 / 7100 / 5022 / 4255 are not held.
const WALLPAPER: u32 = 8_074;
const FRAME: u32 = 7_245;
const PENDANT: u32 = 7_108;
const BADGE: u32 = 5_005;

fn holds_look(db: &Db, pid: u32) {
    for item in [WALLPAPER, FRAME, PENDANT, BADGE] {
        give(db, pid, item, 1);
    }
}

async fn change_background(c: &mut crate::common::Client, id: u32) -> (i32, u32) {
    c.send(&pb::ChangePhoneBackgroundReq {
        phone_background: id,
    })
    .await;
    let r = next_named(c, "ChangePhoneBackgroundRsp")
        .await
        .msg::<pb::ChangePhoneBackgroundRsp>();
    (r.status, r.phone_background)
}

async fn change_appearance(
    c: &mut crate::common::Client,
    asked: Option<pb::PlayerAppearance>,
) -> (i32, Option<pb::PlayerAppearance>) {
    c.send(&pb::UpdatePlayerAppearanceReq { appearance: asked })
        .await;
    let r = next_named(c, "UpdatePlayerAppearanceRsp")
        .await
        .msg::<pb::UpdatePlayerAppearanceRsp>();
    (r.status, r.appearance)
}

async fn change_badge(c: &mut crate::common::Client, worn: pb::CharacterAppearance) -> i32 {
    c.send(&pb::UpdateCharacterAppearanceReq {
        char_id: crate::common::CHAR,
        appearance: Some(worn),
    })
    .await;
    next_named(c, "UpdateCharacterAppearanceRsp")
        .await
        .msg::<pb::UpdateCharacterAppearanceRsp>()
        .status
}

/// The phone background: {} is answered SYS_ERR with the current one; a wallpaper not
/// held is PHONE_BACKGROUND_NOT_UNLOCK; a held one is kept, shown on the card and after a new
/// login; the starting wallpaper can be chosen again.
#[tokio::test]
async fn change_phone_background() {
    let (srv, players) =
        server_with(&["me", "friend"], |db, ps| holds_look(db, ps[0].player_id)).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;

    assert_eq!(
        change_background(&mut c, WALLPAPER).await,
        (Status::Ok as i32, WALLPAPER)
    );
    for (id, status) in [
        (0, Status::SysErr),
        (FRAME, Status::SysErr), // An item, but no wallpaper
        (12_345, Status::SysErr),
        (8_001, Status::PhoneBackgroundNotUnlock),
    ] {
        assert_eq!(
            change_background(&mut c, id).await,
            (status as i32, WALLPAPER),
            "background {id}"
        );
    }
    let (friend, friend_token) = &players[1];
    let (mut f, _, _) = login_main(srv.gate, friend, friend_token).await;
    assert_eq!(card(&mut f, me.player_id).await.phone_background, WALLPAPER);
    drop(c);
    let (mut c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.phone_background, WALLPAPER);
    assert_eq!(
        change_background(&mut c, START_WALLPAPER).await,
        (Status::Ok as i32, START_WALLPAPER)
    );
}

/// Avatar frame and pendant: an empty appearance is answered OK, echoed; each must be a
/// held item of its kind (0: none); a refusal changes nothing. Others see the frame on the
/// card and on the scene card of whoever arrives after.
#[tokio::test]
async fn update_player_appearance() {
    let (srv, players) =
        server_with(&["me", "friend"], |db, ps| holds_look(db, ps[0].player_id)).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let look = |avatar_frame, pendant| pb::PlayerAppearance {
        avatar_frame,
        pendant,
    };

    assert_eq!(
        change_appearance(&mut c, Some(look(0, 0))).await,
        (Status::Ok as i32, Some(look(0, 0)))
    );
    let worn = look(FRAME, PENDANT);
    assert_eq!(
        change_appearance(&mut c, Some(worn)).await,
        (Status::Ok as i32, Some(worn))
    );
    for (asked, status) in [
        (look(7_201, PENDANT), Status::ItemNotEnough),
        (look(FRAME, 7_100), Status::ItemNotEnough),
        (look(PENDANT, 0), Status::CfgNotFound), // A pendant as the frame
        (look(0, FRAME), Status::CfgNotFound),
        (look(12_345, 0), Status::CfgNotFound),
    ] {
        assert_eq!(
            change_appearance(&mut c, Some(asked)).await.0,
            status as i32,
            "{asked:?}"
        );
    }

    // Others: the card, and the scene card when they come into the player's plaza.
    let (friend, friend_token) = &players[1];
    let (mut f, _, _) = login_main(srv.gate, friend, friend_token).await;
    assert_eq!(card(&mut f, me.player_id).await.avatar_frame, FRAME);
    f.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: me.label,
        ..Default::default()
    })
    .await;
    let scene = next_named(&mut f, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let mine = scene
        .players
        .iter()
        .find(|p| p.player_id == me.player_id)
        .unwrap();
    assert_eq!(mine.avatar_frame, FRAME);

    // Kept, and taken off again (no appearance at all: none).
    drop(c);
    let (mut c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.appearance, Some(worn));
    assert_eq!(
        change_appearance(&mut c, None).await,
        (Status::Ok as i32, Some(look(0, 0)))
    );
    assert_eq!(card(&mut f, me.player_id).await.avatar_frame, 0);
}

/// The badge on a character: a held badge item is taken (5000, which every player starts with,
/// and 5005, held), one not held is ITEM_NOT_ENOUGH and another kind is CFG_NOT_FOUND. The
/// umbrella works the same, and a badge or umbrella already worn is not checked again.
#[tokio::test]
async fn badges_and_umbrellas_must_be_held() {
    let (srv, players) = server_with(&["me"], |db, ps| holds_look(db, ps[0].player_id)).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let worn = |badge, umbrella_id| pb::CharacterAppearance {
        badge,
        umbrella_id,
        ..Default::default()
    };
    let umbrella = crate::common::UMBRELLA;
    for (asked, status) in [
        (worn(START_BADGE, umbrella), Status::Ok),
        (worn(BADGE, umbrella), Status::Ok),
        (worn(5_022, umbrella), Status::ItemNotEnough),
        (worn(FRAME, umbrella), Status::CfgNotFound),
        (worn(BADGE, 4_255), Status::ItemNotEnough),
        (worn(BADGE, BADGE), Status::CfgNotFound),
        (worn(0, 0), Status::Ok),
    ] {
        assert_eq!(
            change_badge(&mut c, asked).await,
            status as i32,
            "{asked:?}"
        );
    }
}

/// Look items gained during play unlock at once: shop 300 sells wallpaper 8302 (grid 1, 10 of
/// currency 108) and badge 5018 (grid 2, 20 of 108).
#[tokio::test]
async fn bought_look_items_unlock_at_once() {
    let (srv, players) = server_with(&["buyer"], |db, ps| give(db, ps[0].player_id, 108, 30)).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let badge = |badge| pb::CharacterAppearance {
        badge,
        umbrella_id: crate::common::UMBRELLA,
        ..Default::default()
    };
    assert_eq!(
        change_background(&mut c, 8_302).await.0,
        Status::PhoneBackgroundNotUnlock as i32
    );
    assert_eq!(
        change_badge(&mut c, badge(5_018)).await,
        Status::ItemNotEnough as i32
    );
    for (grid, item) in [(1, 8_302), (2, 5_018)] {
        c.send(&pb::ShopBuyReq {
            shop_id: 300,
            grid_id: grid,
            buy_times: 1,
            item_id: item,
        })
        .await;
        let r = next_named(&mut c, "ShopBuyRsp")
            .await
            .msg::<pb::ShopBuyRsp>();
        assert_eq!(r.status, Status::Ok as i32, "grid {grid}");
    }
    assert_eq!(
        change_background(&mut c, 8_302).await,
        (Status::Ok as i32, 8_302)
    );
    assert_eq!(change_badge(&mut c, badge(5_018)).await, Status::Ok as i32);
}

/// The Silver Case and another phone case.
const CASE: u32 = 7000;
const OTHER_CASE: u32 = 7006;

async fn change_case(c: &mut crate::common::Client, phone_case: u32) -> (i32, u32) {
    c.send(&pb::ChangePhoneCaseReq { phone_case }).await;
    let r: pb::ChangePhoneCaseRsp = next_named(c, "ChangePhoneCaseRsp").await.msg();
    (r.status, r.phone_case)
}

async fn change_sex(c: &mut crate::common::Client, sex: i32) -> (i32, i32) {
    c.send(&pb::ChangePlayerSexReq { sex }).await;
    let r: pb::ChangePlayerSexRsp = next_named(c, "ChangePlayerSexRsp").await.msg();
    (r.status, r.sex)
}

async fn toggle(c: &mut crate::common::Client, hide_type: i32) -> (i32, u32) {
    c.send(&pb::ChangeHideTypeReq { hide_type }).await;
    let r: pb::ChangeHideTypeRsp = next_named(c, "ChangeHideTypeRsp").await.msg();
    (r.status, r.hide_value)
}

/// The next phone case a player sees change: whose, and which.
async fn case_seen(c: &mut crate::common::Client) -> Option<(u32, u32)> {
    while let Some(f) = try_named(c, "ServerSceneSyncDataNotice", 300).await {
        for d in f.msg::<pb::ServerSceneSyncDataNotice>().data {
            for s in d.server_data {
                if s.action_type == pb::SceneActionType::UpdatePhoneCase as i32 {
                    return Some((d.player_id, s.player.unwrap().phone_case));
                }
            }
        }
    }
    None
}

/// A held phone case is taken, seen by everyone around, on the card and after a new login; what
/// is no phone case or not held changes nothing.
#[tokio::test]
async fn change_phone_case() {
    let (srv, players) = server_with(&["me", "friend"], |db, ps| {
        give(db, ps[0].player_id, CASE, 1);
        give(db, ps[0].player_id, OTHER_CASE, 1);
        give(db, ps[0].player_id, FRAME, 1);
    })
    .await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let (channel, _) = enter_field(&mut c).await;
    let (mut f, _, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(enter_field(&mut f).await.0, channel);

    for case in [CASE, OTHER_CASE] {
        assert_eq!(change_case(&mut c, case).await, (Status::Ok as i32, case));
        assert_eq!(case_seen(&mut c).await, Some((me.player_id, case)));
        assert_eq!(case_seen(&mut f).await, Some((me.player_id, case)));
    }
    for (id, status) in [
        (0, Status::CfgNotFound),
        (FRAME, Status::CfgNotFound),
        (12_345, Status::CfgNotFound),
        (7001, Status::ItemNotEnough),
    ] {
        assert_eq!(change_case(&mut c, id).await.0, status as i32, "case {id}");
    }
    assert_eq!(case_seen(&mut f).await, None);
    assert_eq!(card(&mut f, me.player_id).await.phone_case, OTHER_CASE);
    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.phone_case, OTHER_CASE);
}

async fn rename(c: &mut crate::common::Client, nick_name: &str) -> i32 {
    c.send(&pb::ChangeNickNameReq {
        nick_name: nick_name.into(),
        birthday: String::new(),
    })
    .await;
    let r: pb::ChangeNickNameRsp = next_named(c, "ChangeNickNameRsp").await.msg();
    r.status
}

/// The next new name a player sees: whose, and which.
async fn name_seen(c: &mut crate::common::Client) -> Option<(u32, String)> {
    while let Some(f) = try_named(c, "ServerSceneSyncDataNotice", 300).await {
        for d in f.msg::<pb::ServerSceneSyncDataNotice>().data {
            for s in d.server_data {
                if s.action_type == pb::SceneActionType::UpdateNickname as i32 {
                    return Some((d.player_id, s.player.unwrap().player_name));
                }
            }
        }
    }
    None
}

/// A new name is seen at once by everyone around, by those who arrive later and after a new
/// login; a player elsewhere is not told; a refused name changes nothing.
#[tokio::test]
async fn a_new_name_is_seen_at_once() {
    let (item, cost) = game_data()
        .new_player
        .rename_cost
        .expect("renaming has a cost");
    let (srv, players) = server_with(&["me", "friend", "elsewhere", "later"], |db, ps| {
        give(db, ps[0].player_id, item, cost);
    })
    .await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let (channel, _) = enter_field(&mut c).await;
    let (mut f, _, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(enter_field(&mut f).await.0, channel);
    let (mut e, _, _) = login_main(srv.gate, &players[2].0, &players[2].1).await;

    assert_eq!(rename(&mut c, "Renamed").await, Status::Ok as i32);
    let seen = Some((me.player_id, "Renamed".to_string()));
    assert_eq!(name_seen(&mut c).await, seen);
    assert_eq!(name_seen(&mut f).await, seen);
    assert_eq!(name_seen(&mut e).await, None);

    let max = game_data().new_player.name_max;
    for (name, status) in [
        (players[1].0.name.clone(), Status::DuplicatedName),
        ("x".repeat(max + 1), Status::IllegalLen),
        (String::new(), Status::IllegalLen),
        ("Again".to_string(), Status::ItemNotEnough),
    ] {
        assert_eq!(rename(&mut c, &name).await, status as i32, "{name:?}");
    }
    assert_eq!(name_seen(&mut f).await, None);

    let (mut l, _, _) = login_main(srv.gate, &players[3].0, &players[3].1).await;
    let (arrived, cards) = enter_field_seeing(&mut l).await;
    assert_eq!(arrived, channel);
    let card = cards.iter().find(|p| p.player_id == me.player_id);
    assert_eq!(card.unwrap().player_name, "Renamed");
    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.player_name, "Renamed");
}

#[tokio::test]
async fn change_gender() {
    let (srv, players) = server_with(&["me", "friend"], |_, _| {}).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let (mut f, _, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    for sex in [2, 0, 1, 1] {
        assert_eq!(change_sex(&mut c, sex).await, (Status::Ok as i32, sex));
        assert_eq!(card(&mut f, me.player_id).await.sex, sex);
    }
    for sex in [3, -1] {
        assert_eq!(change_sex(&mut c, sex).await.0, Status::BadReq as i32);
    }
    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.sex, 1);
}

/// Each request turns it: hidden, the card has no birthday; shown again, it has.
#[tokio::test]
async fn hide_the_birthday() {
    let born = pb::PlayerMainDataRsp {
        birthday: "2000-02-29".into(),
        ..Default::default()
    };
    let (srv, players) = server_with(&["me", "friend"], |db, ps| {
        let profile = born.encode_to_vec();
        db.set_profile(ps[0].player_id, &profile).unwrap();
    })
    .await;
    let (me, token) = &players[0];
    let (mut f, _, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(card(&mut f, me.player_id).await.birthday, born.birthday);
    for hidden in [true, false, true] {
        let (mut c, main, _) = login_main(srv.gate, me, token).await;
        assert_eq!(main.is_hide_birthday, !hidden, "kept from the last login");
        c.send(&pb::ChangeIsHideBirthdayReq {}).await;
        let r: pb::ChangeIsHideBirthdayRsp =
            next_named(&mut c, "ChangeIsHideBirthdayRsp").await.msg();
        assert_eq!(r.status, Status::Ok as i32);
        let want = if hidden { "" } else { &born.birthday };
        assert_eq!(card(&mut f, me.player_id).await.birthday, want);
    }
}

/// Parts of the card hidden one by one and shown again; the card tells which, now and after a
/// new login.
#[tokio::test]
async fn hide_parts_of_the_card() {
    let (srv, players) = server_with(&["me", "friend"], |_, _| {}).await;
    let (me, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, me, token).await;
    let (mut f, _, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    for (part, hidden) in [(1, 1), (2, 3), (4, 7), (1, 6), (4, 2), (1, 3)] {
        assert_eq!(toggle(&mut c, part).await, (Status::Ok as i32, hidden));
        assert_eq!(card(&mut f, me.player_id).await.hide_value, hidden);
    }
    for part in [0, 3, 7, 8, -1] {
        assert_eq!(toggle(&mut c, part).await.0, Status::BadReq as i32);
    }
    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    assert_eq!(main.hide_value, 3);
}
