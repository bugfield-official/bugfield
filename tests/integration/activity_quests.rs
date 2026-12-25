//! Event quests (game::activity_quests) on the tables' own event: 1001, the new player's seven
//! days (always running since 2025-11-06). Its quests are made at a player's first login and
//! counted by the requests the client sends for each task (bodies as the modules' own tests);
//! claims (a day's quests, a progress Index) and refusals. Stock test players have the quests
//! claimed already (common::event_quests_claimed); every test here starts without them.

use std::collections::BTreeMap;

use bugfield::game::periods::day_number;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{
    BATTLE_WEAPON_INSTANCE, CHAR, Client, Frame, SECOND, TestServer, UMBRELLA, claimed_quest,
    enter_field, game_data, game_day, give, give_armor, give_poster, held, login, login_main,
    next_named, no_event_quests, reply_named, server_with,
};

const EVENT: u32 = 1001;
/// The event's points: what its quests give and its progress rewards need.
const POINTS: u32 = 6001;
/// openTime 1762376400000 (2025-11-06 05:00 server time).
const OPENED: i64 = 1_762_376_400;

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

const GOLD: u32 = 101;
const STARSTONE: u32 = 102;
const FELINE_TOKEN: u32 = 109;
const VITALITY_POTION: u32 = 180;
const ENERGY_POTION: u32 = 170;

// Quests by what they ask (Achieve: kind [param] count).
/// 79 [20] 1: one character at level 20.
const LEVEL_20: u32 = 80_100_101;
/// 134 1: a level cap broken.
const BREAK_1: u32 = 80_100_102;
/// 128 1: the captain changed.
const CAPTAIN: u32 = 80_100_103;
/// 135 3: three characters in the team.
const TEAM_OF_3: u32 = 80_100_104;
/// 122 1: an armor piece put on.
const ARMOR_ON: u32 = 80_100_201;
/// 144 [2] 1: the umbrella changed.
const UMBRELLA_CHANGE: u32 = 80_100_209;
/// 134 2
const BREAK_2: u32 = 80_100_302;
/// 155 1: a poster put on.
const POSTER_1: u32 = 80_100_303;
/// 145 1: a weapon changed.
const WEAPON_CHANGE: u32 = 80_100_304;
/// 136 [101097] 1: chapter 1's last quest finished.
const CHAPTER_1: u32 = 80_100_305;
/// 146 1: stamina restored.
const STAMINA: u32 = 80_100_308;
/// 143 1: the player card's look changed.
const CARD_LOOK: u32 = 80_100_310;
/// 79 [30] 2
const LEVEL_30_TWICE: u32 = 80_100_401;
/// 120 [1] 2: two characters at star 1.
const STAR_1_TWICE: u32 = 80_100_404;
/// 153 [109] 1: a purchase paid with Feline Tokens.
const FELINE_PURCHASE: u32 = 80_100_406;
/// 118 1: a world puzzle won.
const PUZZLE: u32 = 80_100_107;
/// 155 3
const POSTER_3: u32 = 80_100_501;
/// 74 1: a chat expression.
const EMOJI: u32 = 80_100_507;
/// 147 1: energy restored.
const ENERGY: u32 = 80_100_508;
/// 156 1: another channel of the field.
const CHANNEL: u32 = 80_100_510;
/// 79 [40] 3
const LEVEL_40_THRICE: u32 = 80_100_601;
/// 157 3: ordinary skills levelled.
const SKILLS_3: u32 = 80_100_602;
/// 158 3: ultimates levelled.
const ULTIMATES_3: u32 = 80_100_603;

/// A server with one player who has no event quests yet (`more` sets up the rest).
async fn fresh_with(more: impl FnOnce(&Db, u32)) -> (TestServer, (PlayerRow, String)) {
    let (srv, players) = server_with(&["a"], move |db, rows| {
        no_event_quests(db, rows[0].player_id);
        more(db, rows[0].player_id);
    })
    .await;
    let player = players.into_iter().next().unwrap();
    (srv, player)
}

/// The frames up to and including the reply `name`.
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

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

