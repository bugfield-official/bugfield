//! Life skills over the gate, with the request bodies the client sends and the statuses and
//! shapes of the replies.

use bugfield::game::life::{BASE, CONDITIONS, SKILLS};
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, Frame, LOOSE_QUEST, game_data, give, login, login_main, next_named, server,
    server_with, try_named,
};

/// Gold (level ups, skills) and the crafting coin every recipe costs (NeedItemID 11).
const GOLD: u32 = 101;
const COIN: u32 = 11;
/// Starstones: what finishing a study now costs (ClearCDByItemConfig "102:5").
const STARSTONES: u32 = 102;
const RHOMBITES: u32 = 108;

fn put(db: &Db, pid: u32, kind: i64, t: LifeType, msg: &impl Message) {
    db.put_record(pid, System::Life, kind, t as i64, &msg.encode_to_vec())
        .unwrap();
}

fn base(db: &Db, pid: u32, t: LifeType, level: u32, proficiency: u32) {
    let info = pb::LifeBaseInfo {
        life_type: t as i32,
        level,
        proficiency_value: proficiency,
    };
    put(db, pid, BASE, t, &info);
}

/// The frames up to and including the reply `name` (notices in between, in order).
async fn until(c: &mut Client, name: &str) -> Vec<Frame> {
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == name && f.head.packet_id.is_some();
        got.push(f);
        if done {
            return got;
        }
    }
}

fn proficiency(frames: &[Frame]) -> Option<u32> {
    let f = frames.iter().find(|f| f.name == "LifeProficiencyNotice")?;
    Some(
        f.msg::<pb::LifeProficiencyNotice>()
            .life_proficiency
            .unwrap()
            .proficiency_value,
    )
}

fn result_ids(r: &pb::LifeCommonResult) -> Vec<u32> {
    r.result_items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| m.item_id)
        .collect()
}

async fn info(c: &mut Client, t: LifeType) -> pb::GetLifeInfoRsp {
    c.send(&pb::GetLifeInfoReq {
        life_type: t as i32,
    })
    .await;
    until(c, "GetLifeInfoRsp").await.pop().unwrap().msg()
}

