//! A new account's first login makes a new player: in the tutorial field with no name and the
//! first character; the first name is free, the first quest can be taken, and a tutorial
//! reward (the fights', the first plaza arrival's initial reward) pays once.

use bugfield::gamedata::TUTORIAL;
use bugfield::gamedata::new_player::FIRST_PLAZA;
use bugfield::proto::{Status, pb};

use bugfield::proto::pb::TreasureBoxType;

use crate::chests::{open, pickup};
use crate::common::{
    Client, LOGIN_NOTICES, default_outfit, game_data, held, login_pack, next_named, outfits,
    server_with,
};

const TOKEN: &str = "a-new-players-token";
/// The first story (Story table), whose QuestID is the initial quest.
const FIRST_STORY: u32 = 1_000_001;

async fn first_login() -> (
    crate::common::TestServer,
    Client,
    pb::PlayerLoginRsp,
    pb::PlayerMainDataRsp,
    Vec<crate::common::Frame>,
) {
    let (srv, _) = server_with(&[], |db, _| {
        let uid = db.create_account("newbie").unwrap();
        db.issue_token(uid, 3600, TOKEN).unwrap();
    })
    .await;
    let uid = srv
        .store
        .call(|db| db.account_by_name("newbie"))
        .await
        .unwrap()
        .unwrap()
        .uid;
    let mut c = Client::connect(srv.gate).await;
    c.send(&pb::VerifyLoginTokenReq {
        sdk_uid: uid.to_string(),
        login_token: TOKEN.into(),
        ..Default::default()
    })
    .await;
    let v = c.recv_one().await.msg::<pb::VerifyLoginTokenRsp>();
    assert_eq!(v.status, Status::Ok as i32, "the account gets a player");
    c.send(&pb::PlayerLoginReq::default()).await;
    c.send(&pb::PlayerMainDataReq::default()).await;
    let got = c.recv(2 + LOGIN_NOTICES).await;
    let login = got[0].msg::<pb::PlayerLoginRsp>();
    let main = got[1].msg::<pb::PlayerMainDataRsp>();
    (srv, c, login, main, got)
}

/// Every message field that main data carries (often as an empty `{}`) is there for a new
/// player too: the client reads them without a null check (a new player's costume menu and
/// player card threw NullReferenceException on a missing `appearance`).
#[tokio::test]
async fn a_new_players_main_data_has_every_part_the_client_reads() {
    let (_srv, _c, _, main, _) = first_login().await;
    let missing: Vec<&str> = [
        ("team", main.team.is_some()),
        ("quest_detail", main.quest_detail.is_some()),
        ("playerDropRateInfo", main.player_drop_rate_info.is_some()),
        ("questionnaire_info", main.questionnaire_info.is_some()),
        ("daily_task", main.daily_task.is_some()),
        ("appearance", main.appearance.is_some()),
    ]
    .into_iter()
    .filter(|(_, there)| !there)
    .map(|(name, _)| name)
    .collect();
    assert!(missing.is_empty(), "missing {missing:?}");
}

