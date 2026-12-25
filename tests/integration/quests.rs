//! Quests: a story is started by the client, its quests move on with what the player does,
//! immediate-reward ones finish at once and start the next, others wait for a claim.

use std::net::SocketAddr;

use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, PlayerRow, System};

use crate::common::{
    Client, before_the_story, explored, finish_story, game_data, give, in_progress, login,
    login_main, next_named, server, server_with, try_named,
};

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

/// The first story (1000001): quest 100011, a talk [npc 10002, talk 1000112]; immediate.
const FIRST_STORY_QUEST: u32 = 100011;
/// A delegation: kill monster 1014 ten times, then claim (reward 401002).
const HUNT: u32 = 401002;
/// A side quest: finish field mission 110030, then claim.
const SIDE: u32 = 301011;

async fn accept(c: &mut Client, quest_id: u32) -> pb::AcceptQuestRsp {
    c.send(&pb::AcceptQuestReq {
        quest_id,
        ..Default::default()
    })
    .await;
    next_named(c, "AcceptQuestRsp").await.msg()
}

async fn claim(c: &mut Client, quest_id: u32) -> pb::ClaimQuestRewardRsp {
    c.send(&pb::ClaimQuestRewardReq {
        quest_id,
        ..Default::default()
    })
    .await;
    next_named(c, "ClaimQuestRewardRsp").await.msg()
}

async fn notice(c: &mut Client) -> Vec<pb::Quest> {
    next_named(c, "QuestNotice")
        .await
        .msg::<pb::QuestNotice>()
        .quests
}

#[tokio::test]
async fn a_story_quest_finishes_on_its_talk_and_starts_the_next() {
    let (srv, players) = server_with(&["a"], |db, p| before_the_story(db, p[0].player_id)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    let r = accept(&mut c, FIRST_STORY_QUEST).await;
    assert_eq!(r.status, Status::Ok as i32);
    let q = r.quest.unwrap();
    assert_eq!((q.quest_id, q.status), (FIRST_STORY_QUEST, IN_PROGRESS));
    assert_eq!(q.conditions[0].condition_id, 11000111);

    c.send(&pb::NpcTalkReq {
        id: 11000111, // The condition: what the client sends when the talk ends
        talk_type: pb::npc_talk_req::NpcTalkType::Npc as i32,
    })
    .await;
    let talk = next_named(&mut c, "NpcTalkRsp")
        .await
        .msg::<pb::NpcTalkRsp>();
    assert_eq!(talk.status, Status::Ok as i32);
    let changed = notice(&mut c).await;
    let done = changed
        .iter()
        .find(|q| q.quest_id == FIRST_STORY_QUEST)
        .unwrap();
    assert_eq!((done.status, done.complete_count), (FINISH, 1));
    let next = changed.iter().find(|q| q.quest_id == 100012).unwrap();
    assert_eq!(next.status, IN_PROGRESS, "the group's next quest");

    // Taken quests, quests inside a group and stories out of order are refused.
    assert_eq!(
        accept(&mut c, FIRST_STORY_QUEST).await.status,
        Status::BadReq as i32,
        "done"
    );
    let running = accept(&mut c, 100012).await.status;
    assert_eq!(running, Status::AlreadyAcceptQuest as i32);
    let inside = accept(&mut c, 100013).await.status;
    assert_eq!(inside, Status::BadReq as i32, "inside its group");
    assert_eq!(
        accept(&mut c, 100021).await.status,
        Status::PreStoryNotFinish as i32
    );
    // Immediate-reward quests have nothing to claim.
    assert_eq!(
        claim(&mut c, FIRST_STORY_QUEST).await.status,
        Status::CfgNotFound as i32
    );

    // The state is kept.
    drop(c);
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let quests = main.quest_detail.unwrap().quests;
    let status = |id: u32| quests.iter().find(|q| q.quest_id == id).map(|q| q.status);
    assert_eq!(
        (status(FIRST_STORY_QUEST), status(100012)),
        (Some(FINISH), Some(IN_PROGRESS))
    );
}

/// A quest is taken once: again while it is in progress, or completed and not yet claimed, says
/// so; once it is finished, for good, it is a bad request.
#[tokio::test]
async fn a_quest_taken_is_not_taken_again() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let taken = Status::AlreadyAcceptQuest as i32;
    assert_eq!(accept(&mut c, HUNT).await.status, Status::Ok as i32);
    let again = accept(&mut c, HUNT).await;
    assert_eq!(again.status, taken, "in progress");
    assert!(again.quest.is_none());
    for _ in 0..10 {
        c.send(&pb::MonsterDeadReq {
            monster_id: 1014,
            ..Default::default()
        })
        .await;
        next_named(&mut c, "MonsterDeadRsp").await;
    }
    assert_eq!(accept(&mut c, HUNT).await.status, taken, "completed");
    assert_eq!(claim(&mut c, HUNT).await.status, Status::Ok as i32);
    let limit = game_data().quests.quest(HUNT).unwrap().limit;
    assert_eq!(limit, 1);
    let r = accept(&mut c, HUNT).await;
    assert_eq!(r.status, Status::BadReq as i32, "finished");
}