#[tokio::test]
async fn requests_naming_nothing_are_refused() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // Every life request sent empty.
    c.send(&pb::GetOneTypeLifePictorialBookCountReq::default())
        .await;
    let r: pb::GetOneTypeLifePictorialBookCountRsp =
        until(&mut c, "GetOneTypeLifePictorialBookCountRsp")
            .await
            .pop()
            .unwrap()
            .msg();
    assert_eq!(r.status, Status::BadReq as i32);
    c.send(&pb::GetLifeInfoReq::default()).await;
    let r: pb::GetLifeInfoRsp = until(&mut c, "GetLifeInfoRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::BadReq as i32);
    c.send(&pb::GetLifeAchievementRewardReq::default()).await;
    let r: pb::GetLifeAchievementRewardRsp = until(&mut c, "GetLifeAchievementRewardRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::BadReq as i32);
    c.send(&pb::LifeLeveUpReq::default()).await;
    let r: pb::LifeLeveUpRsp = until(&mut c, "LifeLeveUpRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::CfgNotFound as i32);
    c.send(&pb::LifeSkillLevelUpReq::default()).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::CfgNotFound as i32);
    // Ids 1..3 and empty bodies: CFG_NOT_FOUND for every crafting request.
    for id in [0, 1, 2, 3] {
        c.send(&pb::CookingFoodReq {
            food_id: id,
            ..Default::default()
        })
        .await;
        let r: pb::CookingFoodRsp = until(&mut c, "CookingFoodRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::CfgNotFound as i32, "food {id}");
        c.send(&pb::MakePropReq { make_id: id }).await;
        let r: pb::MakePropRsp = until(&mut c, "MakePropRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::CfgNotFound as i32, "make {id}");
        c.send(&pb::HandicraftReq { handicraft_id: id }).await;
        let r: pb::HandicraftRsp = until(&mut c, "HandicraftRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::CfgNotFound as i32, "handicraft {id}");
        c.send(&pb::SewingReq { sewing_id: id }).await;
        let r: pb::SewingRsp = until(&mut c, "SewingRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::CfgNotFound as i32, "sewing {id}");
    }
}

#[tokio::test]
async fn a_new_player_is_level_one_in_every_skill() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for t in [
        LifeType::Cooking,
        LifeType::Fishing,
        LifeType::Making,
        LifeType::Handicraft,
        LifeType::Sewing,
        LifeType::Gathering,
    ] {
        let r = info(&mut c, t).await;
        assert_eq!(r.status, Status::Ok as i32);
        let b = r.life_base_info.unwrap();
        assert_eq!(
            (b.life_type, b.level, b.proficiency_value),
            (t as i32, 1, 0)
        );
        // Each type in all three parts, a part empty but present.
        assert_eq!(r.life_skill.unwrap().life_type, t as i32);
        assert_eq!(r.life_achieve.unwrap().life_type, t as i32);
    }
}

#[tokio::test]
async fn level_ups_need_the_levels_proficiency_and_gathering_has_one_level() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Cooking, 2, 1800); // ProficiencyNotEnough
        base(db, pid, LifeType::Fishing, 1, 10_000); // OK, level 2
        give(db, pid, GOLD, 5000);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let level_up = |t: LifeType| pb::LifeLeveUpReq {
        life_type: t as i32,
    };
    let ask = async |c: &mut Client, t| {
        c.send(&level_up(t)).await;
        until(c, "LifeLeveUpRsp")
            .await
            .pop()
            .unwrap()
            .msg::<pb::LifeLeveUpRsp>()
    };
    let r = ask(&mut c, LifeType::Cooking).await;
    assert_eq!(r.status, Status::ProficiencyNotEnough as i32);
    let r = ask(&mut c, LifeType::Fishing).await;
    assert_eq!(r.status, Status::Ok as i32);
    let b = r.life_base_info.unwrap();
    assert_eq!(
        (b.life_type, b.level, b.proficiency_value),
        (LifeType::Fishing as i32, 2, 0),
        "lifeType and level, no proficiency"
    );
    let r = ask(&mut c, LifeType::Gathering).await;
    assert_eq!(r.status, Status::LifeMaxLv as i32);
    let r = info(&mut c, LifeType::Fishing).await;
    assert_eq!(r.life_base_info.unwrap().level, 2, "kept");
}

#[tokio::test]
async fn cooking_pays_the_levels_quests_proficiency_before_the_reply() {
    // Cooking level 2 at 1400 proficiency: CookingFoodReq{5013014} brings a notice of 1600, then
    // the reply with the dish. The cook-ok condition (100110201, 200 a time) was counted 7 times
    // before.
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Cooking, 2, 1400);
        let done = pb::LifeAchieve {
            life_type: LifeType::Cooking as i32,
            life_achieve: vec![pb::Achieve {
                achieve_id: 100_110_201,
                count: 7,
            }],
            ..Default::default()
        };
        put(db, pid, CONDITIONS, LifeType::Cooking, &done);
        give(db, pid, COIN, 1000);
        for (item, n) in [
            (5_011_005, 4),
            (5_011_006, 5),
            (5_011_015, 6),
            (5_011_022, 3),
        ] {
            give(db, pid, item, n * 40);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // Its chance is 0.8: a failure pays cook-fail's 100 (100110202), a success cook-ok's 200.
    let mut want = 1400;
    for _ in 0..40 {
        c.send(&pb::CookingFoodReq {
            food_id: 5_013_014,
            ..Default::default()
        })
        .await;
        let frames = until(&mut c, "CookingFoodRsp").await;
        let r = frames.last().unwrap().msg::<pb::CookingFoodRsp>();
        assert_eq!(r.status, Status::Ok as i32);
        let result = r.life_common_result.unwrap();
        assert_eq!(result.life_type, LifeType::Cooking as i32);
        want += if result.is_success { 200 } else { 100 };
        assert_eq!(proficiency(&frames), Some(want), "notice before the reply");
        if result.is_success {
            assert_eq!(result_ids(&result), [5_013_014]);
            let r = info(&mut c, LifeType::Cooking).await;
            assert_eq!(r.life_base_info.unwrap().proficiency_value, want);
            let counts = r.life_achieve.unwrap().life_achieve;
            let ok = counts.iter().find(|a| a.achieve_id == 100_110_201).unwrap();
            assert_eq!(ok.count, 8);
            c.send(&pb::GetOneTypeLifePictorialBookCountReq {
                life_type: LifeType::Cooking as i32,
            })
            .await;
            let book: pb::GetOneTypeLifePictorialBookCountRsp =
                until(&mut c, "GetOneTypeLifePictorialBookCountRsp")
                    .await
                    .pop()
                    .unwrap()
                    .msg();
            assert_eq!(
                book.life_achieve_count_lst,
                [pb::LifeAchieveCount {
                    id: 5_013_014,
                    count: 1
                }]
            );
            return;
        }
        assert!(result.result_items.is_empty(), "a failure gives nothing");
    }
    panic!("40 tries at 0.8 never succeeded");
}

#[tokio::test]
async fn crafting_takes_its_cost_and_ingredients() {
    // HandicraftReq{2001000010} makes the catcher 200100001 (the recipe id is not the item's);
    // SuccessfulProbability is 1.0.
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        give(db, pid, COIN, 10);
        for item in [20_200_001, 20_300_001, 3002, 3003] {
            give(db, pid, item, 1);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let craft = pb::HandicraftReq {
        handicraft_id: 2_001_000_010,
    };
    c.send(&craft).await;
    let frames = until(&mut c, "HandicraftRsp").await;
    let r = frames.last().unwrap().msg::<pb::HandicraftRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let result = r.life_common_result.unwrap();
    assert!(result.is_success);
    assert_eq!(result_ids(&result), [200_100_001]);
    // Handicraft level 1: success (100510102) pays 200; the catcher is no processed material.
    assert_eq!(proficiency(&frames), Some(200));
    // The bag notice follows the reply.
    assert_eq!(c.recv_one().await.name, "PackNotice");

    c.send(&craft).await;
    let r: pb::HandicraftRsp = until(&mut c, "HandicraftRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::ItemNotEnough as i32, "all used up");
}

#[tokio::test]
async fn a_copy_opens_only_with_its_thing() {
    // MakeProp 5042604 (NeedFormulaItemID 5042604): the player has the decoration.
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 8, 0);
        give(db, pid, COIN, 500);
        give(db, pid, 20_500_002, 40);
        give(db, pid, 5_052_005, 80);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::MakePropReq { make_id: 5_042_604 }).await;
    let r: pb::MakePropRsp = until(&mut c, "MakePropRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::ItemNotEnough as i32);
}

/// A Crumble Block's recipe opens with the first one had, and its handbook prizes count those
/// made: ten given are none.
#[tokio::test]
async fn a_crumble_blocks_prizes_count_only_the_made() {
    const BLUE: u32 = 5_049_007;
    const FIRST_PRIZE: u32 = 80_220_071;
    let (srv, players) = server_with(&["has", "never"], |db, rows| {
        for r in rows {
            base(db, r.player_id, LifeType::Making, 1, 0);
            give(db, r.player_id, COIN, 50 * 20);
            give(db, r.player_id, 20_200_002, 5 * 20);
        }
        give(db, rows[0].player_id, BLUE, 10);
    })
    .await;
    let make = pb::MakePropReq { make_id: BLUE };
    let (mut never, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    never.send(&make).await;
    let r: pb::MakePropRsp = (until(&mut never, "MakePropRsp").await.pop().unwrap()).msg();
    assert_eq!(r.status, Status::ItemNotEnough as i32, "never had one");

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let claim = pb::GetLifeAchievementRewardReq {
        achieve_id: FIRST_PRIZE,
        life_type: LifeType::Making as i32,
    };
    let mut made = false;
    for _ in 0..20 {
        c.send(&claim).await;
        let name = "GetLifeAchievementRewardRsp";
        let r: pb::GetLifeAchievementRewardRsp = until(&mut c, name).await.pop().unwrap().msg();
        if made {
            assert_eq!(r.status, Status::Ok as i32);
            return;
        }
        assert_eq!(r.status, Status::BadReq as i32, "ten given, none made");
        c.send(&make).await;
        let r: pb::MakePropRsp = until(&mut c, "MakePropRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::Ok as i32);
        made = r.life_common_result.unwrap().is_success;
    }
    panic!("20 tries at 0.9");
}

#[tokio::test]
async fn making_then_the_handbook_reward_then_a_skill() {
    // In this order, from Making level 8 at 0 proficiency: MakePropReq{5042604} brings a notice of
    // 200 (make-ok 100410801) and the decoration; GetLifeAchievementRewardReq{150426041, Making}
    // brings the items and every finished unrewarded id; LifeSkillLevelUpReq{Making, 34100} gives
    // lv 2 with startStudyTime = now.
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 8, 0);
        give(db, pid, 5_042_604, 1);
        give(db, pid, COIN, 50 * 20);
        give(db, pid, 20_500_002, 2 * 20);
        give(db, pid, 5_052_005, 4 * 20);
        give(db, pid, GOLD, 100_000);
        give(db, pid, STARSTONES, 1000);
        give(db, pid, 5_000_010, 3); // MakeNeedItem of 34100 level 2
        let skills = pb::LifeSkill {
            life_type: LifeType::Making as i32,
            life_skill_info: vec![learned(34_100, 1), learned(34_500, 1)],
        };
        put(db, pid, SKILLS, LifeType::Making, &skills);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let claim = pb::GetLifeAchievementRewardReq {
        achieve_id: 150_426_041,
        life_type: LifeType::Making as i32,
    };
    c.send(&claim).await;
    let r: pb::GetLifeAchievementRewardRsp = until(&mut c, "GetLifeAchievementRewardRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::BadReq as i32, "nothing made yet");

    let mut made = false;
    let mut want = 0;
    for _ in 0..20 {
        c.send(&pb::MakePropReq { make_id: 5_042_604 }).await;
        let frames = until(&mut c, "MakePropRsp").await;
        let r = frames.last().unwrap().msg::<pb::MakePropRsp>();
        assert_eq!(r.status, Status::Ok as i32);
        let result = r.life_common_result.unwrap();
        if result.is_success {
            want += 200;
            assert_eq!(proficiency(&frames), Some(want));
            assert_eq!(result_ids(&result), [5_042_604]);
            made = true;
            break;
        }
        assert_eq!(proficiency(&frames), None, "making has no fail condition");
    }
    assert!(made, "20 tries at 0.9");

    c.send(&claim).await;
    let r: pb::GetLifeAchievementRewardRsp = until(&mut c, "GetLifeAchievementRewardRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(r.rewarded_achieve_ids, [150_426_041], "made once: only 041");
    assert!(!r.items.is_empty());
    let starstones = 1000 + count_of(&r.items, STARSTONES).unwrap_or(0);
    c.send(&claim).await;
    let r: pb::GetLifeAchievementRewardRsp = until(&mut c, "GetLifeAchievementRewardRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::BadReq as i32, "paid once");

    let study = |skill_id| pb::LifeSkillLevelUpReq {
        life_type: LifeType::Making as i32,
        skill_id,
        ..Default::default()
    };
    c.send(&study(34_100)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::Ok as i32);
    let s = r.life_skills.unwrap();
    assert_eq!(s.life_type, LifeType::Making as i32);
    let info = only(&s);
    assert_eq!(info.skill_id, 34_100);
    let now = bugfield::log::unix_now();
    assert_eq!(info.lv, 1, "shown at the level below while studied");
    assert!(
        (now - 5..=now).contains(&info.start_study_time),
        "studied from now: {}",
        info.start_study_time
    );
    // The same skill again while it is studied: CantLearningTwoSkill.
    c.send(&study(34_100)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::CantLearningTwoSkill as i32);
    let force = |skill_id| pb::LifeSkillLevelUpReq {
        life_type: LifeType::Making as i32,
        skill_id,
        is_force_study: true,
    };
    // A skill not being studied: BAD_REQ, echoing is_force_study.
    c.send(&force(34_200)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!((r.status, r.is_force_study), (Status::BadReq as i32, true));
    // The study is finished now for 5 Starstones per minute left (level 2: 3600 s, so 300): the
    // level is done and its stat item given (34100: ATK +5), then comes the bag notice.
    c.send(&force(34_100)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!((r.status, r.is_force_study), (Status::Ok as i32, true));
    let info = only(&r.life_skills.unwrap());
    assert_eq!(
        (info.skill_id, info.lv, info.start_study_time),
        (34_100, 2, -1)
    );
    let given: Vec<u32> = r
        .items
        .iter()
        .filter_map(|i| i.main_item.as_ref().map(|m| m.item_id))
        .collect();
    assert_eq!(given, [130_100_105]);
    let bag = c.recv_one().await;
    assert_eq!(bag.name, "PackNotice");
    let bag: pb::PackNotice = bag.msg();
    assert_eq!(count_of(&bag.items, STARSTONES), Some(starstones - 300));
    // Another study starts; while it runs no other can.
    c.send(&study(34_200)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::Ok as i32);
    c.send(&study(34_100)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::CantLearningTwoSkill as i32);
    c.send(&study(1)).await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::PlayerLifeSkillNotExist as i32);
}

/// A skill learned up to `lv`, its study done.
fn learned(skill_id: u32, lv: u32) -> pb::SingleLifeSkillInfo {
    pb::SingleLifeSkillInfo {
        skill_id,
        lv,
        start_study_time: -1,
    }
}

/// The one skill a level-up's reply or notice lists: only the skill it changed (the client opens
/// a dialog for each skill listed).
fn only(s: &pb::LifeSkill) -> pb::SingleLifeSkillInfo {
    match s.life_skill_info[..] {
        [info] => info,
        ref all => panic!("one skill, not {all:?}"),
    }
}

/// An item's count in a reply's or bag notice's items (a bag notice: its new total).
fn count_of(items: &[pb::ItemDetail], item: u32) -> Option<i64> {
    items
        .iter()
        .filter_map(|i| i.main_item.as_ref())
        .find(|m| m.item_id == item)
        .and_then(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some(b.num),
            _ => None,
        })
}

#[tokio::test]
async fn a_study_ended_while_offline_is_paid_after_main_data() {
    // Make 34300 level 3 (2 h) studied from 10 h ago: LifeSkillLevelUpNotice{done, DEF +5},
    // then the bag notice.
    let started = bugfield::log::unix_now() - 10 * 3600;
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 3, 0);
        let skills = pb::LifeSkill {
            life_type: LifeType::Making as i32,
            life_skill_info: vec![
                pb::SingleLifeSkillInfo {
                    skill_id: 34_300,
                    lv: 3,
                    start_study_time: started,
                },
                learned(34_100, 3),
            ],
        };
        put(db, pid, SKILLS, LifeType::Making, &skills);
    })
    .await;
    let (mut c, notices) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut frames: std::collections::VecDeque<Frame> = notices.into();
    let mut after = Vec::new();
    while after.len() < 2 {
        let f = match frames.pop_front() {
            Some(f) => f,
            None => c.recv_one().await,
        };
        if f.name == "LifeSkillLevelUpNotice" || !after.is_empty() {
            after.push(f);
        }
    }
    let done = after[0].msg::<pb::LifeSkillLevelUpNotice>();
    let skill = only(&done.life_skills[0]);
    assert_eq!(
        (skill.skill_id, skill.lv, skill.start_study_time),
        (34_300, 3, -1)
    );
    let given: Vec<u32> = done
        .items
        .iter()
        .filter_map(|i| i.main_item.as_ref().map(|m| m.item_id))
        .collect();
    assert_eq!(given, [130_100_205]);
    assert_eq!(after[1].name, "PackNotice", "the bag after");
    let bag: pb::PackNotice = after[1].msg();
    assert_eq!(count_of(&bag.items, 130_100_205), Some(1));
    let shown = info(&mut c, LifeType::Making).await.life_skill.unwrap();
    assert_eq!(shown.life_skill_info[0].start_study_time, -1, "stored done");
}

/// Finishing a study now with too few Starstones: all of them and Rhombites for the rest, one
/// each, as the client offers (a player with 301 of 1199 is not refused).
#[tokio::test]
async fn too_few_starstones_are_made_up_with_rhombites() {
    // Make 34300 level 3 (2 h) studied for 1 h: 60 minutes left at 5 Starstones = 300.
    let started = bugfield::log::unix_now() - 3600;
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 3, 0);
        give(db, pid, STARSTONES, 100);
        give(db, pid, RHOMBITES, 1000);
        let skills = pb::LifeSkill {
            life_type: LifeType::Making as i32,
            life_skill_info: vec![pb::SingleLifeSkillInfo {
                skill_id: 34_300,
                lv: 3,
                start_study_time: started,
            }],
        };
        put(db, pid, SKILLS, LifeType::Making, &skills);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::LifeSkillLevelUpReq {
        life_type: LifeType::Making as i32,
        skill_id: 34_300,
        is_force_study: true,
    })
    .await;
    let r: pb::LifeSkillLevelUpRsp = until(&mut c, "LifeSkillLevelUpRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!((r.status, r.is_force_study), (Status::Ok as i32, true));
    let bag: pb::PackNotice = c.recv_one().await.msg();
    assert_eq!(
        (
            count_of(&bag.items, STARSTONES),
            count_of(&bag.items, RHOMBITES)
        ),
        (Some(0), Some(800))
    );
}

/// Story quest 100086 ("cook once": condition 11000861, CookingNum 168, no Param) finishes on
/// a dish cooked and starts 100087 (CookingFoodReq{5013007}: coin 10, 5012011 x4, 5011001 x6,
/// 5011018 x5). A failed cook makes no dish and moves nothing.
#[tokio::test]
async fn a_dish_cooked_does_the_story_cooking_quest() {
    const COOK_ONCE: u32 = 100_086;
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Cooking, 10, 0);
        let q = pb::Quest {
            quest_id: COOK_ONCE,
            conditions: vec![pb::Condition {
                condition_id: 11_000_861,
                status: pb::QuestStatus::InProgress as i32,
                ..Default::default()
            }],
            status: pb::QuestStatus::InProgress as i32,
            bonus_times: 1,
            ..Default::default()
        };
        db.put_record(pid, System::Quests, 0, COOK_ONCE.into(), &q.encode_to_vec())
            .unwrap();
        give(db, pid, COIN, 1000);
        for (item, n) in [(5_012_011, 4), (5_011_001, 6), (5_011_018, 5)] {
            give(db, pid, item, n * 40);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    for _ in 0..40 {
        c.send(&pb::CookingFoodReq {
            food_id: 5_013_007,
            ..Default::default()
        })
        .await;
        let frames = until(&mut c, "CookingFoodRsp").await;
        let r = frames.last().unwrap().msg::<pb::CookingFoodRsp>();
        assert_eq!(r.status, Status::Ok as i32);
        if !r.life_common_result.unwrap().is_success {
            assert!(
                !frames.iter().any(|f| f.name == "QuestNotice"),
                "a failed cook moves no quest"
            );
            continue;
        }
        let quests = loop {
            let f = c.recv_one().await;
            if f.name == "QuestNotice" {
                break f.msg::<pb::QuestNotice>().quests;
            }
        };
        let status = |id| quests.iter().find(|q| q.quest_id == id).map(|q| q.status);
        assert_eq!(status(COOK_ONCE), Some(pb::QuestStatus::Finish as i32));
        assert_eq!(status(100_087), Some(pb::QuestStatus::InProgress as i32));
        return;
    }
    panic!("40 tries never cooked a dish");
}

/// The quests a request moved: those in QuestNotices up to the reply of a request sent after
/// it (answered after everything queued before it).
async fn quests_moved(c: &mut Client) -> Vec<(u32, i32)> {
    c.send(&pb::PlayerVitalityReq {}).await;
    let mut v: Vec<_> = until(c, "PlayerVitalityRsp")
        .await
        .iter()
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .map(|q| (q.quest_id, q.status))
        .collect();
    v.sort();
    v
}

/// The story's "cook once" (CookingNum, no Param) counts any recipe cooked, a processed
/// ingredient too (5012001), and nothing else: eating a dish or a failed cook does not move it.
#[tokio::test]
async fn only_cooking_counts_for_the_story_cooking_step() {
    const COOK_ONCE: u32 = 100_086;
    let r = &game_data().life.skill(LifeType::Cooking).unwrap().recipes[&5_012_001];
    let (srv, players) = server_with(&["a"], move |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Cooking, 30, 0);
        let q = pb::Quest {
            quest_id: COOK_ONCE,
            conditions: vec![pb::Condition {
                condition_id: 11_000_861,
                status: pb::QuestStatus::InProgress as i32,
                ..Default::default()
            }],
            status: pb::QuestStatus::InProgress as i32,
            bonus_times: 1,
            ..Default::default()
        };
        db.put_record(pid, System::Quests, 0, COOK_ONCE.into(), &q.encode_to_vec())
            .unwrap();
        give(db, pid, COIN, 10_000);
        give(db, pid, 5_013_007, 1); // A dish to eat
        for &(item, n) in r.cost.iter().chain(r.ingredients.iter()) {
            give(db, pid, item, n * 40);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    c.send(&pb::ItemUseReq {
        item_id: 5_013_007,
        num: 1,
        ..Default::default()
    })
    .await;
    let r: pb::ItemUseRsp = until(&mut c, "ItemUseRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::Ok as i32, "eaten");
    assert_eq!(quests_moved(&mut c).await, [], "eating is not cooking");

    for _ in 0..40 {
        c.send(&pb::CookingFoodReq {
            food_id: 5_012_001,
            ..Default::default()
        })
        .await;
        let r: pb::CookingFoodRsp = until(&mut c, "CookingFoodRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::Ok as i32);
        let moved = quests_moved(&mut c).await;
        if !r.life_common_result.unwrap().is_success {
            assert_eq!(moved, [], "a failed cook");
            continue;
        }
        assert_eq!(
            moved,
            [
                (COOK_ONCE, pb::QuestStatus::Finish as i32),
                (100_087, pb::QuestStatus::InProgress as i32)
            ],
            "done at once (immediate reward), the story's next step started"
        );
        return;
    }
    panic!("40 cooks never made one");
}

/// Making level 8's quests: a decoration made, the Eco Chair, the Eco Picnic Mat and the Seaside
/// Table made (Make.json MakeLevelAchieve).
const MADE_ANY: u32 = 100_410_801;
const LEVEL_8: [u32; 4] = [MADE_ANY, 100_410_802, 100_410_803, 100_410_804];
/// A decoration that is none of those three (its recipe opens with the decoration had).
const DECORATION: u32 = 5_042_604;

/// The counts of a skill's conditions, as kept.
fn counts(db: &Db, pid: u32, t: LifeType, counts: &[(u32, u64)]) {
    let record = pb::LifeAchieve {
        life_type: t as i32,
        life_achieve: (counts.iter())
            .map(|&(achieve_id, count)| pb::Achieve { achieve_id, count })
            .collect(),
        ..Default::default()
    };
    put(db, pid, CONDITIONS, t, &record);
}

/// What a decoration costs, `times` over, and the decoration that opens its recipe.
fn decorations(db: &Db, pid: u32, times: i64) {
    give(db, pid, DECORATION, 1);
    give(db, pid, COIN, 50 * times);
    give(db, pid, 20_500_002, 2 * times);
    give(db, pid, 5_052_005, 4 * times);
}

/// The level quests in a list: condition -> (status, completions, the condition's progress).
fn level_quests(quests: &[pb::Quest], of: &[u32]) -> Vec<(u32, i32, u32, u32)> {
    let mut found: Vec<_> = (quests.iter())
        .filter(|q| q.quest_id == 0 && q.activity_id == 0)
        .filter_map(|q| {
            let c = q.conditions.first()?;
            of.contains(&c.condition_id).then_some((
                c.condition_id,
                q.status,
                q.complete_count,
                c.progress,
            ))
        })
        .collect();
    found.sort();
    found
}

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

/// Makes the decoration until one comes out; the frames from the request to its reply and the
/// QuestNotice after it, if one comes.
async fn make_one(c: &mut Client) -> (Vec<Frame>, Option<pb::QuestNotice>) {
    for _ in 0..20 {
        c.send(&pb::MakePropReq {
            make_id: DECORATION,
        })
        .await;
        let frames = until(c, "MakePropRsp").await;
        let r = frames.last().unwrap().msg::<pb::MakePropRsp>();
        assert_eq!(r.status, Status::Ok as i32);
        if r.life_common_result.unwrap().is_success {
            let notice = try_named(c, "QuestNotice", 300).await;
            return (frames, notice.map(|f| f.msg()));
        }
    }
    panic!("20 tries at 0.9");
}

/// The level quests are in main data's quest list with their completions, an import's stale
/// entry replaced; each completion goes out in a QuestNotice after the reply, the others
/// unchanged and not in it; and a new login shows the new count.
#[tokio::test]
async fn level_quests_show_their_completions_at_login_and_after_each_one() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 8, 600);
        counts(
            db,
            pid,
            LifeType::Making,
            &[(MADE_ANY, 3), (100_410_802, 1)],
        );
        let stale = pb::Quest {
            conditions: vec![pb::Condition {
                condition_id: MADE_ANY,
                status: IN_PROGRESS,
                ..Default::default()
            }],
            status: IN_PROGRESS,
            bonus_times: 1,
            ..Default::default()
        };
        let key = i64::from(MADE_ANY);
        (db.put_record(
            pid,
            System::Quests,
            LOOSE_QUEST,
            key,
            &stale.encode_to_vec(),
        ))
        .unwrap();
        decorations(db, pid, 20);
    })
    .await;
    let (me, token) = &players[0];
    let (mut c, main, _) = login_main(srv.gate, me, token).await;
    let listed = main.quest_detail.unwrap().quests;
    assert_eq!(
        level_quests(&listed, &LEVEL_8),
        [
            (MADE_ANY, IN_PROGRESS, 3, 0),
            (100_410_802, IN_PROGRESS, 1, 0),
            (100_410_803, IN_PROGRESS, 0, 0),
            (100_410_804, IN_PROGRESS, 0, 0),
        ]
    );
    let once = |q: &&pb::Quest| {
        q.conditions
            .first()
            .is_some_and(|c| c.condition_id == MADE_ANY)
    };
    assert_eq!(
        listed.iter().filter(once).count(),
        1,
        "the import's entry is replaced"
    );

    let (frames, notice) = make_one(&mut c).await;
    assert_eq!(proficiency(&frames), Some(800));
    let notice = notice.expect("a QuestNotice after the reply");
    assert_eq!(
        level_quests(&notice.quests, &LEVEL_8),
        [(MADE_ANY, IN_PROGRESS, 4, 0)]
    );
    let (_, notice) = make_one(&mut c).await;
    let notice = notice.expect("a QuestNotice after the reply");
    assert_eq!(
        level_quests(&notice.quests, &LEVEL_8),
        [(MADE_ANY, IN_PROGRESS, 5, 0)]
    );

    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    let listed = main.quest_detail.unwrap().quests;
    assert_eq!(
        level_quests(&listed, &[MADE_ANY]),
        [(MADE_ANY, IN_PROGRESS, 5, 0)]
    );
}

/// The completion that reaches the limit pays and shows Finish (progress 1); one more pays
/// nothing and tells nothing.
#[tokio::test]
async fn a_level_quest_at_its_limit_is_finished_and_moves_no_more() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 8, 0);
        counts(db, pid, LifeType::Making, &[(MADE_ANY, 29)]);
        decorations(db, pid, 20);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (frames, notice) = make_one(&mut c).await;
    assert_eq!(proficiency(&frames), Some(200));
    let notice = notice.expect("a QuestNotice after the reply");
    assert_eq!(
        level_quests(&notice.quests, &LEVEL_8),
        [(MADE_ANY, FINISH, 30, 1)]
    );
    let (frames, notice) = make_one(&mut c).await;
    assert_eq!(proficiency(&frames), None);
    assert!(notice.is_none(), "{notice:?}");
}