/// The event's quests that moved since the last call, as achievement -> (progress, status), the
/// last state each was sent in.
async fn moved(c: &mut Client) -> BTreeMap<u32, (u32, i32)> {
    c.send(&pb::PlayerVitalityReq {}).await;
    (until(c, "PlayerVitalityRsp").await.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .filter(|q| q.activity_id == EVENT)
        .map(|q| {
            let c = &q.conditions[0];
            assert_eq!(q.quest_id, 0, "an event's quest is known by its activityId");
            assert_eq!(q.status, c.status, "the quest is its one condition");
            (c.condition_id, (c.progress, q.status))
        })
        .collect()
}

/// The event quests' first moves after a fresh login (all 70 made, the states counted).
async fn made(c: &mut Client) -> BTreeMap<u32, (u32, i32)> {
    let made = moved(c).await;
    assert_eq!(made.len(), 70, "every quest of the event");
    made
}

async fn claim(
    c: &mut Client,
    activity_id: u32,
    param: u32,
    is_progress: bool,
) -> pb::ActivityQuestRewardRsp {
    ask(
        c,
        &pb::ActivityQuestRewardReq {
            activity_id,
            param,
            is_progress,
        },
    )
    .await
}

fn amounts(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let mut v: Vec<_> = (items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect();
    v.sort();
    v
}

fn event_state(n: &pb::ActivityQuestDataNotice) -> pb::PlayerActivityQuest {
    // Watch Step's runs beside it for a while.
    let its: Vec<_> = n.info.iter().filter(|i| i.activity_id == EVENT).collect();
    assert_eq!(its.len(), 1, "the event once");
    its[0].clone()
}

fn the_event() -> &'static bugfield::gamedata::activity_quests::EventQuests {
    game_data().activity_quests.get(EVENT).unwrap()
}

/// The game days since the event opened, counting the first.
fn open_day() -> u32 {
    (game_day() - day_number(OPENED, 8 * 3600) + 1) as u32
}

fn character(db: &Db, pid: u32, character_id: u32, level: u32, star: u32) {
    let ch = pb::Character {
        character_id,
        level,
        max_level: level.max(20),
        star,
        ..Default::default()
    };
    db.put_character(pid, character_id, &ch.encode_to_vec())
        .unwrap();
}

#[test]
fn the_tables_event() {
    let e = the_event();
    assert_eq!(
        (e.opens, e.closes),
        (Some(OPENED), None),
        "its openTime, no end"
    );
    assert_eq!(e.quests.len(), 70);
    for day in 1..=7 {
        let n = e.quests.values().filter(|q| q.day == day).count();
        assert_eq!(n, 10, "day {day}");
    }
    let points: i64 = (e.quests.values())
        .flat_map(|q| q.items.iter())
        .filter(|(i, _)| *i == POINTS)
        .map(|(_, n)| n)
        .sum();
    assert_eq!(points, 154, "every quest claimed: 154 held");
    let steps: Vec<(u32, i64)> = e.steps.iter().map(|(i, s)| (*i, s.need)).collect();
    assert_eq!(
        steps,
        (1..=7).map(|i| (i, 15 * i64::from(i))).collect::<Vec<_>>()
    );
    assert!(e.steps.values().all(|s| s.item == POINTS));
    assert_eq!(e.steps[&2].reward, (4_200_292, 1));
    let conditions = &game_data().activity_quests.conditions;
    assert!(e.quests.keys().all(|a| conditions.contains_key(a)));
    let c = &conditions[&LEVEL_20];
    assert_eq!((c.kind, c.params.clone(), c.count), (79, vec![20], 1));
}

/// The first login makes all 70 quests, in progress, in the main data's quest list (questId 0,
/// activityId, the condition); the event's notice comes with openDay counted from the event's
/// opening; a later login makes none.
#[tokio::test]
async fn a_first_login_makes_every_quest() {
    let (srv, (p, token)) = fresh_with(|_, _| {}).await;
    let (mut c, main, notices) = login_main(srv.gate, &p, &token).await;
    let listed: Vec<&pb::Quest> = (main.quest_detail.as_ref().unwrap().quests.iter())
        .filter(|q| q.activity_id == EVENT)
        .collect();
    assert_eq!(listed.len(), 70);
    for q in &listed {
        assert_eq!((q.quest_id, q.status, q.bonus_times), (0, IN_PROGRESS, 1));
        assert_eq!(q.conditions.len(), 1);
        assert_eq!(q.conditions[0].progress, 0);
    }
    // Among the login's notices (the event notices in any order).
    let notice = notices
        .iter()
        .find(|f| f.name == "ActivityQuestDataNotice")
        .unwrap();
    let st = event_state(&notice.msg());
    assert_eq!(
        (st.activity_id, st.open_time, st.close_time, st.open_day),
        (EVENT, OPENED * 1000, 0, open_day())
    );
    assert!(st.open_day > 7, "every day's tasks show");
    assert_eq!((st.progress_reward, st.reward_achieve.len()), (0, 0));
    let made = made(&mut c).await;
    // The stock team: CHAR alone.
    assert_eq!(made[&TEAM_OF_3], (1, IN_PROGRESS));
    assert_eq!(made[&LEVEL_20], (0, IN_PROGRESS), "CHAR is level 10");

    drop(c);
    let (mut c, main, _) = login_main(srv.gate, &p, &token).await;
    let listed = (main.quest_detail.unwrap().quests.into_iter())
        .filter(|q| q.activity_id == EVENT)
        .count();
    assert_eq!(listed, 70, "kept, none made twice");
    assert_eq!(moved(&mut c).await, BTreeMap::new(), "nothing new");
}

/// Kinds that count what the player has (characters' levels and stars, the team, a finished
/// quest) are met at once, at the login that makes them; progress above the count stays at the
/// count.
#[tokio::test]
async fn what_the_player_has_counts_at_once() {
    const THIRD: u32 = 201_001;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        character(db, pid, CHAR, 30, 1);
        character(db, pid, SECOND, 41, 2);
        character(db, pid, THIRD, 19, 0);
        db.set_team(pid, [CHAR, SECOND, THIRD]).unwrap();
        let done = pb::Quest {
            quest_id: 101_097,
            status: FINISH,
            complete_count: 1,
            ..Default::default()
        };
        db.put_record(pid, System::Quests, 0, 101_097, &done.encode_to_vec())
            .unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    let made = made(&mut c).await;
    assert_eq!(
        made[&LEVEL_20],
        (1, COMPLETED),
        "two at 20 or above: 1 of 1"
    );
    assert_eq!(made[&LEVEL_30_TWICE], (2, COMPLETED));
    assert_eq!(made[&LEVEL_40_THRICE], (1, IN_PROGRESS), "one at 40");
    assert_eq!(made[&STAR_1_TWICE], (2, COMPLETED));
    assert_eq!(made[&TEAM_OF_3], (3, COMPLETED));
    assert_eq!(made[&CHAPTER_1], (1, COMPLETED));
    assert_eq!(made[&80_100_505].1, IN_PROGRESS, "chapter 2 not done");
}

/// The captain is the team's first character: a new one counts, the same captain with other
/// members does not; a team of three completes its quest when it is set.
#[tokio::test]
async fn the_team_and_its_captain() {
    const THIRD: u32 = 201_001;
    let (srv, (p, token)) = fresh_with(|db, pid| character(db, pid, THIRD, 1, 0)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let team = |char1, char2, char3| pb::UpdateTeamReq {
        char1,
        char2,
        char3,
    };
    let r: pb::UpdateTeamRsp = ask(&mut c, &team(CHAR, SECOND, 0)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(TEAM_OF_3, (2, IN_PROGRESS))])
    );
    let r: pb::UpdateTeamRsp = ask(&mut c, &team(CHAR, SECOND, THIRD)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(TEAM_OF_3, (3, COMPLETED))])
    );
    let r: pb::UpdateTeamRsp = ask(&mut c, &team(SECOND, CHAR, THIRD)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(CAPTAIN, (1, COMPLETED))])
    );
    // Refused: nothing counts.
    let r: pb::UpdateTeamRsp = ask(&mut c, &team(424_242, CHAR, 0)).await;
    assert_ne!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, BTreeMap::new());
}

