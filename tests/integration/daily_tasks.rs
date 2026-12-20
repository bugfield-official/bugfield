//! The daily wishing tasks (game::wishing, quests of EQuestType RandomEventQuest): the day's four
//! drawn at login by the slot pattern, yesterday's ended, and every task kind the server offers
//! moved by the request the client sends for it (a chat expression, a chest pickup's gold, a side
//! quest's claim, an outfit preset change; the others with the bodies their own modules' tests
//! use). After each action exactly the tasks it counts for move, by what it counts.

use std::collections::{BTreeMap, BTreeSet};

use bugfield::gamedata::quests::kind;
use bugfield::gamedata::wishing::{NEVER_DRAWN, SLOTS};
use bugfield::proto::pb::{LifeType, TreasureBoxType};
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, PlayerRow, SceneRow, System};

use crate::common::{
    CHAR, Client, Frame, GATHER_TOOL_INSTANCE, OTHER_OUTFIT, OUTFIT, TestServer, daily_tasks,
    enter_field, field_chests, game_data, game_day_start, give, give_weapon, in_progress, login,
    login_main, next_named, reply_named, server_with,
};

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

const VITALITY: u32 = 10;
const ENERGY: u32 = 11;
const GOLD: u32 = 101;
const STARSTONE: u32 = 102;
const WISH_STONE: u32 = 125;

/// The task the server can't count yet, never drawn: "Dismantle 1 time".
/// TODO: Take it out of this list once the server counts it.
const NOT_OFFERED: [u32; 1] = [524_003];
/// "Complete 1 Part-time": only for players with Side Jobs.
const PART_TIME: u32 = 521_008;

// Tasks by what they ask.
const STAMINA_30: u32 = 521_001;
const ENERGY_30: u32 = 521_002;
const FRAGMENTS_300: u32 = 521_003;
const SPEND_GOLD_3000: u32 = 521_004;
const ANY_CRATE: u32 = 521_005;
const KILLS_10: u32 = 521_006;
const EARN_GOLD_2000: u32 = 521_007;
const EMOJI: u32 = 522_001;
/// "Switch Channel once": its condition is of kind Emotion (74) as EMOJI's.
const SWITCH_CHANNEL: u32 = 522_002;
const PLAZA_LIKE: u32 = 522_003;
/// Never drawn, but counted for whoever has it.
const NEW_FRIEND: u32 = 522_004;
const FURNITURE: u32 = 522_005;
const OUTFIT_ON: u32 = 522_006;
const INTERACTION: u32 = 522_007;
const CRATE_GARDEN_DAY: u32 = 523_001; // Scene 1
const CRATE_GARDEN_NIGHT: u32 = 523_002; // Scene 3
const ENCOUNTER_GARDEN_DAY: u32 = 523_006;
const ENCOUNTER_GARDEN_NIGHT: u32 = 523_007;
const EVENT_GARDEN_DAY: u32 = 523_011;
const EVENT_GARDEN_NIGHT: u32 = 523_012;
const FISHING: u32 = 524_001;
const COOKING: u32 = 524_002;
const BEACHCOMBING: u32 = 524_004;
/// A side job: beachcomb three times.
const BEACHCOMBING_3: u32 = 500_105;
/// The gather reward of a seaside node.
const SHELL: i32 = 600_000_022;
const EAT: u32 = 524_005;
const HANDICRAFT: u32 = 524_006;
const TEXTILES: u32 = 524_007;
const FURNITURE_MAKING: u32 = 524_008;