#[tokio::test]
async fn a_new_player_starts_in_the_tutorial() {
    let (_srv, mut c, login, main, notices) = first_login().await;
    let start = &game_data().new_player;
    assert_eq!(login.scene_id, TUTORIAL);
    assert!(login.player_name.is_empty(), "the client asks for a name");
    assert_eq!(main.level, 1);
    let chars: Vec<u32> = main.characters.iter().map(|c| c.character_id).collect();
    assert_eq!(chars, start.characters);
    assert_eq!(main.team.unwrap().char1, start.characters[0]);
    // The starting look and settings.
    assert_eq!((main.head, main.phone_background), (41_101, 8_000));
    // The starting wallpaper and badge are held (so they can be chosen again), and every
    // character wears the badge.
    assert_eq!((held(&notices, 8_000), held(&notices, 5_000)), (1, 1));
    for ch in &main.characters {
        assert_eq!(ch.character_appearance.unwrap_or_default().badge, 5_000);
    }
    let rates = main.player_drop_rate_info.unwrap();
    assert_eq!((rates.kill_drop_rate, rates.treasure_drop_rate), (100, 100));
    assert_eq!(main.player_buffs.len(), 2);
    // No unlock list: unlock items are bag items, and the initial reward waits for the plaza.
    assert!(
        main.unlock_functions.is_empty(),
        "{:?}",
        main.unlock_functions
    );

    // The first name is free; renaming costs Player_NameChange_CostCurrency, which a new
    // player does not have.
    let name = |n: &str| pb::ChangeNickNameReq {
        nick_name: n.into(),
        birthday: "2000-01-01".into(),
    };
    c.send(&name("Newbie")).await;
    let r = next_named(&mut c, "ChangeNickNameRsp")
        .await
        .msg::<pb::ChangeNickNameRsp>();
    assert_eq!(
        (r.status, r.nick_name.as_str()),
        (Status::Ok as i32, "Newbie")
    );
    c.send(&name("Renamed")).await;
    let again = next_named(&mut c, "ChangeNickNameRsp")
        .await
        .msg::<pb::ChangeNickNameRsp>();
    assert_ne!(again.status, Status::Ok as i32);
    c.send(&name(&"x".repeat(start.name_max + 1))).await;
    let long = next_named(&mut c, "ChangeNickNameRsp")
        .await
        .msg::<pb::ChangeNickNameRsp>();
    assert_eq!(long.status, Status::IllegalLen as i32);

    // The client takes the first story itself, by its story id, as a main quest
    // (AcceptFirstQuest: AcceptQuest(1000001, main)); the story's first quest is the initial
    // quest.
    c.send(&pb::AcceptQuestReq {
        quest_id: FIRST_STORY,
        quest_type: pb::EQuestType::MainQuest as i32,
    })
    .await;
    let q = next_named(&mut c, "AcceptQuestRsp")
        .await
        .msg::<pb::AcceptQuestRsp>();
    assert_eq!(q.status, Status::Ok as i32);
    assert_eq!(q.quest.unwrap().quest_id, start.quest.unwrap());
}

async fn claim(c: &mut Client, reward_id: u32) -> pb::GamePlayRewardRsp {
    c.send(&pb::GamePlayRewardReq { reward_id, num: 1 }).await;
    next_named(c, "GamePlayRewardRsp").await.msg()
}

fn gold(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    items
        .iter()
        .filter_map(|d| match &d.main_item.as_ref()?.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some((b.item_id, b.num)),
            _ => None,
        })
        .collect()
}

/// A tutorial fight's reward as the client gets it: the reply drops a box (no items), the box
/// opens to the reward, the pickup pays it. Returns (opening, pickup).
async fn fight_reward(
    c: &mut Client,
    reward_id: u32,
) -> (pb::TreasureBoxOpenRsp, pb::TreasureBoxPickupRsp) {
    let r = claim(c, reward_id).await;
    assert_eq!(r.status, Status::Ok as i32, "reward {reward_id}");
    assert!(r.items.is_empty(), "reward {reward_id} is paid in the box");
    let index = r.dynamic_treasure_box_info.expect("a dropped box").index;
    let shown = open(c, TreasureBoxType::Dynamic, index).await;
    let picked = pickup(c, TreasureBoxType::Dynamic, index).await;
    (shown, picked)
}

/// The tutorial's fights each drop a box: gold x100 after the first, x1000 after the second;
/// each pays once.
#[tokio::test]
async fn the_tutorial_fights_drop_a_box_of_gold_once() {
    let (_srv, mut c, _, _, _) = first_login().await;
    for (reward, want) in [(1001, 100), (1002, 1000)] {
        let (shown, picked) = fight_reward(&mut c, reward).await;
        assert_eq!(
            gold(&shown.items),
            [(101, want)],
            "reward {reward}: in the box"
        );
        assert_eq!(
            gold(&picked.items),
            [(101, want)],
            "reward {reward}: picked up"
        );
        next_named(&mut c, "PackNotice").await;
        let again = claim(&mut c, reward).await;
        assert_eq!(
            again.status,
            Status::GamePlayRewardLimit as i32,
            "claimed once only"
        );
    }
    assert_eq!(
        claim(&mut c, 1004).await.status,
        Status::CfgNotFound as i32,
        "not known"
    );
}