/// A claim names a day (the client sends the clicked quest's Days): every completed quest of
/// that day is claimed together, their items with the event's points, each quest Finished,
/// the notice again with them in rewardAchieve; the refusals; kept across a login.
#[tokio::test]
async fn claiming_a_days_quests() {
    const THIRD: u32 = 201_001;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        // Day 1: LEVEL_20 and TEAM_OF_3 completed at login, the rest in progress; day 4:
        // LEVEL_30_TWICE and STAR_1_TWICE; day 7: every quest claimed already.
        character(db, pid, CHAR, 30, 1);
        character(db, pid, SECOND, 41, 2);
        character(db, pid, THIRD, 19, 0);
        db.set_team(pid, [CHAR, SECOND, THIRD]).unwrap();
        for achieve in 80_100_701..=80_100_710 {
            claimed_quest(db, pid, EVENT, achieve);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    let made = moved(&mut c).await;
    assert_eq!(made.len(), 60, "day 7's quests exist already");
    assert_eq!(
        (made[&LEVEL_20].1, made[&TEAM_OF_3].1, made[&BREAK_1].1),
        (COMPLETED, COMPLETED, IN_PROGRESS)
    );

    for (activity, day, status, what) in [
        (0, 1, Status::Fail, "no event"),
        (2001, 1, Status::Fail, "a sign-in, not an event's quests"),
        (EVENT, 0, Status::CfgNotFound, "no day 0"),
        (EVENT, 8, Status::CfgNotFound, "seven days"),
        (
            EVENT,
            LEVEL_20,
            Status::CfgNotFound,
            "an achievement is no day",
        ),
        (
            EVENT,
            2,
            Status::QuestNotFinish,
            "nothing of day 2 completed",
        ),
        (EVENT, 7, Status::RepeatGetReward, "day 7 claimed"),
    ] {
        let r = claim(&mut c, activity, day, false).await;
        assert_eq!(
            (r.status, r.param, r.is_progress),
            (status as i32, day, false),
            "{what}"
        );
    }
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::new(),
        "refusals change nothing"
    );

    // Day 1: both completed quests at once.
    c.send(&pb::ActivityQuestRewardReq {
        activity_id: EVENT,
        param: 1,
        is_progress: false,
    })
    .await;
    let frames = until(&mut c, "ActivityQuestRewardRsp").await;
    let r: pb::ActivityQuestRewardRsp = frames.last().unwrap().msg();
    assert_eq!(
        (r.status, r.param, r.reward_id, r.is_progress),
        (Status::Ok as i32, 1, 0, false)
    );
    assert_eq!(
        amounts(&r.rewards),
        [(GOLD, 300), (190, 10), (POINTS, 4)],
        "LEVEL_20's gold, TEAM_OF_3's 190, 2 + 2 points as one"
    );
    let notice: pb::ActivityQuestDataNotice =
        next_named(&mut c, "ActivityQuestDataNotice").await.msg();
    let mut got = event_state(&notice).reward_achieve;
    got.sort();
    assert_eq!(got, [LEVEL_20, TEAM_OF_3]);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(LEVEL_20, (1, FINISH)), (TEAM_OF_3, (3, FINISH))])
    );
    let r = claim(&mut c, EVENT, 1, false).await;
    assert_eq!(
        r.status,
        Status::QuestNotFinish as i32,
        "the rest of day 1 still in progress"
    );

    // Day 4 the same way.
    let r = claim(&mut c, EVENT, 4, false).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert!(amounts(&r.rewards).contains(&(POINTS, 5)), "2 + 3 points");
    next_named(&mut c, "ActivityQuestDataNotice").await;
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(LEVEL_30_TWICE, (2, FINISH)), (STAR_1_TWICE, (2, FINISH))])
    );

    drop(c);
    let (_c, main, notices) = login_main(srv.gate, &p, &token).await;
    let finished = |achieve: u32| {
        (main.quest_detail.as_ref().unwrap().quests.iter())
            .find(|q| {
                q.conditions
                    .first()
                    .is_some_and(|c| c.condition_id == achieve)
            })
            .map(|q| (q.status, q.complete_count))
    };
    assert_eq!(finished(LEVEL_20), Some((FINISH, 1)));
    assert_eq!(finished(STAR_1_TWICE), Some((FINISH, 1)));
    assert_eq!(finished(BREAK_1).map(|q| q.0), Some(IN_PROGRESS));
    let n = notices
        .iter()
        .find(|f| f.name == "ActivityQuestDataNotice")
        .unwrap();
    let mut kept = event_state(&n.msg()).reward_achieve;
    kept.sort();
    assert_eq!(kept, [LEVEL_20, TEAM_OF_3, LEVEL_30_TWICE, STAR_1_TWICE]);
}