/// A level up tells of the next level's quests, at none done, after its reply; the login
/// after lists those, and the last level's no more.
#[tokio::test]
async fn a_level_up_shows_the_next_levels_quests() {
    let making = game_data().life.skill(LifeType::Making).unwrap();
    let level_8 = making.level(8).unwrap();
    let level_9: Vec<u32> = (making.level(9).unwrap().quests.iter())
        .map(|q| q.condition)
        .collect();
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        base(db, pid, LifeType::Making, 8, level_8.need);
        counts(db, pid, LifeType::Making, &[(MADE_ANY, 4)]);
        give(db, pid, GOLD, 1_000_000);
    })
    .await;
    let (me, token) = &players[0];
    let (mut c, _) = login(srv.gate, me, token).await;
    c.send(&pb::LifeLeveUpReq {
        life_type: LifeType::Making as i32,
    })
    .await;
    let r: pb::LifeLeveUpRsp = until(&mut c, "LifeLeveUpRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::Ok as i32);
    let notice: pb::QuestNotice = next_named(&mut c, "QuestNotice").await.msg();
    let fresh: Vec<_> = (level_9.iter())
        .map(|&id| (id, IN_PROGRESS, 0, 0))
        .collect();
    let mut want = fresh.clone();
    want.sort();
    assert_eq!(level_quests(&notice.quests, &level_9), want);

    drop(c);
    let (_c, main, _) = login_main(srv.gate, me, token).await;
    let listed = main.quest_detail.unwrap().quests;
    assert_eq!(level_quests(&listed, &level_9), want);
    assert_eq!(
        level_quests(&listed, &LEVEL_8),
        [],
        "the last level's are not listed"
    );
}

/// A new player lists level 1's quests of every skill that has them, none done.
#[tokio::test]
async fn a_new_player_lists_level_ones_quests() {
    let (srv, players) = server(&["a"]).await;
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let listed = main.quest_detail.unwrap().quests;
    for t in [
        LifeType::Cooking,
        LifeType::Fishing,
        LifeType::Making,
        LifeType::Handicraft,
        LifeType::Sewing,
    ] {
        let ids: Vec<u32> = (game_data()
            .life
            .skill(t)
            .unwrap()
            .level(1)
            .unwrap()
            .quests
            .iter())
        .map(|q| q.condition)
        .collect();
        assert!(!ids.is_empty(), "{t:?} has level 1 quests");
        let found = level_quests(&listed, &ids);
        assert_eq!(found.len(), ids.len(), "{t:?}");
        assert!(
            found.iter().all(|&(_, s, n, _)| (s, n) == (IN_PROGRESS, 0)),
            "{t:?}: {found:?}"
        );
    }
}