/// The first story of every chapter after the prologue: refused while the chapter before is not
/// finished, whatever is explored; then while its field is explored less than the chapter asks,
/// one thing short of it; then taken. A story inside a chapter names the story before it.
#[tokio::test]
async fn a_chapter_opens_after_the_one_before_and_with_its_field_explored() {
    let data = game_data();
    let quests = &data.quests;
    let mut firsts: Vec<_> = (quests.stories.values())
        .filter(|s| {
            let before = s.pre.and_then(|pre| quests.stories.get(&pre));
            s.chapter != 0 && before.is_some_and(|p| p.chapter != s.chapter)
        })
        .collect();
    firsts.sort_by_key(|s| s.id);
    let asked: Vec<_> = firsts.iter().filter_map(|s| s.explored).collect();
    assert_eq!(
        asked,
        [
            (1, 10),
            (1, 25),
            (2, 20),
            (3, 20),
            (1002, 3),
            (1001, 3),
            (5, 3),
            (1003, 3)
        ]
    );
    // The fewest things that are that percent, rounded as the map rounds it.
    let enough = |(scene, percent): (u32, u32)| {
        let total = data.scene_progress.total(scene);
        let share = |n: u32| (f64::from(n) / f64::from(total) * 10_000.0).round() / 100.0;
        (0..=total)
            .find(|&n| share(n) >= f64::from(percent))
            .unwrap()
    };
    assert_eq!((enough((1, 10)), enough((1, 25))), (46, 114), "of 456");

    let names: Vec<String> = (firsts.iter())
        .flat_map(|s| ["before", "short", "open"].map(|n| format!("{n}{}", s.id)))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (rows, story) in rows.chunks(3).zip(&firsts) {
            let asked = story.explored.unwrap();
            for (row, less) in rows.iter().zip([0, 1, 0]) {
                db.set_level_exp(row.player_id, 100, 0).unwrap();
                explored(db, row.player_id, asked.0, enough(asked) - less);
            }
            for row in &rows[1..] {
                finish_story(db, row.player_id, story.pre.unwrap());
            }
        }
    })
    .await;
    for (players, story) in players.chunks(3).zip(&firsts) {
        for ((row, token), want) in players.iter().zip([
            Status::PreChapterNotFinish,
            Status::MapCompletenessNotEnough,
            Status::Ok,
        ]) {
            let (mut c, _) = login(srv.gate, row, token).await;
            let r = accept(&mut c, story.id).await;
            assert_eq!(r.status, want as i32, "story {}", story.id);
            assert_eq!(r.quest.is_some(), want == Status::Ok);
        }
    }
    // The story before is named inside a chapter (its second, the first not done) and by a story
    // no chapter lists.
    assert_eq!(quests.stories[&1_000_401].chapter, 0);
    let (mut c, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    for story in [1_000_102, 1_000_401] {
        let r = accept(&mut c, story).await;
        assert_eq!(r.status, Status::PreStoryNotFinish as i32, "{story}");
    }
}