/// On first reaching the plaza the client asks for reward 1003 while its bag lacks item
/// 100000021, then takes the first story (QuestSystem.AcceptFirstQuest): 1003 pays the
/// initial reward, once. The start must not give 100000021 already, or the client never takes
/// the story by itself.
#[tokio::test]
async fn the_first_plaza_arrival_pays_the_initial_reward_once() {
    const MARKER: u32 = 100_000_021;
    let (_srv, mut c, _, _, _) = first_login().await;
    let r = claim(&mut c, FIRST_PLAZA).await;
    assert_eq!(r.status, Status::Ok as i32);
    let marker = r
        .items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .find(|i| i.item_id == MARKER)
        .expect("the initial reward holds the client's marker");
    assert!(marker.is_new, "a new player does not hold it before");
    next_named(&mut c, "PackNotice").await;
    assert_eq!(
        claim(&mut c, FIRST_PLAZA).await.status,
        Status::GamePlayRewardLimit as i32
    );
}

#[tokio::test]
async fn a_name_another_player_has_is_refused() {
    let (srv, players) = crate::common::server(&["a", "b"]).await;
    let (a, b) = (&players[0], &players[1]);
    let (mut c, _) = crate::common::login(srv.gate, &a.0, &a.1).await;
    c.send(&pb::ChangeNickNameReq {
        nick_name: b.0.name.clone(),
        birthday: String::new(),
    })
    .await;
    let r = next_named(&mut c, "ChangeNickNameRsp")
        .await
        .msg::<pb::ChangeNickNameRsp>();
    assert_eq!(
        r.status,
        Status::DuplicatedName as i32,
        "{:?} is b's",
        b.0.name
    );
}