/// Progress rewards open on the points held, each once (rewardId: the claimed Indexes as
/// bits); the points are not spent. An Index the event lacks: CFG_NOT_FOUND.
#[tokio::test]
async fn progress_rewards_open_on_the_points_held() {
    let (srv, (p, token)) = fresh_with(|db, pid| give(db, pid, POINTS, 29)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    for index in [0, 8, 10, 110] {
        let r = claim(&mut c, EVENT, index, true).await;
        assert_eq!(
            (r.status, r.is_progress),
            (Status::CfgNotFound as i32, true),
            "Index {index}"
        );
    }
    let r = claim(&mut c, 0, 1, true).await;
    assert_eq!(r.status, Status::Fail as i32, "no event");

    let r = claim(&mut c, EVENT, 1, true).await;
    assert_eq!((r.status, r.param, r.reward_id), (Status::Ok as i32, 1, 2));
    assert_eq!(amounts(&r.rewards), [(110, 1)]);
    let notice: pb::ActivityQuestDataNotice =
        next_named(&mut c, "ActivityQuestDataNotice").await.msg();
    assert_eq!(event_state(&notice).progress_reward, 2);
    let r = claim(&mut c, EVENT, 1, true).await;
    assert_eq!(r.status, Status::RepeatGetReward as i32);
    let r = claim(&mut c, EVENT, 2, true).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "29 of 30");

    drop(c);
    let (_c, notices) = login(srv.gate, &p, &token).await;
    let n = notices
        .iter()
        .find(|f| f.name == "ActivityQuestDataNotice")
        .unwrap();
    assert_eq!(event_state(&n.msg()).progress_reward, 2);
    assert_eq!(held(&notices, POINTS), 29, "not spent");
}