/// A server with one player whose tasks today are `tasks` (`more` sets up the rest), logged in.
async fn one_with(tasks: &'static [u32], more: impl FnOnce(&Db, u32)) -> (TestServer, Client) {
    let (srv, players) = server_with(&["a"], move |db, rows| {
        daily_tasks(db, rows[0].player_id, tasks);
        more(db, rows[0].player_id);
    })
    .await;
    let (c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    (srv, c)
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

/// The quests that moved since the last call, as (quest, progress, status): a request is
/// answered after everything queued before it, so the QuestNotices up to its reply are all.
async fn moved(c: &mut Client) -> Vec<(u32, u32, i32)> {
    c.send(&pb::PlayerVitalityReq {}).await;
    let mut v: Vec<_> = until(c, "PlayerVitalityRsp")
        .await
        .iter()
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .map(|q| (q.quest_id, q.conditions[0].progress, q.status))
        .collect();
    v.sort();
    v
}

async fn claim(c: &mut Client, quest_id: u32, kind: pb::EQuestType) -> pb::ClaimQuestRewardRsp {
    ask(
        c,
        &pb::ClaimQuestRewardReq {
            quest_id,
            quest_type: kind as i32,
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

fn life_level(db: &Db, pid: u32, t: LifeType, level: u32) {
    let info = pb::LifeBaseInfo {
        life_type: t as i32,
        level,
        proficiency_value: 0,
    };
    db.put_record(
        pid,
        System::Life,
        bugfield::game::life::BASE,
        t as i64,
        &info.encode_to_vec(),
    )
    .unwrap();
}

/// A field the player has been to (a scene row of their own).
fn been_to(db: &Db, pid: u32, scene_id: u32) {
    let data = pb::SceneData {
        scene_id,
        ..Default::default()
    };
    let row = SceneRow {
        scene_id,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "test".into(),
    };
    db.put_scene(pid, &row).unwrap();
}

/// The field a task's conditions name, if any.
fn field_of(quest: u32) -> Option<u32> {
    let q = &game_data().quests;
    let cfg = q.quest(quest).unwrap();
    (cfg.conditions.iter())
        .map(|c| &q.conditions[c])
        .find(|c| [kind::OPEN_BOX, kind::FINISH_ENCOUNTER, kind::SIDE_QUEST_IN].contains(&c.kind))
        .map(|c| c.params[0])
}

#[test]
fn the_pools_and_what_is_offered_come_from_the_quest_table() {
    let w = &game_data().wishing;
    let sizes: Vec<(u32, usize)> = w.pools.iter().map(|(p, qs)| (*p, qs.len())).collect();
    assert_eq!(sizes, [(520, 4), (521, 8), (522, 7), (523, 18), (524, 8)]);
    for q in w.pools.values().flatten() {
        assert_eq!(
            bugfield::game::wishing::drawable(game_data(), *q),
            !NOT_OFFERED.contains(q) && *q != NEW_FRIEND,
            "quest {q}"
        );
        let cfg = game_data().quests.quest(*q).unwrap();
        assert_eq!(
            (cfg.reward, cfg.immediate),
            (Some(2_000_600), false),
            "claimed for the same reward"
        );
    }
}

#[tokio::test]
async fn the_day_draws_four_by_their_slots() {
    // 16 players, half of whom have been to Garden·Day (scene 1): the others get no task naming
    // a field.
    let names: Vec<String> = (0..16).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (i, r) in rows.iter().enumerate() {
            db.put_counter(r.player_id, "wish_tasks_day", 0).unwrap();
            if i % 2 == 0 {
                been_to(db, r.player_id, 1);
            }
        }
    })
    .await;
    for (i, (row, token)) in players.iter().enumerate() {
        let (mut c, main, notices) = login_main(srv.gate, row, token).await;
        let tasks: BTreeMap<u32, u32> = main.daily_task.unwrap().tasks.into_iter().collect();
        assert_eq!(
            tasks.keys().copied().collect::<Vec<_>>(),
            [1, 2, 3, 4],
            "{tasks:?}"
        );
        let quests: BTreeSet<u32> = tasks.values().copied().collect();
        assert_eq!(quests.len(), 4, "four different: {tasks:?}");
        for (slot, q) in &tasks {
            let pool = q / 1000;
            assert!(
                SLOTS[*slot as usize - 1].contains(&pool),
                "slot {slot}: {q}"
            );
            assert!(!NOT_OFFERED.contains(q), "{q} can't be done yet");
            assert!(!NEVER_DRAWN.contains(q), "{q} is never drawn");
            assert_ne!(*q, PART_TIME, "without Side Jobs");
            if let Some(scene) = field_of(*q) {
                assert!(i % 2 == 0 && scene == 1, "{q} names field {scene}");
            }
        }
        // Main data has them in progress; the notice says the same; the login's QuestNotice.
        let shown: BTreeMap<u32, u32> = notices[0]
            .msg::<pb::DailyTaskUpdateNotice>()
            .tasks
            .into_iter()
            .collect();
        assert_eq!(shown, tasks);
        let detail = main.quest_detail.unwrap().quests;
        for q in &quests {
            let d = detail.iter().find(|d| d.quest_id == *q).unwrap();
            assert_eq!((d.status, d.conditions[0].progress), (IN_PROGRESS, 0));
        }
        let notice = next_named(&mut c, "QuestNotice")
            .await
            .msg::<pb::QuestNotice>();
        let started: BTreeSet<u32> = (notice.quests.iter())
            .filter(|q| q.status == IN_PROGRESS)
            .map(|q| q.quest_id)
            .collect();
        assert_eq!(started, quests);

        // Drawn once a day: the next login keeps them.
        drop(c);
        let (_c, main, _) = login_main(srv.gate, row, token).await;
        let again: BTreeMap<u32, u32> = main.daily_task.unwrap().tasks.into_iter().collect();
        assert_eq!(again, tasks);
    }
    // Which pool a slot draws is random: tests/unit/wishing.rs checks every pool can be drawn.
}

#[tokio::test]
async fn yesterdays_tasks_end_unrewarded_and_four_new_ones_start() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        daily_tasks(db, pid, &[ANY_CRATE, EMOJI]);
        // EMOJI done but not claimed; the draw was yesterday's.
        let mut q = pb::Quest::decode(
            db.record(pid, System::Quests, 0, EMOJI.into())
                .unwrap()
                .unwrap()
                .as_slice(),
        )
        .unwrap();
        q.status = COMPLETED;
        q.conditions[0].status = COMPLETED;
        q.conditions[0].progress = 1;
        db.put_record(pid, System::Quests, 0, EMOJI.into(), &q.encode_to_vec())
            .unwrap();
        db.put_counter(pid, "wish_tasks_day", game_day_start() - 86_400)
            .unwrap();
    })
    .await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let today: BTreeSet<u32> = main.daily_task.unwrap().tasks.into_values().collect();
    assert_eq!(today.len(), 4);
    let detail = main.quest_detail.unwrap().quests;
    for old in [ANY_CRATE, EMOJI] {
        let d = detail.iter().find(|d| d.quest_id == old).unwrap();
        if today.contains(&old) {
            assert_eq!(d.status, IN_PROGRESS, "{old} drawn again: afresh");
        } else {
            assert_eq!((d.status, d.complete_count), (FINISH, 0), "{old} ended");
        }
    }
    if !today.contains(&EMOJI) {
        assert_eq!(
            claim(&mut c, EMOJI, pb::EQuestType::RandomEventQuest)
                .await
                .status,
            Status::QuestNotFinish as i32,
            "yesterday's reward is gone"
        );
    }
}