#[tokio::test]
async fn kills_count_up_and_the_reward_is_claimed() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(accept(&mut c, HUNT).await.status, Status::Ok as i32);
    assert_eq!(
        claim(&mut c, HUNT).await.status,
        Status::QuestNotFinish as i32
    );
    for n in 1..=10 {
        c.send(&pb::MonsterDeadReq {
            monster_id: 1014,
            ..Default::default()
        })
        .await;
        let q = notice(&mut c).await.remove(0);
        assert_eq!(q.conditions[0].progress, n);
        assert_eq!(q.status, if n == 10 { COMPLETED } else { IN_PROGRESS });
    }
    // Another monster counts for nothing: no notice.
    c.send(&pb::MonsterDeadReq {
        monster_id: 1015,
        ..Default::default()
    })
    .await;
    next_named(&mut c, "MonsterDeadRsp").await;
    assert!(try_named(&mut c, "QuestNotice", 200).await.is_none());

    let r = claim(&mut c, HUNT).await;
    assert_eq!(r.status, Status::Ok as i32);
    let q = r.quest.unwrap();
    assert_eq!((q.status, q.complete_count), (FINISH, 1));
    assert!(
        r.items
            .iter()
            .any(|i| i.main_item.as_ref().is_some_and(|m| m.item_id == 9131)),
        "{:?}",
        r.items
    );
    assert_eq!(
        claim(&mut c, HUNT).await.status,
        Status::QuestNotFinish as i32
    );
}

#[tokio::test]
async fn a_finished_field_mission_counts_and_is_kept_in_the_scene() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(accept(&mut c, SIDE).await.status, Status::Ok as i32);
    for state in [pb::BattleState::Start, pb::BattleState::Finish] {
        c.send(&pb::FlagBattleStateUpdateReq {
            battle_id: 110030,
            battle_state: state as i32,
            ..Default::default()
        })
        .await;
        let r = next_named(&mut c, "FlagBattleStateUpdateRsp")
            .await
            .msg::<pb::FlagBattleStateUpdateRsp>();
        let d = r.battle_data.unwrap();
        assert_eq!((d.battle_id, d.state), (110030, state as i32));
    }
    let q = notice(&mut c).await.remove(0);
    assert_eq!((q.quest_id, q.status), (SIDE, COMPLETED));
    let r = claim(&mut c, SIDE).await;
    assert_eq!(r.status, Status::Ok as i32);
    let got =
        |id: u32| (r.items.iter()).any(|i| i.main_item.as_ref().is_some_and(|m| m.item_id == id));
    assert!(
        got(101) && got(20001),
        "reward 2000310 and the first reward, weapon attachment 20001: {:?}",
        r.items
    );

    drop(c);
    let (_c, frames) = login(srv.gate, &players[0].0, &players[0].1).await;
    let scene = frames
        .iter()
        .find(|f| f.name == "SceneDataNotice")
        .unwrap()
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let flag = scene.flags.iter().find(|f| f.battle_id == 110030).unwrap();
    assert_eq!(
        (flag.state, flag.finish_times),
        (pb::BattleState::Finish as i32, 1)
    );
}

fn status_of(quests: &[pb::Quest], id: u32) -> Option<i32> {
    quests.iter().find(|q| q.quest_id == id).map(|q| q.status)
}

/// A new player's talks to Zoe as the client sends them: the
/// scene's trigger (Mechanism 1000111, a resource of quest 100011) moves nothing, the dialog
/// id (1000112) is never what counts, and the talk naming the condition finishes the quest.
#[tokio::test]
async fn the_talk_to_zoe_as_the_client_sends_it_finishes_the_first_quest() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(
        accept(&mut c, FIRST_STORY_QUEST).await.status,
        Status::Ok as i32
    );
    use pb::npc_talk_req::NpcTalkType::{Mechanism, Npc};
    let talk = async |c: &mut Client, id, kind: pb::npc_talk_req::NpcTalkType| {
        c.send(&pb::NpcTalkReq {
            id,
            talk_type: kind as i32,
        })
        .await;
        next_named(c, "NpcTalkRsp").await;
    };
    talk(&mut c, 1000111, Mechanism).await;
    talk(&mut c, 1000112, Mechanism).await;
    talk(&mut c, 1000112, Npc).await;
    assert!(c.silent(300).await, "only the condition's talk counts");
    talk(&mut c, 11000111, Npc).await;
    let changed = notice(&mut c).await;
    assert_eq!(status_of(&changed, FIRST_STORY_QUEST), Some(FINISH));
    assert_eq!(status_of(&changed, 100012), Some(IN_PROGRESS));
}