/// The tutorial field has its two chests, closed, for a new player: the first gives gold x10,
/// the second Starstones x10.
#[tokio::test]
async fn the_tutorial_chests_give_gold_then_starstones() {
    let (_srv, mut c, _, _, _) = first_login().await;
    let mut got = Vec::new();
    for index in [0, 1] {
        c.send(&pb::TreasureBoxOpenReq {
            box_type: pb::TreasureBoxType::Static as i32,
            treasure_box_index: index,
            ..Default::default()
        })
        .await;
        let open = next_named(&mut c, "TreasureBoxOpenRsp")
            .await
            .msg::<pb::TreasureBoxOpenRsp>();
        assert_eq!(open.status, Status::Ok as i32, "chest {index}");
        c.send(&pb::TreasureBoxPickupReq {
            box_type: pb::TreasureBoxType::Static as i32,
            box_index: index,
            pick_index: -1,
            ..Default::default()
        })
        .await;
        let picked = next_named(&mut c, "TreasureBoxPickupRsp")
            .await
            .msg::<pb::TreasureBoxPickupRsp>();
        assert_eq!(picked.status, Status::Ok as i32);
        got.push(
            picked
                .items
                .iter()
                .filter_map(|d| match &d.main_item.as_ref()?.item {
                    Some(pb::item_info::Item::BaseItem(b)) => Some((b.item_id, b.num)),
                    _ => None,
                })
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(
        got,
        [vec![(101, 10)], vec![(102, 10)]],
        "gold x10, Starstones x10"
    );
}

/// An item the player has none of comes marked new (ItemInfo.isNew: the client's "New item
/// discovered"), in the pickup's reply and in the PackNotice after it; one they have
/// does not.
#[tokio::test]
async fn an_item_had_for_the_first_time_is_marked_new() {
    let (_srv, mut c, _, _, _) = first_login().await;
    let gold_new = |items: &[pb::ItemDetail]| {
        items
            .iter()
            .filter_map(|d| d.main_item.as_ref())
            .find(|i| i.item_id == 101)
            .map(|i| i.is_new)
    };
    for (reward, new) in [(1001, true), (1002, false)] {
        let (_, picked) = fight_reward(&mut c, reward).await;
        assert_eq!(gold_new(&picked.items), Some(new), "reward {reward}: gold");
        let notice = next_named(&mut c, "PackNotice")
            .await
            .msg::<pb::PackNotice>();
        assert_eq!(
            gold_new(&notice.items),
            Some(new),
            "reward {reward}: notice"
        );
    }
}

/// After the tutorial the client goes to the plaza naming only the scene (a new player's
/// ChangeSceneChannelReq was 3 bytes); the first arrival puts them on the street north of the
/// café, facing it, where the initial quest's guide path begins; later entries are at the
/// plaza's spawn point.
#[tokio::test]
async fn the_first_plaza_arrival_is_where_the_guide_path_begins() {
    const PLAZA: u32 = 9999;
    let (_srv, mut c, _, _, _) = first_login().await;
    let mut go = async || {
        c.send(&pb::ChangeSceneChannelReq {
            scene_id: PLAZA,
            ..Default::default()
        })
        .await;
        let sd = next_named(&mut c, "SceneDataNotice")
            .await
            .msg::<pb::SceneDataNotice>()
            .data
            .unwrap();
        let me = sd.players[0].team.as_ref().unwrap().char1.clone().unwrap();
        let (p, r) = (me.pos.unwrap(), me.rot.unwrap());
        ((p.x, p.y, p.z), (r.x, r.y, r.z))
    };
    let data = game_data();
    let first = go().await;
    assert_eq!(first, data.scene_spawn(PLAZA, true).unwrap());
    assert_eq!(
        first,
        ((1971, 0, -1250), (0, 18883, 0)),
        "north of the café, facing it"
    );
    assert_eq!(
        go().await,
        data.scene_spawn(PLAZA, false).unwrap(),
        "later: the spawn"
    );
}

/// A new player owns only the first character's default outfit, slot 0 open (the task: new
/// players don't have every outfit; getting a character unlocks its default one).
#[tokio::test]
async fn a_new_player_owns_only_the_first_characters_outfit() {
    let (_srv, _c, _, main, notices) = first_login().await;
    assert_eq!(main.characters.len(), 1);
    let first = main.characters[0].character_id;
    let want: Vec<(u32, Vec<u32>)> = default_outfit(first)
        .into_iter()
        .map(|o| (o, vec![0]))
        .collect();
    assert!(!want.is_empty());
    assert_eq!(outfits(&login_pack(&notices)), want);
}

/// The birthday chosen with the first name is a real YYYY-MM-DD date: anything else refuses
/// the whole request (BAD_REQ, no name taken); a good one is kept.
#[tokio::test]
async fn the_first_names_birthday_must_be_a_real_date() {
    let (_srv, mut c, _, _, _) = first_login().await;
    let name = |birthday: &str| pb::ChangeNickNameReq {
        nick_name: "Newbie".into(),
        birthday: birthday.into(),
    };
    for bad in [
        "1992-02-30",
        "1992-13-01",
        "01-01-1992",
        "tomorrow",
        &"9".repeat(500),
    ] {
        c.send(&name(bad)).await;
        let r = next_named(&mut c, "ChangeNickNameRsp")
            .await
            .msg::<pb::ChangeNickNameRsp>();
        assert_eq!(r.status, Status::BadReq as i32, "{bad:.20}");
    }
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = next_named(&mut c, "PlayerMainDataRsp")
        .await
        .msg::<pb::PlayerMainDataRsp>();
    assert_eq!(
        (main.player_name.as_str(), main.birthday.as_str()),
        ("", ""),
        "nothing taken"
    );

    c.send(&name("1992-02-29")).await;
    let r = next_named(&mut c, "ChangeNickNameRsp")
        .await
        .msg::<pb::ChangeNickNameRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = next_named(&mut c, "PlayerMainDataRsp")
        .await
        .msg::<pb::PlayerMainDataRsp>();
    assert_eq!(
        (main.player_name.as_str(), main.birthday.as_str()),
        ("Newbie", "1992-02-29")
    );
}