#[tokio::test]
async fn an_emoji_task_is_done_by_a_chat_expression_and_claimed_once() {
    let (_srv, mut c) = one_with(&[EMOJI, PLAZA_LIKE, SWITCH_CHANNEL], |_, _| {}).await;
    let random = pb::EQuestType::RandomEventQuest;
    enter_field(&mut c).await;
    assert_eq!(
        moved(&mut c).await,
        [],
        "switching channel: \"Switch Channel once\" counts what its kind (Emotion) counts"
    );
    assert_eq!(
        claim(&mut c, EMOJI, random).await.status,
        Status::QuestNotFinish as i32,
        "not done yet"
    );
    let say = |text: &str, expression| pb::SendChatMsgReq {
        text: text.into(),
        expression,
        ..Default::default()
    };
    let r: pb::SendChatMsgRsp = ask(&mut c, &say("hi everyone~", 0)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [], "words are no emoji");
    // The client sends at most one message a second in a channel (Chat.json).
    let pace = || tokio::time::sleep(std::time::Duration::from_millis(1050));
    // SendChatMsgReq{expression 102} completes 522001.
    pace().await;
    let r: pb::SendChatMsgRsp = ask(&mut c, &say("", 102)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        [(EMOJI, 1, COMPLETED), (SWITCH_CHANNEL, 1, COMPLETED)]
    );
    pace().await;
    let r: pb::SendChatMsgRsp = ask(&mut c, &say("", 102)).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [], "done: nothing more");

    // {questId, questType RandomEventQuest} -> 30 Starstones and 2 Wish Stones.
    let r = claim(&mut c, EMOJI, random).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(amounts(&r.items), [(STARSTONE, 30), (WISH_STONE, 2)]);
    let q = r.quest.unwrap();
    assert_eq!((q.status, q.complete_count), (FINISH, 1));
    assert_eq!(
        claim(&mut c, EMOJI, random).await.status,
        Status::QuestNotFinish as i32,
        "claimed once"
    );
    assert_eq!(
        claim(&mut c, PLAZA_LIKE, random).await.status,
        Status::QuestNotFinish as i32
    );
}