/// First Steps' quest 100023 (EAchieveCondition 43 AreaUlockNum, [scene 1], count 1) moves on
/// when an area of scene 1 is unlocked; an area of another scene, refused there, moves nothing.
#[tokio::test]
async fn an_area_unlocked_in_its_scene_moves_first_steps() {
    let (srv, players) = server_with(&["a"], |db, p| in_progress(db, p[0].player_id, 100023)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    crate::common::enter_field(&mut c).await; // Scene 1
    let areas = &crate::common::game_data().areas;
    let unlock = async |c: &mut Client, area_id| {
        c.send(&pb::AreaUnlockReq { area_id }).await;
        next_named(c, "AreaUnlockRsp")
            .await
            .msg::<pb::AreaUnlockRsp>()
            .status
    };
    assert_eq!(unlock(&mut c, areas[&2][0]).await, Status::BadReq as i32);
    assert!(c.silent(300).await, "an area of scene 2 moves nothing");
    assert_eq!(unlock(&mut c, areas[&1][0]).await, Status::Ok as i32);
    let changed = notice(&mut c).await;
    assert_eq!(status_of(&changed, 100023), Some(FINISH));
    assert_eq!(status_of(&changed, 100024), Some(IN_PROGRESS));
}

/// Story 3's quest 100032 (EAchieveCondition 44 ItemNum, [item 101000000], count 1) is met by
/// holding the item: at once when it starts if the player has it, else it waits.
#[tokio::test]
async fn an_item_held_meets_its_condition_when_the_quest_starts() {
    const UNLOCK_ITEM: u32 = 101000000;
    let (srv, players) = server_with(&["has", "lacks"], |db, p| {
        for row in p {
            in_progress(db, row.player_id, 100031);
        }
        give(db, p[0].player_id, UNLOCK_ITEM, 1);
    })
    .await;
    for (i, want) in [(0, FINISH), (1, IN_PROGRESS)] {
        let (mut c, _) = login(srv.gate, &players[i].0, &players[i].1).await;
        c.send(&pb::NpcTalkReq {
            id: 11000311, // 100031: a quest talk [npc 10005, dialog 1000312], its condition
            ..Default::default()
        })
        .await;
        let changed = notice(&mut c).await;
        assert_eq!(status_of(&changed, 100031), Some(FINISH));
        assert_eq!(status_of(&changed, 100032), Some(want), "player {i}");
    }
}

/// A finished story's reward is claimed by the story id, as a new player's client sent it after
/// story 1 ({1000001, main}): its Story.Reward once, kept in the chapter's rewardedStoryIds
/// (the main data lists it); refused before the story is done and when claimed again.
#[tokio::test]
async fn a_finished_story_pays_its_reward_once() {
    const STORY: u32 = 1_000_001;
    const CHAPTER: u32 = 10_000;
    let (srv, players) = server_with(&["done", "not"], |db, p| {
        finish_story(db, p[0].player_id, STORY)
    })
    .await;
    let claim_story = async |c: &mut Client| {
        c.send(&pb::ClaimQuestRewardReq {
            quest_id: STORY,
            quest_type: pb::EQuestType::MainQuest as i32,
        })
        .await;
        next_named(c, "ClaimQuestRewardRsp")
            .await
            .msg::<pb::ClaimQuestRewardRsp>()
    };
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        claim_story(&mut c).await.status,
        Status::QuestNotFinish as i32
    );
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = claim_story(&mut c).await;
    assert_eq!(r.status, Status::Ok as i32);
    assert!(!r.items.is_empty(), "the story's reward");
    // The client (QuestSystem.OnReceiveQuestReward) reads rsp.quest before showing the reward
    // and refreshing the quest menu: a quest of the Quest table, Finished.
    let q = r.quest.expect("the story's last quest");
    assert!(
        crate::common::game_data()
            .quests
            .quest(q.quest_id)
            .is_some(),
        "a Quest table id: {}",
        q.quest_id
    );
    assert_eq!(q.status, pb::QuestStatus::Finish as i32);
    assert_eq!(
        claim_story(&mut c).await.status,
        Status::AlreadyGotReward as i32
    );
    drop(c);
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let chapters = main.quest_detail.unwrap().chapters;
    assert!(
        chapters
            .iter()
            .any(|ch| ch.chapter_id == CHAPTER && ch.rewarded_story_ids == [STORY]),
        "{chapters:?}"
    );
}