#[tokio::test]
async fn every_step_once_its_points_are_held() {
    let (srv, (p, token)) = fresh_with(|db, pid| give(db, pid, POINTS, 105)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let mut mask = 0;
    for index in 1..=7 {
        let r = claim(&mut c, EVENT, index, true).await;
        mask |= 1 << index;
        assert_eq!(
            (r.status, r.reward_id),
            (Status::Ok as i32, mask),
            "Index {index}"
        );
        let step = &the_event().steps[&index];
        assert_eq!(amounts(&r.rewards), [step.reward], "Index {index}");
    }
    assert_eq!(mask, 254, "every step claimed");
}

/// Character growth: a level cap broken, an ordinary skill and an ultimate levelled (102002:
/// skill 1020420, ultimate 1020411).
#[tokio::test]
async fn growth_counts() {
    const CHAR2: u32 = 102_002;
    const SKILL: u32 = 1_020_420;
    const ULTIMATE: u32 = 1_020_411;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        let ch = pb::Character {
            character_id: CHAR,
            level: 20,
            max_level: 20,
            ..Default::default()
        };
        db.put_character(pid, CHAR, &ch.encode_to_vec()).unwrap();
        let skill = |skill_id| pb::CharacterSkill {
            skill_id,
            skill_level: 1,
        };
        let ch2 = pb::Character {
            character_id: CHAR2,
            level: 1,
            max_level: 20,
            character_skill_list: vec![skill(SKILL), skill(ULTIMATE)],
            ..Default::default()
        };
        db.put_character(pid, CHAR2, &ch2.encode_to_vec()).unwrap();
        give(db, pid, 1000, 2); // What lifting CHAR's first cap takes
        give(db, pid, 1101, 50); // Skill books
        give(db, pid, 1201, 10); // What an ultimate's level takes besides
        give(db, pid, GOLD, 1_000_000);
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let r: pb::CharacterLevelBreakRsp =
        ask(&mut c, &pb::CharacterLevelBreakReq { char_id: CHAR }).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(BREAK_1, (1, COMPLETED)), (BREAK_2, (1, IN_PROGRESS))])
    );
    let r: pb::CharacterLevelBreakRsp =
        ask(&mut c, &pb::CharacterLevelBreakReq { char_id: CHAR }).await;
    assert_ne!(r.status, Status::Ok as i32, "below its new cap");
    assert_eq!(moved(&mut c).await, BTreeMap::new());

    let up = |skill_id| pb::CharacterSkillLevelUpReq {
        char_id: CHAR2,
        skill_id,
    };
    let r: pb::CharacterSkillLevelUpRsp = ask(&mut c, &up(SKILL)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(SKILLS_3, (1, IN_PROGRESS))])
    );
    let r: pb::CharacterSkillLevelUpRsp = ask(&mut c, &up(ULTIMATE)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(ULTIMATES_3, (1, IN_PROGRESS))])
    );
    let r: pb::CharacterSkillLevelUpRsp = ask(&mut c, &up(2_020_500)).await;
    assert_ne!(r.status, Status::Ok as i32, "another character's skill");
    assert_eq!(moved(&mut c).await, BTreeMap::new());
}

