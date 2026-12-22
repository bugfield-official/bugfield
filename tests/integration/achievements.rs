//! The achievement book and the level rewards (game::achieve): what counts, what is told, and
//! claiming.

use bugfield::proto::pb::area_data::AreaState;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, SceneRow, System};

use crate::common::{
    CHAR, Client, SECOND, enter_field, found_before, game_data, give, held, login, mail_titled,
    next_named, queue_items, reply_named, server_with, try_named,
};
use crate::dismantle;

const STARSTONES: u32 = 102;
const TICKET: u32 = 104;
const GOLD: u32 = 101;
/// Groups: the first steps, Garden Day's, the player's levels, the characters' breaks.
const FIRST: u32 = 60_010_000;
const GARDEN: u32 = 60_030_000;
const LEVELS: u32 = 60_070_000;
const BREAKS: u32 = 60_080_000;
/// Behaim Reverse's, which the book does not show.
const HIDDEN: u32 = 60_060_000;
/// A character fell once, and 100 times.
const FELL_ONCE: u32 = 60_010_031;
const FELL_100: u32 = 60_020_031;
const OK: i32 = Status::Ok as i32;

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn group(c: &mut Client, group_id: u32) -> pb::OneGroupAchieveInfo {
    let r: pb::GetAchieveOneGroupRsp = ask(c, &pb::GetAchieveOneGroupReq { group_id }).await;
    assert_eq!(r.status, OK);
    r.current_group_achieve_info.expect("the group")
}

async fn claim(c: &mut Client, achieve_id: u32) -> pb::GetOneAchieveAwardRsp {
    ask(c, &pb::GetOneAchieveAwardReq { achieve_id }).await
}

async fn claim_group(c: &mut Client, group_id: u32) -> pb::GetAchieveGroupAwardRsp {
    ask(c, &pb::GetAchieveGroupAwardReq { group_id }).await
}

async fn claim_level(c: &mut Client, level: u32) -> pb::PlayerLevelRewardRsp {
    ask(c, &pb::PlayerLevelRewardReq { level }).await
}

/// (goal, count) of a list, by goal.
fn counts(achieves: &[pb::Achieve]) -> Vec<(u32, u64)> {
    let mut all: Vec<_> = achieves.iter().map(|a| (a.achieve_id, a.count)).collect();
    all.sort_unstable();
    all
}

fn finished(info: &pb::OneGroupAchieveInfo) -> Vec<u32> {
    let mut all: Vec<u32> = (info.finish_achieve_lst.iter())
        .map(|f| f.achieve_id)
        .collect();
    all.sort_unstable();
    all
}

/// The goals of the next notice that moves this one.
async fn told(c: &mut Client, goal: u32) -> Vec<(u32, u64)> {
    loop {
        let n: pb::AchieveNotice = next_named(c, "AchieveNotice").await.msg();
        if n.achieves.iter().any(|a| a.achieve_id == goal) {
            assert_eq!(n.status, OK);
            return counts(&n.achieves);
        }
    }
}

fn gained(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let count = |d: &pb::ItemDetail| {
        let item = d.main_item.as_ref()?;
        match item.item.as_ref()? {
            pb::item_info::Item::BaseItem(b) => Some((item.item_id, b.num)),
            _ => None,
        }
    };
    items.iter().filter_map(count).collect()
}

/// Goals of a group counted before.
fn counted(db: &Db, player_id: u32, group_id: u32, achieves: &[(u32, u64)]) {
    let achieve = |&(achieve_id, count): &(u32, u64)| pb::Achieve { achieve_id, count };
    let info = pb::OneGroupAchieveInfo {
        group_id,
        achieve_lst: achieves.iter().map(achieve).collect(),
        ..Default::default()
    };
    let info = info.encode_to_vec();
    db.put_record(player_id, System::AchieveGroups, 0, group_id.into(), &info)
        .unwrap();
}