/// Story 1000005's quest 100053: two condition sets, the "(Optional)" field mission 110210
/// (condition 11000531, its resource opening flag 11021 in scene 1) or the mechanism 1000532
/// (condition 11000532). Either one does the quest, as the client reckons: it offers
/// the story's reward then.
const EITHER: u32 = 100_053;
const MISSION_FLAG: u32 = 11_021;

/// Quest 100053 left as a player's was saved: the mechanism met, the mission in progress.
fn mechanism_met(db: &Db, player_id: u32) {
    let q = pb::Quest {
        quest_id: EITHER,
        conditions: vec![
            pb::Condition {
                condition_id: 11_000_531,
                status: IN_PROGRESS,
                ..Default::default()
            },
            pb::Condition {
                condition_id: 11_000_532,
                progress: 1,
                status: COMPLETED,
            },
        ],
        status: IN_PROGRESS,
        bonus_times: 1,
        ..Default::default()
    };
    db.put_record(
        player_id,
        System::Quests,
        0,
        EITHER.into(),
        &q.encode_to_vec(),
    )
    .unwrap();
}

/// The open flags announced after the main data, one notice each.
async fn announced_flags(c: &mut Client) -> Vec<u32> {
    let mut flags = Vec::new();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        if f.name == "FlagUnlockAddNotice" {
            flags.extend(f.msg::<pb::FlagUnlockAddNotice>().flag_ids);
        }
    }
    flags
}

#[tokio::test]
async fn one_condition_set_met_does_the_quest_and_closes_the_others_flag() {
    let (srv, players) = server_with(&["a"], |db, p| in_progress(db, p[0].player_id, EITHER)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(announced_flags(&mut c).await, [MISSION_FLAG]);

    // The field lists it.
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 1,
        ..Default::default()
    })
    .await;
    let field = next_named(&mut c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    assert!(
        field.flag_ids.contains(&MISSION_FLAG),
        "{:?}",
        field.flag_ids
    );

    // The mechanism, as the client sent it.
    c.send(&pb::NpcTalkReq {
        id: 1_000_532,
        talk_type: pb::npc_talk_req::NpcTalkType::Mechanism as i32,
    })
    .await;
    let changed = notice(&mut c).await;
    assert_eq!(status_of(&changed, EITHER), Some(FINISH));
    assert_eq!(status_of(&changed, 100_054), Some(IN_PROGRESS));
    let closed = next_named(&mut c, "FlagUnLockRemoveNotice")
        .await
        .msg::<pb::FlagUnLockRemoveNotice>();
    assert_eq!(closed.flag_ids, [MISSION_FLAG]);
}

#[tokio::test]
async fn a_quest_saved_with_a_set_met_is_settled_at_login() {
    let (srv, players) = server_with(&["a"], |db, p| mechanism_met(db, p[0].player_id)).await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let saved = main.quest_detail.unwrap().quests;
    assert_eq!(status_of(&saved, EITHER), Some(IN_PROGRESS), "as saved");
    let changed = notice(&mut c).await;
    assert_eq!(status_of(&changed, EITHER), Some(FINISH));
    assert_eq!(status_of(&changed, 100_054), Some(IN_PROGRESS));
}