#[tokio::test]
async fn field_crates_count_anywhere_and_in_their_field_and_their_gold_is_earned() {
    // Index 74 of scene 1 (Garden·Day).
    let (_srv, mut c) = one_with(
        &[
            ANY_CRATE,
            CRATE_GARDEN_DAY,
            CRATE_GARDEN_NIGHT,
            EARN_GOLD_2000,
        ],
        |db, pid| field_chests(db, pid, [74]),
    )
    .await;
    enter_field(&mut c).await;
    let open = pb::TreasureBoxOpenReq {
        box_type: TreasureBoxType::Static as i32,
        treasure_box_index: 74,
        ..Default::default()
    };
    let o: pb::TreasureBoxOpenRsp = ask(&mut c, &open).await;
    assert_eq!(o.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        [(ANY_CRATE, 1, COMPLETED), (CRATE_GARDEN_DAY, 1, COMPLETED)],
        "not Garden·Night's"
    );
    let _: pb::TreasureBoxOpenRsp = ask(&mut c, &open).await;
    assert_eq!(
        moved(&mut c).await,
        [],
        "shown again before the pickup: not opened again"
    );

    // A chest's gold moves "Earn 2000 gold" by what it gave.
    let p: pb::TreasureBoxPickupRsp = ask(
        &mut c,
        &pb::TreasureBoxPickupReq {
            box_type: TreasureBoxType::Static as i32,
            box_index: 74,
            pick_index: -1,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(p.status, Status::Ok as i32);
    let gold = amounts(&p.items)
        .into_iter()
        .find(|(i, _)| *i == GOLD)
        .unwrap()
        .1;
    assert_eq!(
        moved(&mut c).await,
        [(EARN_GOLD_2000, gold as u32, IN_PROGRESS)]
    );
}

#[tokio::test]
async fn encounters_won_count_in_their_field() {
    let (_srv, mut c) = one_with(&[ENCOUNTER_GARDEN_DAY, ENCOUNTER_GARDEN_NIGHT], |_, _| {}).await;
    enter_field(&mut c).await;
    let update = |id, state: pb::BattleState| pb::BattleEncounterStateUpdateReq {
        encounter_id: id,
        battle_state: state as i32,
    };
    let _: pb::BattleEncounterStateUpdateRsp =
        ask(&mut c, &update(1002, pb::BattleState::Start)).await;
    let _: pb::BattleEncounterStateUpdateRsp =
        ask(&mut c, &update(1002, pb::BattleState::Fail)).await;
    assert_eq!(moved(&mut c).await, [], "lost");
    let _: pb::BattleEncounterStateUpdateRsp =
        ask(&mut c, &update(1001, pb::BattleState::Start)).await;
    let _: pb::BattleEncounterStateUpdateRsp =
        ask(&mut c, &update(1001, pb::BattleState::Finish)).await;
    assert_eq!(moved(&mut c).await, [(ENCOUNTER_GARDEN_DAY, 1, COMPLETED)]);
}

#[tokio::test]
async fn a_side_quests_claim_counts_for_its_field() {
    // Claiming side quest 303041 (QuestResource in scene 3) completes 523012.
    let (_srv, mut c) = one_with(
        &[EVENT_GARDEN_NIGHT, EVENT_GARDEN_DAY, EARN_GOLD_2000],
        |db, pid| {
            in_progress(db, pid, 303_041);
            let mut q = pb::Quest::decode(
                db.record(pid, System::Quests, 0, 303_041)
                    .unwrap()
                    .unwrap()
                    .as_slice(),
            )
            .unwrap();
            q.status = COMPLETED;
            for c in &mut q.conditions {
                (c.status, c.progress) = (COMPLETED, 1);
            }
            db.put_record(pid, System::Quests, 0, 303_041, &q.encode_to_vec())
                .unwrap();
        },
    )
    .await;
    assert_eq!(game_data().quests.quest(303_041).unwrap().scene, Some(3));
    let r = claim(&mut c, 303_041, pb::EQuestType::SideQuest).await;
    assert_eq!(r.status, Status::Ok as i32);
    // Its reward's gold counts too, after the claim.
    let gold = amounts(&r.items)
        .into_iter()
        .find(|(i, _)| *i == GOLD)
        .expect("the reward has gold")
        .1;
    assert_eq!(
        moved(&mut c).await,
        [
            (EARN_GOLD_2000, gold as u32, IN_PROGRESS),
            (EVENT_GARDEN_NIGHT, 1, COMPLETED)
        ]
    );
}

#[tokio::test]
async fn kills_count_any_monster() {
    let (_srv, mut c) = one_with(&[KILLS_10], |_, _| {}).await;
    for (n, monster) in (1..=10).zip([1014, 1015].into_iter().cycle()) {
        let _: pb::MonsterDeadRsp = ask(
            &mut c,
            &pb::MonsterDeadReq {
                monster_id: monster,
                ..Default::default()
            },
        )
        .await;
        let status = if n == 10 { COMPLETED } else { IN_PROGRESS };
        assert_eq!(moved(&mut c).await, [(KILLS_10, n, status)]);
    }
}

#[tokio::test]
async fn spending_counts_stamina_and_gold_by_what_was_spent() {
    let (_srv, mut c) = one_with(&[STAMINA_30, SPEND_GOLD_3000], |db, pid| {
        give(db, pid, VITALITY, 100);
        give(db, pid, GOLD, 100_000);
        give(db, pid, 190, 1); // A 1000 EXP book
    })
    .await;
    // Quick obtaining 30 EXP books at level 10: 2 a vitality, so 15 vitality.
    let r: pb::ItemSweepRsp = ask(
        &mut c,
        &pb::ItemSweepReq {
            item_id: 190,
            count: 30,
            is_sweep: true,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(STAMINA_30, 15, IN_PROGRESS)]);

    // A book on the character costs gold (growth: 2% of the EXP, rounded up per level).
    c.send(&pb::CharacterLevelUpReq {
        char_id: CHAR,
        nums: vec![1],
    })
    .await;
    let frames = until(&mut c, "CharacterLevelUpRsp").await;
    let r = frames.last().unwrap().msg::<pb::CharacterLevelUpRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let pack = next_named(&mut c, "PackNotice")
        .await
        .msg::<pb::PackNotice>();
    let left = amounts(&pack.items)
        .into_iter()
        .find(|(i, _)| *i == GOLD)
        .unwrap()
        .1;
    let spent = (100_000 - left) as u32;
    assert!(spent > 0);
    assert_eq!(moved(&mut c).await, [(SPEND_GOLD_3000, spent, IN_PROGRESS)]);
}

#[tokio::test]
async fn moon_fragments_count_as_gained() {
    let (_srv, mut c) = one_with(&[FRAGMENTS_300], |_, _| {}).await;
    enter_field(&mut c).await;
    // This moon gives 124 x5.
    let r: pb::CollectMoonRsp = ask(
        &mut c,
        &pb::CollectMoonReq {
            moon_id: 11_003_100,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(FRAGMENTS_300, 5, IN_PROGRESS)]);
}

#[tokio::test]
async fn crafting_counts_successes_and_the_energy_spent() {
    // HandicraftReq{2001000010}: success 1.0.
    let recipe = &game_data()
        .life
        .skill(LifeType::Handicraft)
        .unwrap()
        .recipes[&2_001_000_010];
    let energy: i64 = (recipe.cost.iter())
        .filter(|(i, _)| *i == ENERGY)
        .map(|(_, n)| n)
        .sum();
    assert!(energy > 0);
    let (_srv, mut c) = one_with(
        &[HANDICRAFT, ENERGY_30, TEXTILES, FURNITURE_MAKING],
        |db, pid| {
            give(db, pid, ENERGY, 10);
            for item in [20_200_001, 20_300_001, 3002, 3003] {
                give(db, pid, item, 1);
            }
        },
    )
    .await;
    let r: pb::HandicraftRsp = ask(
        &mut c,
        &pb::HandicraftReq {
            handicraft_id: 2_001_000_010,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut c).await,
        [
            (ENERGY_30, energy as u32, IN_PROGRESS),
            (HANDICRAFT, 1, COMPLETED)
        ],
        "not textiles' nor furniture making's"
    );
}

/// Make `item` until one succeeds: failures move nothing, the success moves `task`.
async fn until_made(c: &mut Client, t: LifeType, item: u32, task: u32) {
    for _ in 0..40 {
        let ok = match t {
            LifeType::Cooking => {
                let r: pb::CookingFoodRsp = ask(
                    c,
                    &pb::CookingFoodReq {
                        food_id: item,
                        ..Default::default()
                    },
                )
                .await;
                r.life_common_result.unwrap().is_success
            }
            LifeType::Sewing => {
                let r: pb::SewingRsp = ask(c, &pb::SewingReq { sewing_id: item }).await;
                r.life_common_result.unwrap().is_success
            }
            LifeType::Making => {
                let r: pb::MakePropRsp = ask(c, &pb::MakePropReq { make_id: item }).await;
                r.life_common_result.unwrap().is_success
            }
            _ => unreachable!(),
        };
        if ok {
            assert_eq!(moved(c).await, [(task, 1, COMPLETED)]);
            return;
        }
        assert_eq!(moved(c).await, [], "a failure counts for nothing");
    }
    panic!("40 tries without a success");
}

#[tokio::test]
async fn cooking_textiles_and_furniture_making_count_a_success() {
    let cook = &game_data().life.skill(LifeType::Cooking).unwrap().recipes[&5_012_001];
    let (_srv, mut c) = one_with(&[COOKING, TEXTILES, FURNITURE_MAKING], |db, pid| {
        life_level(db, pid, LifeType::Cooking, 30);
        life_level(db, pid, LifeType::Sewing, 1);
        life_level(db, pid, LifeType::Making, 8);
        give(db, pid, ENERGY, 10_000);
        for &(item, n) in cook.cost.iter().chain(cook.ingredients.iter()) {
            give(db, pid, item, n * 60);
        }
        give(db, pid, 5_031_001, 3 * 40); // Sewing 5032001
        give(db, pid, 5_042_604, 1); // Making 5042604: its formula, then its materials
        give(db, pid, 20_500_002, 2 * 40);
        give(db, pid, 5_052_005, 4 * 40);
    })
    .await;
    until_made(&mut c, LifeType::Cooking, 5_012_001, COOKING).await;
    until_made(&mut c, LifeType::Sewing, 5_032_001, TEXTILES).await;
    until_made(&mut c, LifeType::Making, 5_042_604, FURNITURE_MAKING).await;
}

#[tokio::test]
async fn a_catch_counts_for_fishing_and_an_empty_cast_does_not() {
    let (_srv, mut c) = one_with(&[FISHING], |db, pid| {
        life_level(db, pid, LifeType::Fishing, 10);
        give(db, pid, 5_021_001, 100);
        give(db, pid, ENERGY, 100);
        give_weapon(db, pid, 1_006_001, 22, 1000);
    })
    .await;
    let mut empty = false;
    for _ in 0..80 {
        let r: pb::FishingRsp = ask(
            &mut c,
            &pb::FishingReq {
                is_cancel: false,
                fishing_box_id: 5_021_001,
                fishing_rod_id: 1_006_001,
                fishing_pond_id: 1_001,
            },
        )
        .await;
        let caught = !r.fishing_event_result.unwrap().fish_infos.is_empty();
        while c.recv_one().await.name != "FishingResultNotice" {}
        if caught {
            assert_eq!(moved(&mut c).await, [(FISHING, 1, COMPLETED)]);
            return;
        }
        assert_eq!(moved(&mut c).await, []);
        empty = true;
    }
    panic!("80 casts without a catch (empty ones: {empty})");
}

/// A gather at the node giving `reward`; its status.
async fn gather(c: &mut Client, reward: i32, is_lucky: bool) -> i32 {
    let r: pb::GatherRsp = ask(
        c,
        &pb::GatherReq {
            gather_item: Some(pb::GatherItem {
                index: 616_735_814,
                reward,
                is_lucky,
            }),
        },
    )
    .await;
    r.status
}

/// The stock gathering tool on the team's leader.
async fn wear_gathering_tool(c: &mut Client) {
    let r: pb::CharacterGatherWeaponUpdateRsp = ask(
        c,
        &pb::CharacterGatherWeaponUpdateReq {
            character_id: CHAR,
            weapon_id: GATHER_TOOL_INSTANCE,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
}

#[tokio::test]
async fn only_a_seaside_gather_counts_for_beachcombing() {
    let (_srv, mut c) = one_with(&[BEACHCOMBING], |_, _| {}).await;
    const WOOD: i32 = 200_000_101;
    assert_eq!(
        gather(&mut c, WOOD, false).await,
        Status::GatherWeaponNotWear as i32
    );
    assert_eq!(moved(&mut c).await, [], "refused");
    wear_gathering_tool(&mut c).await;
    // Flowers, wood, stone, an insect, water.
    for other in [100_100_021, WOOD, 300_000_101, 400_000_101, 500_000_101] {
        assert_eq!(gather(&mut c, other, false).await, Status::Ok as i32);
        assert_eq!(moved(&mut c).await, [], "reward {other}");
    }
    assert_eq!(gather(&mut c, SHELL, false).await, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(BEACHCOMBING, 1, COMPLETED)]);
    assert_eq!(gather(&mut c, SHELL, false).await, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [], "done already");
    let r = claim(&mut c, BEACHCOMBING, pb::EQuestType::RandomEventQuest).await;
    assert_eq!(r.status, Status::Ok as i32);
}

/// A lucky gather gives three shells, and the exploration bag holds them in a field: one time
/// all the same. A quest asking for three ends at the third.
#[tokio::test]
async fn beachcombing_counts_times_and_not_shells() {
    let (_srv, mut c) = one_with(&[], |db, pid| in_progress(db, pid, BEACHCOMBING_3)).await;
    assert_eq!(gather(&mut c, SHELL, true).await, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(BEACHCOMBING_3, 1, IN_PROGRESS)]);
    enter_field(&mut c).await;
    assert_eq!(gather(&mut c, SHELL, false).await, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(BEACHCOMBING_3, 2, IN_PROGRESS)]);
    assert_eq!(gather(&mut c, SHELL, true).await, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(BEACHCOMBING_3, 3, COMPLETED)]);
}