/// A goal's reward comes once, when it is reached, and is kept as claimed.
#[tokio::test]
async fn a_reached_goal_pays_once() {
    const EMOTES: u32 = 60_010_061;
    const FOOD: u32 = 60_010_081;
    let (srv, players) = server_with(&["a"], |db, p| {
        counted(db, p[0].player_id, FIRST, &[(EMOTES, 10), (FOOD, 9)]);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let r = claim(&mut c, EMOTES).await;
    assert_eq!((r.status, gained(&r.rewards)), (OK, vec![(STARSTONES, 5)]));
    let again = claim(&mut c, EMOTES).await.status;
    assert_eq!(again, Status::AlreadyGotReward as i32);
    let short = claim(&mut c, FOOD).await;
    assert_eq!(short.status, Status::QuestNotFinish as i32);
    assert!(short.rewards.is_empty());
    for unknown in [0, 1, FIRST, 60_010_099] {
        let r = claim(&mut c, unknown).await.status;
        assert_eq!(r, Status::CfgNotFound as i32, "{unknown}");
    }
    assert_eq!(group(&mut c, FIRST).await.rewarded_achieve_id_lst, [EMOTES]);
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, frames) = login(srv.gate, row, token).await;
    assert_eq!(held(&frames, STARSTONES), 5);
    assert_eq!(group(&mut c, FIRST).await.rewarded_achieve_id_lst, [EMOTES]);
}

/// A group pays for all its goals together, claimed or not; a goal short, nothing.
#[tokio::test]
async fn a_whole_group_pays_once() {
    let all = |but: u32| -> Vec<(u32, u64)> {
        (game_data().achieve_book.of_group(FIRST))
            .map(|g| &g.condition)
            .map(|c| (c.id, u64::from(c.count) - u64::from(c.id == but)))
            .collect()
    };
    let (srv, players) = server_with(&["all", "short"], |db, p| {
        counted(db, p[0].player_id, FIRST, &all(0));
        counted(db, p[1].player_id, FIRST, &all(60_010_091));
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = claim_group(&mut c, FIRST).await;
    assert_eq!((r.status, gained(&r.rewards)), (OK, vec![(TICKET, 1)]));
    let again = claim_group(&mut c, FIRST).await.status;
    assert_eq!(again, Status::AlreadyGotReward as i32);
    let r: pb::GetAchieveGroupListRsp = ask(&mut c, &pb::GetAchieveGroupListReq {}).await;
    assert_eq!(r.rewarded_group_id_lst, [FIRST]);
    let ask_one = pb::GetAchieveOneGroupReq { group_id: FIRST };
    let r: pb::GetAchieveOneGroupRsp = ask(&mut c, &ask_one).await;
    assert!(r.is_reward);
    for none in [0, 60_010_061, HIDDEN] {
        let r = claim_group(&mut c, none).await.status;
        assert_eq!(r, Status::CfgNotFound as i32, "{none}");
    }
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    for unfinished in [FIRST, GARDEN] {
        let r = claim_group(&mut c, unfinished).await;
        assert_eq!(r.status, Status::NotFinishAllTask as i32);
        assert!(r.rewards.is_empty());
    }
}

/// Each level the player reached pays once; one above says so with its number.
#[tokio::test]
async fn levels_pay_once_reached() {
    let (srv, players) = server_with(&["a"], |db, p| {
        db.set_level_exp(p[0].player_id, 3, 0).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for level in 1..=3 {
        let r = claim_level(&mut c, level).await;
        assert_eq!((r.status, r.level), (OK, level));
        assert_eq!(gained(&r.items), [(GOLD, 1)]);
    }
    let again = claim_level(&mut c, 2).await.status;
    assert_eq!(again, Status::AlreadyGotReward as i32);
    for level in [4, 50, 51] {
        let r = claim_level(&mut c, level).await;
        assert_eq!(r.status, Status::PlayerLevelLimit as i32);
        assert_eq!((r.level, r.items.len()), (level, 0));
    }
    let none = claim_level(&mut c, 0).await.status;
    assert_eq!(none, Status::CfgNotFound as i32);
}

/// What a player already has counts when a group is looked at: the level, characters' level
/// breaks, and what was found and opened in a field; each goal stops at its target.
#[tokio::test]
async fn what_the_player_has_counts() {
    let scene = pb::SceneData {
        scene_id: 2,
        areas: (1..=9)
            .map(|area_id| pb::AreaData {
                area_id,
                area_state: if area_id < 9 {
                    AreaState::Unlock as i32
                } else {
                    AreaState::Close as i32
                },
                ..Default::default()
            })
            .collect(),
        flags: (1..=6)
            .map(|battle_id| pb::FlagBattleData {
                battle_id,
                r#type: pb::EMissionType::ScenicSpot as i32,
                finish_times: u32::from(battle_id < 6),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let (srv, players) = server_with(&["a"], |db, p| {
        let id = p[0].player_id;
        db.set_level_exp(id, 12, 0).unwrap();
        let ch = pb::Character {
            character_id: CHAR,
            level: 41,
            max_level: game_data().characters[&CHAR].breaks[1].to,
            ..Default::default()
        };
        db.put_character(id, CHAR, &ch.encode_to_vec()).unwrap();
        found_before(db, id, 1, 8, 10_801_001..10_801_111);
        let row = SceneRow {
            scene_id: 2,
            process: 0,
            pos: None,
            rot: None,
            data: scene.encode_to_vec(),
            source: "capture".into(),
        };
        db.put_scene(id, &row).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let first = group(&mut c, FIRST).await;
    let want = [(60_010_011, 10), (60_010_012, 12), (60_010_013, 12)];
    assert_eq!(counts(&first.achieve_lst), want);
    assert_eq!(finished(&first), [60_010_011]);
    assert!(first.finish_achieve_lst[0].finish_time > 1_700_000_000);
    assert_eq!(group(&mut c, FIRST).await, first, "taken in once");

    let levels = group(&mut c, LEVELS).await;
    let reached: Vec<u32> = (60_070_001..=60_070_011).collect();
    assert_eq!(finished(&levels), reached, "levels 2 to 12");
    let r = claim(&mut c, 60_070_011).await;
    assert_eq!(
        (r.status, gained(&r.rewards)),
        (OK, vec![(STARSTONES, 150)])
    );

    let breaks = group(&mut c, BREAKS).await;
    let want = [1, 2, 2, 2, 2, 2].into_iter().enumerate();
    let want: Vec<_> = want.map(|(i, n)| (60_080_011 + i as u32, n)).collect();
    assert_eq!(counts(&breaks.achieve_lst), want);
    let garden = counts(&group(&mut c, GARDEN).await.achieve_lst);
    let crystals = [(60_030_031, 100), (60_030_032, 110), (60_030_033, 110)];
    assert!(crystals.iter().all(|c| garden.contains(c)), "{garden:?}");
    let behaim = group(&mut c, 60_040_000).await;
    let has = counts(&behaim.achieve_lst);
    let want = [
        (60_040_021, 4),
        (60_040_022, 5),
        (60_040_091, 8),
        (60_040_092, 8),
    ];
    assert!(want.iter().all(|w| has.contains(w)), "{has:?}");
}

/// Deeds count as they are done and the client hears of the goals they move, those already at
/// their target no more; an imported account goes on from its count.
#[tokio::test]
async fn deeds_count_and_are_told() {
    let (srv, players) = server_with(&["new", "veteran"], |db, p| {
        counted(db, p[1].player_id, 60_020_000, &[(FELL_100, 99)]);
        counted(db, p[1].player_id, FIRST, &[(FELL_ONCE, 1)]);
    })
    .await;
    let falls = |character_id| pb::CharacterDeadReq { character_id };
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&falls(CHAR)).await;
    assert_eq!(
        told(&mut c, FELL_100).await,
        [(FELL_ONCE, 1), (FELL_100, 1)]
    );
    c.send(&falls(CHAR)).await;
    c.send(&falls(SECOND)).await;
    assert_eq!(
        told(&mut c, FELL_100).await,
        [(FELL_100, 2)],
        "fallen counts once"
    );
    let first = group(&mut c, FIRST).await;
    assert!(finished(&first).contains(&FELL_ONCE));
    assert_eq!(claim(&mut c, FELL_ONCE).await.status, OK);

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    c.send(&falls(CHAR)).await;
    assert_eq!(told(&mut c, FELL_100).await, [(FELL_100, 100)]);
    assert_eq!(finished(&group(&mut c, 60_020_000).await), [FELL_100]);
    c.send(&falls(SECOND)).await;
    let more = try_named(&mut c, "AchieveNotice", 200).await;
    assert!(more.is_none(), "both at their target");
}

/// A crystal found in a field counts on that field's goals; a level gained on the levels'.
#[tokio::test]
async fn finds_and_levels_count_at_once() {
    let (srv, players) = server_with(&["a"], |db, p| {
        db.set_level_exp(p[0].player_id, 1, 0).unwrap();
        found_before(db, p[0].player_id, 1, 8, 10_801_002..10_801_004);
        queue_items(db, "EXP", "1:900");
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mail = mail_titled(&mut c, "EXP").await;
    c.send(&pb::OperateMailsReq {
        operate_type: pb::MailOperateType::Claim as i32,
        mail_id: mail.mail_id,
    })
    .await;
    // 375 to level 2, 500 to level 3.
    let levels = told(&mut c, 60_070_001).await;
    let book = levels.iter().filter(|a| a.0 / 10_000 == LEVELS / 10_000);
    let first: Vec<_> = book.take(3).copied().collect();
    let want = [(60_070_001, 2), (60_070_002, 3), (60_070_003, 3)];
    assert_eq!(first, want);

    enter_field(&mut c).await;
    c.send(&pb::CollectingReq {
        item_id: 10_801_001,
    })
    .await;
    let crystals = told(&mut c, 60_030_031).await;
    let want = [(60_030_031, 3), (60_030_032, 3), (60_030_033, 3)];
    assert!(want.iter().all(|w| crystals.contains(w)), "{crystals:?}");
}

/// Each piece dismantled counts, and each dish that fails.
#[tokio::test]
async fn dismantling_and_failed_dishes_count() {
    const DISMANTLED: u32 = 60_010_091;
    const FAILED: [u32; 3] = [60_020_051, 60_020_052, 60_020_053];
    const WEAPON: u32 = 1_000_001;
    let (srv, players) = server_with(&["a"], |db, p| {
        let id = p[0].player_id;
        dismantle::put(db, id, 501, dismantle::piece(WEAPON, 1));
        dismantle::put(db, id, 502, dismantle::piece(WEAPON, 1));
        give(db, id, GOLD, 1000);
        let cook = pb::LifeBaseInfo {
            life_type: pb::LifeType::Cooking as i32,
            level: 2,
            ..Default::default()
        };
        let cook = cook.encode_to_vec();
        let kind = pb::LifeType::Cooking as i64;
        db.put_record(id, System::Life, 0, kind, &cook).unwrap();
        give(db, id, 11, 1000);
        for (item, n) in [
            (5_011_005, 4),
            (5_011_006, 5),
            (5_011_015, 6),
            (5_011_022, 3),
        ] {
            give(db, id, item, n * 80);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::EquipDisassembleReq {
        weapon_ids: vec![501, 502],
        ..Default::default()
    })
    .await;
    let names: Vec<_> = c.recv(3).await.iter().map(|f| f.name).collect();
    let order = ["EquipDisassembleRsp", "PackNotice", "AchieveNotice"];
    assert_eq!(names, order, "the goals once, after the bag's");
    let first = counts(&group(&mut c, FIRST).await.achieve_lst);
    assert!(first.contains(&(DISMANTLED, 2)), "{first:?}");
    // Its chance is 0.8: 80 tries without a failure come once in 56 million runs.
    for _ in 0..80 {
        let dish = pb::CookingFoodReq {
            food_id: 5_013_014,
            ..Default::default()
        };
        let r: pb::CookingFoodRsp = ask(&mut c, &dish).await;
        assert_eq!(r.status, OK);
        if !r.life_common_result.unwrap().is_success {
            break;
        }
    }
    let cooked = counts(&group(&mut c, 60_020_000).await.achieve_lst);
    assert!(
        FAILED.iter().all(|&g| cooked.contains(&(g, 1))),
        "{cooked:?}"
    );
}