/// The frames a request moved: everything up to the reply of a request sent after it.
async fn frames_after(c: &mut Client) -> Vec<crate::common::Frame> {
    c.send(&pb::PlayerVitalityReq {}).await;
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        let done = f.name == "PlayerVitalityRsp" && f.head.packet_id.is_some();
        got.push(f);
        if done {
            return got;
        }
    }
}

/// The mails a request sent: (template, attachments); a story's gift is template 14
/// "Memories of Explorations", kept until deleted.
fn mailed(frames: &[crate::common::Frame]) -> Vec<(u32, Vec<(u32, i64)>)> {
    frames
        .iter()
        .filter(|f| f.name == "ReceiveMailNotice")
        .map(|f| {
            let m = f.msg::<pb::ReceiveMailNotice>().mail.unwrap();
            assert_eq!(m.overdue_day, 0, "no expiry");
            let items = m.items.iter().map(|i| (i.item_id, i.num)).collect();
            (m.model_id, items)
        })
        .collect()
}

/// A story done the first time mails its commemorative gift (Reward.json, its reward + 1000):
/// story 1000008 ends with quest 100098 (Mechanism 1000981) -> imprint 11200 (2010108 ->
/// 2011108). Story 1000007 (ends with 100075, Mechanism 1000751) has no gift, and a quest in
/// the middle of a story (100087, a talk) ends no story: no mail for either.
#[tokio::test]
async fn a_story_done_mails_its_commemorative_footage_once() {
    let (srv, players) = server_with(&["s8", "s7", "mid"], |db, rows| {
        in_progress(db, rows[0].player_id, 100_098);
        in_progress(db, rows[1].player_id, 100_075);
        in_progress(db, rows[2].player_id, 100_087);
    })
    .await;
    let mechanism = pb::npc_talk_req::NpcTalkType::Mechanism as i32;
    let cases = [
        (0, 1_000_981, mechanism, vec![(14, vec![(11_200, 1)])]),
        (1, 1_000_751, mechanism, vec![]),
        (
            2,
            11_000_871,
            pb::npc_talk_req::NpcTalkType::Npc as i32,
            vec![],
        ),
    ];
    for (i, id, talk_type, want) in cases {
        let (mut c, _) = login(srv.gate, &players[i].0, &players[i].1).await;
        c.send(&pb::NpcTalkReq { id, talk_type }).await;
        let frames = frames_after(&mut c).await;
        let quests: Vec<_> = frames
            .iter()
            .filter(|f| f.name == "QuestNotice")
            .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
            .collect();
        assert!(
            quests.iter().any(|q| q.status == FINISH),
            "player {i}: the quest finished"
        );
        assert_eq!(mailed(&frames), want, "player {i}");
        if i == 0 {
            // Talking again finishes nothing more and mails nothing more.
            c.send(&pb::NpcTalkReq { id, talk_type }).await;
            assert_eq!(mailed(&frames_after(&mut c).await), []);
        }
    }
}