/// Equipment put on: an armor piece, a weapon changed for another, a poster. Each counts once
/// per request; taking off or a refused preset counts nothing.
#[tokio::test]
async fn equipment_put_on_counts() {
    const ARMOR: (u32, u32) = (200, 2_125_004); // A chest piece
    const POSTER: u32 = 400;
    /// A poster (Poster table's first).
    const POSTER_ID: u32 = 10_010;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        give_armor(db, pid, ARMOR.1, ARMOR.0);
        give_poster(db, pid, POSTER_ID, POSTER);
        let ch = pb::Character {
            character_id: CHAR,
            level: 10,
            max_level: 20,
            equipment_presets: (0..3)
                .map(|i| pb::EquipmentPreset {
                    preset_index: i,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        db.put_character(pid, CHAR, &ch.encode_to_vec()).unwrap();
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let chest = pb::ArmorInfo {
        equip_type: game_data().equipment.armor_slot(ARMOR.1).unwrap() as i32,
        armor_id: ARMOR.0,
    };
    let poster = pb::PosterInfo {
        poster_id: POSTER,
        ..Default::default()
    };
    let wear = |weapon, armors: Vec<pb::ArmorInfo>, posters: Vec<pb::PosterInfo>| {
        pb::CharacterEquipUpdateReq {
            char_id: CHAR,
            equipment_preset: Some(pb::EquipmentPreset {
                preset_index: 0,
                weapon,
                armors,
                posters,
            }),
        }
    };
    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(0, vec![chest], vec![])).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(ARMOR_ON, (1, COMPLETED))])
    );
    let r: pb::CharacterEquipUpdateRsp = ask(
        &mut c,
        &wear(BATTLE_WEAPON_INSTANCE, vec![chest], vec![poster]),
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([
            (WEAPON_CHANGE, (1, COMPLETED)),
            (POSTER_1, (1, COMPLETED)),
            (POSTER_3, (1, IN_PROGRESS)),
        ]),
        "the armor already worn: not again"
    );
    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(0, vec![], vec![])).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, BTreeMap::new(), "all taken off");
    let r: pb::CharacterEquipUpdateRsp = ask(&mut c, &wear(424_242, vec![], vec![])).await;
    assert_eq!(r.status, Status::BadReq as i32, "not owned");
    assert_eq!(moved(&mut c).await, BTreeMap::new());
}

/// A poster's stars raised: each time one; a refused one counts nothing.
#[tokio::test]
async fn poster_stars_raised_count() {
    const STARS_RAISED: u32 = 80_100_702;
    const POSTER_ID: u32 = 10_010;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        give_poster(db, pid, POSTER_ID, 400);
        give_poster(db, pid, POSTER_ID, 401);
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let up = pb::PosterStarUpReq {
        poster_instance_id: 400,
        cost_poster_instance_id: vec![401],
    };
    let r: pb::PosterStarUpRsp = ask(&mut c, &up).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(STARS_RAISED, (1, COMPLETED))])
    );
    let r: pb::PosterStarUpRsp = ask(&mut c, &up).await;
    assert_eq!(r.status, Status::BadReq as i32, "the copy is gone");
    assert_eq!(moved(&mut c).await, BTreeMap::new());
}

/// Looks: the umbrella changed (EPlayerAppearanceType 2), the player card's wallpaper; the
/// same one again counts nothing.
#[tokio::test]
async fn looks_count_when_they_change() {
    const OTHER_UMBRELLA: u32 = 4_051;
    const WALLPAPER: u32 = 8_074;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        give(db, pid, UMBRELLA, 1);
        give(db, pid, OTHER_UMBRELLA, 1);
        give(db, pid, WALLPAPER, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let look = |umbrella_id| pb::UpdateCharacterAppearanceReq {
        char_id: CHAR,
        appearance: Some(pb::CharacterAppearance {
            umbrella_id,
            ..Default::default()
        }),
    };
    let r: pb::UpdateCharacterAppearanceRsp = ask(&mut c, &look(OTHER_UMBRELLA)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(UMBRELLA_CHANGE, (1, COMPLETED))])
    );
    let r: pb::UpdateCharacterAppearanceRsp = ask(&mut c, &look(OTHER_UMBRELLA)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, BTreeMap::new(), "unchanged");

    let wall = pb::ChangePhoneBackgroundReq {
        phone_background: WALLPAPER,
    };
    let r: pb::ChangePhoneBackgroundRsp = ask(&mut c, &wall).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(CARD_LOOK, (1, COMPLETED))])
    );
    let r: pb::ChangePhoneBackgroundRsp = ask(
        &mut c,
        &pb::ChangePhoneBackgroundReq {
            phone_background: 8_001,
        },
    )
    .await;
    assert_ne!(r.status, Status::Ok as i32, "not held");
    assert_eq!(moved(&mut c).await, BTreeMap::new());
}