#[tokio::test]
async fn eating_counts_any_food() {
    let (_srv, mut c) = one_with(&[EAT], |db, pid| give(db, pid, 5_013_023, 1)).await;
    let r: pb::ItemUseRsp = ask(
        &mut c,
        &pb::ItemUseReq {
            item_id: 5_013_023,
            num: 1,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(EAT, 1, COMPLETED)]);
}

#[tokio::test]
async fn furniture_an_outfit_and_an_interaction_item_count() {
    let (_srv, mut c) = one_with(&[FURNITURE, OUTFIT_ON, INTERACTION, EMOJI], |db, pid| {
        give(db, pid, 5_040_007, 1); // A stool
        give(db, pid, 2020, 1); // The item of interaction emote 1020 (action 1004)
    })
    .await;
    // Furniture: taken, then put down in the player's own plaza.
    let held: pb::HandingFurnitureRsp =
        ask(&mut c, &pb::HandingFurnitureReq { item_id: 5_040_007 }).await;
    assert_eq!(held.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [], "held, not placed");
    let placed: pb::PlaceFurnitureRsp = ask(
        &mut c,
        &pb::PlaceFurnitureReq {
            furniture_item_id: 5_040_007,
            pos: Some(pb::Vector3 {
                x: 2193,
                z: 440,
                ..Default::default()
            }),
            rot: Some(pb::Vector3 {
                y: 31749,
                ..Default::default()
            }),
            furniture_id: held.furniture_id,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(placed.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(FURNITURE, 1, COMPLETED)]);

    // OutfitPresetUpdateReq completes 522006.
    let r: pb::OutfitPresetUpdateRsp = ask(
        &mut c,
        &pb::OutfitPresetUpdateReq {
            char_id: CHAR,
            preset: Some(pb::OutfitPreset {
                preset_index: 0,
                clothes: OUTFIT,
                ..Default::default()
            }),
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(OUTFIT_ON, 1, COMPLETED)]);

    // An interaction emote's action: no chat emoji.
    enter_field(&mut c).await;
    let r: pb::SendActionRsp = ask(&mut c, &pb::SendActionReq { action_id: 1004 }).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(INTERACTION, 1, COMPLETED)]);
}