/// A story whose gift repeats imprints already had (1000209 mails 11290, 11270, 11280; 1000201
/// gave 11270 and 11280): the mail still holds all three, and claiming gives each as a new
/// imprint, the repeated ones too. 1000209 ends with 102094: entering the plaza (GoSomeScene
/// 9999).
#[tokio::test]
async fn a_story_gift_repeating_imprints_gives_them_again() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        in_progress(db, pid, 102_094);
        for had in [11_270, 11_280] {
            db.put_record(pid, System::CollectedItems, 0, had, &[])
                .unwrap();
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: 9999,
        ..Default::default()
    })
    .await;
    let mails = mailed(&frames_after(&mut c).await);
    assert_eq!(
        mails,
        [(14, vec![(11_290, 1), (11_270, 1), (11_280, 1)])],
        "the whole gift"
    );
    c.send(&pb::GetMailsReq::default()).await;
    let mail_id = next_named(&mut c, "GetMailsRsp")
        .await
        .msg::<pb::GetMailsRsp>()
        .mails
        .iter()
        .find(|m| m.model_id == 14)
        .unwrap()
        .mail_id;
    c.send(&pb::OperateMailsReq {
        operate_type: pb::MailOperateType::Claim as i32,
        mail_id,
    })
    .await;
    let claim = next_named(&mut c, "OperateMailsRsp")
        .await
        .msg::<pb::OperateMailsRsp>();
    let posters: Vec<(u32, u32)> = (claim
        .claim_result
        .iter()
        .filter_map(|d| d.main_item.as_ref()))
    .filter_map(|m| match &m.item {
        Some(pb::item_info::Item::Poster(p)) => Some((m.item_id, p.instance_id)),
        _ => None,
    })
    .collect();
    let mut ids: Vec<u32> = posters.iter().map(|p| p.0).collect();
    ids.sort_unstable();
    assert_eq!(ids, [11_270, 11_280, 11_290], "three new imprints");
    let instances: std::collections::BTreeSet<u32> = posters.iter().map(|p| p.1).collect();
    assert_eq!(instances.len(), 3, "each its own instance: {posters:?}");
}

/// The door by the Fantasy Castle (map 1001) opens with a past event's quest: at login everyone
/// has it done, without a reward. A record already done stays as it is.
#[tokio::test]
async fn the_event_door_of_the_snowdome_is_open_for_everyone() {
    const DOOR: u32 = 910_112;
    let record = |status: i32, times: u32| pb::Quest {
        quest_id: DOOR,
        status,
        complete_count: times,
        conditions: vec![pb::Condition {
            condition_id: 19_101_121,
            progress: times,
            status,
        }],
        ..Default::default()
    };
    let before = [None, Some(record(IN_PROGRESS, 0)), Some(record(FINISH, 3))];
    let held = before.clone();
    let (srv, players) = server_with(&["lacks", "started", "done"], move |db, rows| {
        for (row, quest) in rows.iter().zip(&held) {
            if let Some(q) = quest {
                let kept = q.encode_to_vec();
                db.put_record(row.player_id, System::Quests, 0, DOOR.into(), &kept)
                    .unwrap();
            }
        }
    })
    .await;
    for ((player, token), before) in players.iter().zip(before) {
        let want = before
            .filter(|q| q.status == FINISH)
            .unwrap_or_else(|| record(FINISH, 1));
        for turn in ["first login", "second login"] {
            let (_c, main, frames) = login_main(srv.gate, player, token).await;
            let quests = main.quest_detail.unwrap().quests;
            let door: Vec<_> = quests.iter().filter(|q| q.quest_id == DOOR).collect();
            assert_eq!(door.len(), 1, "{turn}");
            let (q, c) = (door[0], &door[0].conditions);
            assert_eq!(
                (q.status, q.complete_count, c),
                (want.status, want.complete_count, &want.conditions),
                "{turn}"
            );
            assert!(mailed(&frames).is_empty(), "{turn}: no reward by mail");
            let told = (frames.iter().filter(|f| f.name == "QuestNotice"))
                .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
                .any(|q| q.quest_id == DOOR);
            assert!(!told, "{turn}: only main data lists it");
        }
    }
}

const QUEST_100094: u32 = 100_094; // A talk [npc 10005, talk 1000942]; immediate
const DAILY_EVENTS: u32 = 100_000_031; // Quest 100094's reward (pool 652)
/// Game Hall, Photo Wall, Wishing Tree, Daily Quests, Plaza Outfit Save: no table gives them.
const FEATURES: [u32; 5] = [
    100_000_043,
    100_000_044,
    100_000_045,
    100_000_046,
    100_000_047,
];

/// Quest 100094 in the player's records: in progress, finished `done_before` times so far.
fn at_100094(db: &Db, player_id: u32, done_before: u32) {
    let q = pb::Quest {
        quest_id: QUEST_100094,
        conditions: vec![pb::Condition {
            condition_id: 11_000_941,
            progress: 0,
            status: IN_PROGRESS,
        }],
        status: IN_PROGRESS,
        complete_count: done_before,
        bonus_times: 1,
        activity_id: 0,
    };
    db.put_record(
        player_id,
        System::Quests,
        0,
        QUEST_100094.into(),
        &q.encode_to_vec(),
    )
    .unwrap();
}