/// Stamina and energy restored, by a potion or a purchase; a potion that fails counts nothing.
#[tokio::test]
async fn restoring_stamina_and_energy() {
    let (srv, (p, token)) = fresh_with(|db, pid| {
        give(db, pid, VITALITY_POTION, 1);
        give(db, pid, ENERGY_POTION, 1);
        give(db, pid, STARSTONE, 1000);
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let potion = |item_id| pb::ItemUseReq {
        item_id,
        num: 1,
        ..Default::default()
    };
    let r: pb::ItemUseRsp = ask(&mut c, &potion(VITALITY_POTION)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let first = moved(&mut c).await;
    assert_eq!(first.get(&STAMINA), Some(&(1, COMPLETED)));
    assert!(!first.contains_key(&ENERGY));
    let r: pb::ItemUseRsp = ask(&mut c, &potion(ENERGY_POTION)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await.get(&ENERGY), Some(&(1, COMPLETED)));
    let r: pb::ItemUseRsp = ask(&mut c, &potion(VITALITY_POTION)).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "none left");
    assert_eq!(moved(&mut c).await, BTreeMap::new());
}

#[tokio::test]
async fn buying_stamina_counts() {
    let (srv, (p, token)) = fresh_with(|db, pid| {
        give(db, pid, 10, 20); // Below the cap
        give(db, pid, STARSTONE, 1000);
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let r: pb::PlayerVitalityBuyRsp = ask(&mut c, &pb::PlayerVitalityBuyReq {}).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await.get(&STAMINA), Some(&(1, COMPLETED)));
    let r: pb::PlayerEnergyBuyRsp = ask(&mut c, &pb::PlayerEnergyBuyReq {}).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await.get(&ENERGY), Some(&(1, COMPLETED)));
}

/// A purchase paid with Feline Tokens (the Dye Shop's pack) counts for "[109]"; gold-paid ones
/// do not.
#[tokio::test]
async fn a_purchase_counts_by_its_currency() {
    let (srv, (p, token)) = fresh_with(|db, pid| give(db, pid, FELINE_TOKEN, 4000)).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    c.send(&pb::ShopInfoReq { shop_id: 13_000 }).await;
    reply_named(&mut c, "ShopInfoRsp").await;
    let r: pb::ShopBuyRsp = ask(
        &mut c,
        &pb::ShopBuyReq {
            shop_id: 13_000,
            grid_id: 1,
            buy_times: 1,
            item_id: 401,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await.get(&FELINE_PURCHASE),
        Some(&(1, COMPLETED))
    );
}

/// Another channel of the field the player is in counts; entering a field from the plaza, or
/// the same channel, does not.
#[tokio::test]
async fn switching_channel_counts() {
    let (srv, (p, token)) = fresh_with(|_, _| {}).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let (channel, _) = enter_field(&mut c).await;
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::new(),
        "into a field from the plaza"
    );
    let other = if channel == 40 { 41 } else { 40 };
    let to = |channel_label| pb::ChangeSceneChannelReq {
        scene_id: 1,
        channel_label,
        ..Default::default()
    };
    c.send(&to(other)).await;
    let r: pb::ChangeSceneChannelRsp = c.recv(4).await[0].msg();
    assert_eq!((r.status, r.channel_id), (Status::Ok as i32, other));
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(CHANNEL, (1, COMPLETED))])
    );
}