#[tokio::test]
async fn a_like_on_another_plaza_counts() {
    let (srv, players) = server_with(&["owner", "visitor"], |db, rows| {
        daily_tasks(db, rows[1].player_id, &[PLAZA_LIKE]);
    })
    .await;
    let owner: &PlayerRow = &players[0].0;
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        channel_label: owner.label,
        ..Default::default()
    })
    .await;
    next_named(&mut c, "SceneDataNotice").await;
    let r: pb::DoLikesRsp = ask(&mut c, &pb::DoLikesReq {}).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(PLAZA_LIKE, 1, COMPLETED)]);
}

#[tokio::test]
async fn a_friend_made_counts_for_whoever_made_it() {
    // `a` applies to `b`, `b` agrees: `b` made the friendship. `c` applies to `a` after `a`
    // applied to `c`: `a` did.
    let (srv, players) = server_with(&["a", "b", "c"], |db, rows| {
        for r in rows {
            daily_tasks(db, r.player_id, &[NEW_FRIEND]);
        }
    })
    .await;
    let mut cs = Vec::new();
    for (row, token) in &players {
        cs.push(login(srv.gate, row, token).await.0);
    }
    let id = |i: usize| players[i].0.player_id;
    let add = |p| pb::FriendAddReq { player_id: p };
    let r: pb::FriendAddRsp = ask(&mut cs[0], &add(id(1))).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(
        moved(&mut cs[0]).await,
        [],
        "an application is no friend yet"
    );
    let r: pb::FriendHandleRsp = ask(
        &mut cs[1],
        &pb::FriendHandleReq {
            player_id: id(0),
            is_agree: true,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut cs[1]).await, [(NEW_FRIEND, 1, COMPLETED)]);
    assert_eq!(
        moved(&mut cs[0]).await,
        [],
        "the applicant's side is changed where they are, not counted"
    );

    let r: pb::FriendAddRsp = ask(&mut cs[2], &add(id(0))).await;
    assert_eq!(r.status, Status::Ok as i32);
    let r: pb::FriendAddRsp = ask(&mut cs[0], &add(id(2))).await;
    assert_eq!(r.status, Status::Ok as i32, "applying back answers it");
    assert_eq!(moved(&mut cs[0]).await, [(NEW_FRIEND, 1, COMPLETED)]);
}