/// Talk to an NPC for a talk condition (the condition id, as the client sends it): the quest
/// finishes.
async fn talk(c: &mut Client, id: u32) {
    c.send(&pb::NpcTalkReq {
        id,
        talk_type: pb::npc_talk_req::NpcTalkType::Npc as i32,
    })
    .await;
    let r = next_named(c, "NpcTalkRsp").await.msg::<pb::NpcTalkRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let done = notice(c).await;
    assert!(done.iter().any(|q| q.status == FINISH), "{done:?}");
}

/// A fresh login's bag: (Daily Events, each of the five features).
async fn unlocks(gate: SocketAddr, player: &(PlayerRow, String)) -> (i64, [i64; 5]) {
    let (_c, _, frames) = login_main(gate, &player.0, &player.1).await;
    let held = |item| crate::common::held(&frames, item);
    (held(DAILY_EVENTS), FEATURES.map(held))
}

/// Story quest 100094's first finish opens Daily Events (its reward) and the five features no
/// table gives; not before, not for another quest.
#[tokio::test]
async fn the_features_open_with_quest_100094() {
    let (srv, players) = server_with(&["first", "other"], |db, p| {
        at_100094(db, p[0].player_id, 0);
    })
    .await;
    assert_eq!(
        unlocks(srv.gate, &players[0]).await,
        (0, [0; 5]),
        "in progress: not yet"
    );

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    talk(&mut c, 11_000_941).await;
    drop(c);
    assert_eq!(
        unlocks(srv.gate, &players[0]).await,
        (1, [1; 5]),
        "first finish: all six"
    );
    assert_eq!(
        unlocks(srv.gate, &players[0]).await,
        (1, [1; 5]),
        "logged in again: one each"
    );

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        accept(&mut c, FIRST_STORY_QUEST).await.status,
        Status::Ok as i32
    );
    talk(&mut c, 11_000_111).await;
    drop(c);
    assert_eq!(
        unlocks(srv.gate, &players[1]).await,
        (0, [0; 5]),
        "another quest"
    );
}

/// A player who finished quest 100094 before the five came with it (only the Wishing Tree)
/// gets the four missing at login, once; one who has all five gets nothing more; one who never
/// finished it gets none. Finishing it again gives no second set.
#[tokio::test]
async fn players_who_finished_100094_before_get_the_owed_features() {
    let (srv, players) = server_with(&["tree_only", "all", "never", "again"], |db, p| {
        at_100094(db, p[0].player_id, 1);
        give(db, p[0].player_id, DAILY_EVENTS, 1);
        give(db, p[0].player_id, 100_000_045, 1);
        at_100094(db, p[1].player_id, 1);
        for item in FEATURES {
            give(db, p[1].player_id, item, 1);
        }
        at_100094(db, p[3].player_id, 1);
    })
    .await;
    assert_eq!(
        unlocks(srv.gate, &players[0]).await,
        (1, [1; 5]),
        "the four owed, Wishing Tree once"
    );
    assert_eq!(
        unlocks(srv.gate, &players[0]).await,
        (1, [1; 5]),
        "logged in again: no more"
    );
    assert_eq!(
        unlocks(srv.gate, &players[1]).await,
        (0, [1; 5]),
        "had them all: unchanged"
    );
    assert_eq!(
        unlocks(srv.gate, &players[2]).await,
        (0, [0; 5]),
        "never finished it"
    );

    // Finished before, finished again: the owed five at login, then the quest's reward only.
    let (mut c, _) = login(srv.gate, &players[3].0, &players[3].1).await;
    talk(&mut c, 11_000_941).await;
    drop(c);
    let (_, features) = unlocks(srv.gate, &players[3]).await;
    assert_eq!(features, [1; 5], "one each, not two");
}