/// Kinds counted before for other quests count for the event's too: a chat expression (80100507).
#[tokio::test]
async fn kinds_counted_before_count_for_the_event_too() {
    let (srv, (p, token)) = fresh_with(|_, _| {}).await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let r: pb::SendChatMsgRsp = ask(
        &mut c,
        &pb::SendChatMsgReq {
            expression: 102,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([(EMOJI, (1, COMPLETED))])
    );
}

/// "Ascend Armor 1 time" (day 2).
const ASCEND_ARMOR_1: u32 = 80_100_202;
/// "Ascend Armor 3 times" (day 4).
const ASCEND_ARMOR_3: u32 = 80_100_403;
/// "Dismantle 1 Armor" (day 4).
const DISMANTLE_ARMOR_1: u32 = 80_100_402;
/// "Dismantle 1 Weapon" (day 5).
const DISMANTLE_WEAPON_1: u32 = 80_100_502;
/// "Ascend Weapon 3 times" (day 5).
const ASCEND_WEAPON_3: u32 = 80_100_503;
/// "Enhance Equipment 10 times" (day 7).
const ENHANCE_10: u32 = 80_100_707;

/// A weapon (item below 2000000) or an armor piece in its first or second level band.
fn gear_piece(db: &Db, pid: u32, item: u32, instance_id: u32, band: u32) {
    let (tag, kind) = if item < 2_000_000 {
        let w = pb::WeaponInstance {
            weapon_id: item,
            instance_id,
            level: 1,
            property_index: band,
            star: 1,
            ..Default::default()
        };
        (pb::EBagItemTag::Weapon, pb::item_info::Item::Weapon(w))
    } else {
        let a = pb::ArmorInstance {
            armor_id: item,
            instance_id,
            level: 1,
            property_index: band,
            ..Default::default()
        };
        (pb::EBagItemTag::Armor, pb::item_info::Item::Armor(a))
    };
    let info = pb::ItemInfo {
        item_id: item,
        item_tag: tag as i32,
        item: Some(kind),
        ..Default::default()
    };
    db.add_item(pid, item, tag as i32, &info.encode_to_vec(), instance_id, 1)
        .unwrap();
}

/// Strengthening: a weapon level counts for "Ascend Weapon" and the shared "Enhance Equipment",
/// an armor level for "Ascend Armor" and the shared one. A refused strengthening counts nothing.
#[tokio::test]
async fn strengthening_counts() {
    const WEAPON_AT: u32 = 900;
    const ARMOR_AT: u32 = 901;
    let (srv, (p, token)) = fresh_with(|db, pid| {
        gear_piece(db, pid, 1_000_001, WEAPON_AT, 1); // Three levels
        gear_piece(db, pid, 2_111_001, ARMOR_AT, 2); // Three levels
        give(db, pid, 270, 10);
        for stone in [250, 251, 252] {
            give(db, pid, stone, 20);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let weapon = pb::WeaponStrengthReq {
        weapon_instance_id: WEAPON_AT,
    };
    let armor = pb::ArmorStrengthReq {
        armor_instance_id: ARMOR_AT,
    };
    let r: pb::WeaponStrengthRsp = ask(&mut c, &weapon).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([
            (ASCEND_WEAPON_3, (1, IN_PROGRESS)),
            (ENHANCE_10, (1, IN_PROGRESS))
        ])
    );
    let r: pb::ArmorStrengthRsp = ask(&mut c, &armor).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([
            (ASCEND_ARMOR_1, (1, COMPLETED)),
            (ASCEND_ARMOR_3, (1, IN_PROGRESS)),
            (ENHANCE_10, (2, IN_PROGRESS))
        ])
    );
    for _ in 0..2 {
        let r: pb::WeaponStrengthRsp = ask(&mut c, &weapon).await;
        assert_eq!(r.status, Status::Ok as i32);
    }
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([
            (ASCEND_WEAPON_3, (3, COMPLETED)),
            (ENHANCE_10, (4, IN_PROGRESS))
        ])
    );
    let r: pb::WeaponStrengthRsp = ask(&mut c, &weapon).await;
    assert_eq!(r.status, Status::WeaponMaxStrengthLevel as i32);
    assert!(moved(&mut c).await.is_empty(), "a refusal counts nothing");
}

/// Dismantling counts by the pieces that went, weapons and armor apart; a request that
/// dismantled nothing counts nothing.
#[tokio::test]
async fn dismantling_counts() {
    let (srv, (p, token)) = fresh_with(|db, pid| {
        gear_piece(db, pid, 1_000_001, 900, 1);
        gear_piece(db, pid, 2_111_001, 901, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &p, &token).await;
    made(&mut c).await;
    let none = pb::EquipDisassembleReq {
        weapon_ids: vec![999],
        armor_ids: vec![],
    };
    let r: pb::EquipDisassembleRsp = ask(&mut c, &none).await;
    assert_eq!(r.status, Status::PartialEquipDisassembleFailed as i32);
    assert!(moved(&mut c).await.is_empty(), "nothing went");
    let both = pb::EquipDisassembleReq {
        weapon_ids: vec![900],
        armor_ids: vec![901],
    };
    let r: pb::EquipDisassembleRsp = ask(&mut c, &both).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        BTreeMap::from([
            (DISMANTLE_WEAPON_1, (1, COMPLETED)),
            (DISMANTLE_ARMOR_1, (1, COMPLETED))
        ])
    );
}

/// A world puzzle counts once it is won, not when it is given up.
#[tokio::test]
async fn a_won_puzzle_counts() {
    let (srv, player) = fresh_with(|_, _| ()).await;
    let (mut c, _) = login(srv.gate, &player.0, &player.1).await;
    assert_eq!(made(&mut c).await[&PUZZLE], (0, IN_PROGRESS));
    enter_field(&mut c).await;
    let puzzle = |battle_state: pb::BattleState, is_win| pb::RiddleStateUpdateReq {
        riddle_id: 100_002,
        battle_state: battle_state as i32,
        is_win,
    };
    let start = puzzle(pb::BattleState::Start, false);
    for (end, want) in [
        (puzzle(pb::BattleState::Fail, false), None),
        (puzzle(pb::BattleState::Finish, true), Some((1, COMPLETED))),
    ] {
        let _: pb::RiddleStateUpdateRsp = ask(&mut c, &start).await;
        let r: pb::RiddleStateUpdateRsp = ask(&mut c, &end).await;
        assert_eq!(r.status, Status::Ok as i32);
        assert_eq!(moved(&mut c).await.get(&PUZZLE).copied(), want);
    }
}