#[test]
fn the_field_tasks_name_every_field_for_each_kind() {
    // 523: a crate, an encounter and an event in each of six fields, each field one the game has.
    let w = &game_data().wishing;
    let q = &game_data().quests;
    let mut got = BTreeSet::new();
    for quest in &w.pools[&523] {
        let cfg = q.quest(*quest).unwrap();
        assert_eq!(cfg.conditions.len(), 1, "{quest}");
        let c = &q.conditions[&cfg.conditions[0]];
        assert!(
            game_data().scenes.contains_key(&c.params[0]),
            "{quest}: field {}",
            c.params[0]
        );
        got.insert((c.kind, c.params[0]));
    }
    let mut want = BTreeSet::new();
    for k in [kind::OPEN_BOX, kind::FINISH_ENCOUNTER, kind::SIDE_QUEST_IN] {
        for field in [1, 2, 3, 5, 1001, 1002] {
            want.insert((k, field));
        }
    }
    assert_eq!(got, want);
}

#[tokio::test]
async fn refused_actions_count_nothing() {
    let (_srv, mut c) = one_with(
        &[PLAZA_LIKE, FURNITURE, OUTFIT_ON, INTERACTION],
        |db, pid| {
            for q in [EMOJI, NEW_FRIEND, ANY_CRATE] {
                in_progress(db, pid, q);
            }
        },
    )
    .await;
    let r: pb::DoLikesRsp = ask(&mut c, &pb::DoLikesReq {}).await;
    assert_eq!(r.status, Status::BadReq as i32, "the own plaza");
    let r: pb::PlaceFurnitureRsp = ask(
        &mut c,
        &pb::PlaceFurnitureReq {
            furniture_item_id: 5_040_007,
            furniture_id: 1,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(r.status, Status::FurnitureNotExist as i32, "holding none");
    let r: pb::OutfitPresetUpdateRsp = ask(
        &mut c,
        &pb::OutfitPresetUpdateReq {
            char_id: CHAR,
            preset: Some(pb::OutfitPreset {
                clothes: OTHER_OUTFIT,
                ..Default::default()
            }),
        },
    )
    .await;
    assert_eq!(r.status, Status::Fail as i32, "not owned");
    let r: pb::SendChatMsgRsp = ask(&mut c, &pb::SendChatMsgReq::default()).await;
    assert_eq!(r.status, Status::BadReq as i32, "empty");
    let r: pb::FriendAddRsp = ask(
        &mut c,
        &pb::FriendAddReq {
            player_id: 4_242_424,
        },
    )
    .await;
    assert_eq!(r.status, Status::PlayerNotFound as i32);
    enter_field(&mut c).await;
    let r: pb::SendActionRsp = ask(&mut c, &pb::SendActionReq { action_id: 1004 }).await;
    assert_eq!(r.status, Status::ActionNotUnlock as i32, "without its item");
    let r: pb::SendActionRsp = ask(&mut c, &pb::SendActionReq { action_id: 101 }).await;
    assert_eq!(
        r.status,
        Status::Ok as i32,
        "anyone's action, no interaction item"
    );
    let r: pb::TreasureBoxOpenRsp = ask(
        &mut c,
        &pb::TreasureBoxOpenReq {
            box_type: TreasureBoxType::Static as i32,
            treasure_box_index: 424_242,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        r.status,
        Status::TreasureBoxNotExist as i32,
        "no such chest"
    );
    assert_eq!(moved(&mut c).await, []);
}

#[tokio::test]
async fn a_count_stops_at_the_tasks_number() {
    let (_srv, mut c) = one_with(&[STAMINA_30], |db, pid| give(db, pid, VITALITY, 100)).await;
    // 100 EXP books: 50 vitality, the task asks 30.
    let r: pb::ItemSweepRsp = ask(
        &mut c,
        &pb::ItemSweepReq {
            item_id: 190,
            count: 100,
            is_sweep: true,
        },
    )
    .await;
    assert_eq!(r.status, Status::Ok as i32);
    assert_eq!(moved(&mut c).await, [(STAMINA_30, 30, COMPLETED)]);
}

#[tokio::test]
async fn fragments_count_as_gained_even_when_turned_into_a_stone_at_once() {
    let (_srv, mut c) = one_with(&[FRAGMENTS_300], |db, pid| give(db, pid, 124, 55)).await;
    enter_field(&mut c).await;
    c.send(&pb::CollectMoonReq {
        moon_id: 11_003_100,
    })
    .await;
    let frames = until(&mut c, "CollectMoonRsp").await;
    assert_eq!(
        frames.last().unwrap().msg::<pb::CollectMoonRsp>().status,
        Status::Ok as i32
    );
    // After the reply: the bag, the task (counted before the conversion), then the conversion.
    let mut after = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == "DailyTaskUpdateNotice";
        after.push(f);
        if done {
            break;
        }
    }
    let converted = after.last().unwrap().msg::<pb::DailyTaskUpdateNotice>();
    assert_eq!(converted.today_converted, 1, "60 reached: a stone");
    let task: Vec<_> = (after.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .map(|q| (q.quest_id, q.conditions[0].progress, q.status))
        .collect();
    assert_eq!(
        task,
        [(FRAGMENTS_300, 5, IN_PROGRESS)],
        "all 5 gained count"
    );
    assert_eq!(
        moved(&mut c).await,
        [],
        "the conversion's spending counts for nothing"
    );
}
