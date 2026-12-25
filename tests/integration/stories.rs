//! Every main story played from its first quest to its last, each condition met by the request
//! the client sends for it: a quest talk as an Npc talk naming the condition (as the client
//! sends its talks to Zoe), a mechanism as a Mechanism talk with its id, a scene by entering it,
//! a field mission, encounter or dungeon by finishing it, a monster by killing it, a recruitment
//! step by a pull, an area step by unlocking an area of the scene, and an item step by holding
//! the item (given up front).
//!
//! Each story gets a player of its own whose story before it is finished, so one story that
//! stops does not hide the ones after it. The stories known to stop are listed with why: a
//! story that newly stops fails the test, and so does a listed one that now plays through.

use std::collections::{BTreeMap, HashMap};

use bugfield::gamedata::quests::{Condition, Story, kind};
use bugfield::proto::{Status, pb};
use bugfield::store::Db;

use crate::common::{
    CHAR, Client, explored, finish_story, game_data, give, login, next_named, server_with, shut,
};

/// Stories that stop before their end, and why.
const STOPS: &[(u32, &str)] = &[
    (
        1000008,
        "quest 100086: CookingNum (168), cooking is not built",
    ),
    (
        1000009,
        "quest 100093: SceneExplore (113), exploring is not built",
    ),
];

/// Regular recruitment and its ticket (as the gacha tests).
const GACHA: u32 = 2000;
const TICKET: u32 = 104;

const FINISH: i32 = pb::QuestStatus::Finish as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;

#[tokio::test]
async fn every_story_can_be_played_to_its_end() {
    let data = game_data();
    let mut stories: Vec<&Story> = data.quests.stories.values().collect();
    stories.sort_by_key(|s| s.id);
    let names: Vec<String> = stories.iter().map(|s| format!("s{}", s.id)).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (row, story) in rows.iter().zip(&stories) {
            let pid = row.player_id;
            db.set_level_exp(pid, 100, 0).unwrap();
            shut_by(db, pid, story);
            if let Some(pre) = story.pre {
                finish_story(db, pid, pre);
            }
            if let Some((scene, _)) = story.explored {
                explored(db, pid, scene, data.scene_progress.total(scene));
            }
            for item in held_items(story) {
                give(db, pid, item, 1);
            }
            give(db, pid, TICKET, 10);
        }
    })
    .await;
    let mut stopped = BTreeMap::new();
    for (story, (p, token)) in stories.iter().zip(&players) {
        let (mut c, _) = login(srv.gate, p, token).await;
        if let Err(why) = play(&mut c, story).await {
            stopped.insert(story.id, why);
        }
    }
    let known: BTreeMap<u32, String> = STOPS.iter().map(|&(s, w)| (s, w.to_owned())).collect();
    assert_eq!(
        stopped.keys().collect::<Vec<_>>(),
        known.keys().collect::<Vec<_>>(),
        "stories that stop (now: {stopped:#?})"
    );
}

/// The fields a story itself opens are shut before it.
fn shut_by(db: &Db, player_id: u32, story: &Story) {
    let data = game_data();
    let group = data.quests.quest(story.quest).unwrap().group;
    for (&scene, gate) in &data.gates.fields {
        if data.quests.groups[&group].contains(&gate.quest) {
            shut(db, player_id, scene);
        }
    }
}

/// The items a story's ItemNum conditions ask the player to hold.
fn held_items(story: &Story) -> Vec<u32> {
    let q = &game_data().quests;
    let group = q.quest(story.quest).unwrap().group;
    q.groups[&group]
        .iter()
        .flat_map(|id| &q.quest(*id).unwrap().conditions)
        .filter_map(|c| q.conditions.get(c))
        .filter(|c| c.kind == kind::ITEM_NUM)
        .filter_map(|c| c.params.first().copied())
        .collect()
}

/// Accept the story and meet every condition of each quest's first condition set, quest by
/// quest in its group.
async fn play(c: &mut Client, story: &Story) -> Result<(), String> {
    let q = &game_data().quests;
    c.send(&pb::AcceptQuestReq {
        quest_id: story.quest,
        ..Default::default()
    })
    .await;
    ok(
        "accept",
        reply::<pb::AcceptQuestRsp>(c, "AcceptQuestRsp")
            .await
            .status,
    )?;
    let mut areas = HashMap::new();
    let mut id = story.quest;
    loop {
        let cfg = q.quest(id).unwrap();
        let first_set = cfg.sets.first().map_or(&cfg.conditions, |s| &s.conditions);
        for cond in first_set {
            let cond = &q.conditions[cond];
            for _ in 0..cond.count {
                meet(c, cond, &mut areas)
                    .await
                    .map_err(|why| format!("quest {id}: kind {} {why}", cond.kind))?;
            }
        }
        match status(c, id).await {
            Some(FINISH) => {}
            Some(COMPLETED) => {
                c.send(&pb::ClaimQuestRewardReq {
                    quest_id: id,
                    ..Default::default()
                })
                .await;
                let r = reply::<pb::ClaimQuestRewardRsp>(c, "ClaimQuestRewardRsp").await;
                ok(&format!("quest {id}: claim"), r.status)?;
            }
            other => {
                let kinds: Vec<u32> = (q.quest(id).unwrap().conditions.iter())
                    .map(|c| q.conditions[c].kind)
                    .collect();
                return Err(format!(
                    "quest {id}: kinds {kinds:?} met, quest still {other:?}"
                ));
            }
        }
        match q.next_in_group(id) {
            Some(next) => id = next,
            None => return Ok(()),
        }
    }
}

/// Send what meets one count of a condition.
async fn meet(
    c: &mut Client,
    cond: &Condition,
    areas: &mut HashMap<u32, usize>,
) -> Result<(), String> {
    let first = cond.params.first().copied().unwrap_or(0);
    match cond.kind {
        kind::QUEST_TALK | kind::MECHANISM => {
            use pb::npc_talk_req::NpcTalkType::{Mechanism, Npc};
            let (id, talk) = match cond.kind {
                kind::QUEST_TALK => (cond.id, Npc),
                _ => (first, Mechanism),
            };
            c.send(&pb::NpcTalkReq {
                id,
                talk_type: talk as i32,
            })
            .await;
            ok(
                "talk",
                reply::<pb::NpcTalkRsp>(c, "NpcTalkRsp").await.status,
            )
        }
        kind::GO_SOME_SCENE => {
            c.send(&pb::ChangeSceneChannelReq {
                scene_id: first,
                ..Default::default()
            })
            .await;
            let r = reply::<pb::ChangeSceneChannelRsp>(c, "ChangeSceneChannelRsp").await;
            ok("scene", r.status)
        }
        kind::FINISH_MISSION => {
            for state in [pb::BattleState::Start, pb::BattleState::Finish] {
                c.send(&pb::FlagBattleStateUpdateReq {
                    battle_id: first,
                    battle_state: state as i32,
                    ..Default::default()
                })
                .await;
                let r = reply::<pb::FlagBattleStateUpdateRsp>(c, "FlagBattleStateUpdateRsp").await;
                ok("mission", r.status)?;
            }
            Ok(())
        }
        kind::FINISH_THE_ENCOUNTER => {
            for state in [pb::BattleState::Start, pb::BattleState::Finish] {
                c.send(&pb::BattleEncounterStateUpdateReq {
                    encounter_id: first,
                    battle_state: state as i32,
                })
                .await;
                let r =
                    reply::<pb::BattleEncounterStateUpdateRsp>(c, "BattleEncounterStateUpdateRsp")
                        .await;
                ok("encounter", r.status)?;
            }
            Ok(())
        }
        kind::KILL_MONSTER => {
            c.send(&pb::MonsterDeadReq {
                monster_id: first,
                monster_index: 0,
            })
            .await;
            ok(
                "kill",
                reply::<pb::MonsterDeadRsp>(c, "MonsterDeadRsp")
                    .await
                    .status,
            )
        }
        kind::DUNGEON_PASS => dungeon(c, first).await,
        kind::GACHA => {
            c.send(&pb::GachaReq {
                gacha_id: GACHA,
                is_single: true,
            })
            .await;
            ok("gacha", reply::<pb::GachaRsp>(c, "GachaRsp").await.status)
        }
        kind::AREA_UNLOCK_NUM => {
            let next = areas.entry(first).or_default();
            let Some(&area_id) = game_data().areas.get(&first).and_then(|a| a.get(*next)) else {
                return Err(format!("scene {first} has no area left to unlock"));
            };
            *next += 1;
            // At its terminal: in its scene.
            c.send(&pb::ChangeSceneChannelReq {
                scene_id: first,
                ..Default::default()
            })
            .await;
            let r = reply::<pb::ChangeSceneChannelRsp>(c, "ChangeSceneChannelRsp").await;
            ok("scene", r.status)?;
            c.send(&pb::AreaUnlockReq { area_id }).await;
            ok(
                "area",
                reply::<pb::AreaUnlockRsp>(c, "AreaUnlockRsp").await.status,
            )
        }
        kind::ITEM_NUM => Ok(()), // Held from the start
        _ => Err("has no request that meets it".into()),
    }
}

/// Enter a dungeon, play it through, finish and leave it.
async fn dungeon(c: &mut Client, dungeon_id: u32) -> Result<(), String> {
    use pb::dungeon_operate_req::DungeonOperateType as Op;
    c.send(&pb::DungeonEnterReq {
        dungeon_id,
        char1: CHAR,
        ..Default::default()
    })
    .await;
    ok(
        "dungeon enter",
        reply::<pb::DungeonEnterRsp>(c, "DungeonEnterRsp")
            .await
            .status,
    )?;
    for op in [Op::Start, Op::End] {
        c.send(&pb::DungeonOperateReq {
            operate_type: op as i32,
            ..Default::default()
        })
        .await;
        let r = reply::<pb::DungeonOperateRsp>(c, "DungeonOperateRsp").await;
        ok("dungeon operate", r.status)?;
    }
    c.send(&pb::DungeonFinishReq::default()).await;
    ok(
        "dungeon finish",
        reply::<pb::DungeonFinishRsp>(c, "DungeonFinishRsp")
            .await
            .status,
    )?;
    c.send(&pb::DungeonExitReq::default()).await;
    ok(
        "dungeon exit",
        reply::<pb::DungeonExitRsp>(c, "DungeonExitRsp")
            .await
            .status,
    )
}

/// A quest's status, as main data lists it.
async fn status(c: &mut Client, quest_id: u32) -> Option<i32> {
    c.send(&pb::PlayerMainDataReq::default()).await;
    let main = reply::<pb::PlayerMainDataRsp>(c, "PlayerMainDataRsp").await;
    main.quest_detail?
        .quests
        .iter()
        .find(|q| q.quest_id == quest_id)
        .map(|q| q.status)
}

async fn reply<T: bugfield::proto::MsgId>(c: &mut Client, name: &str) -> T {
    next_named(c, name).await.msg::<T>()
}

fn ok(what: &str, status: i32) -> Result<(), String> {
    if status == Status::Ok as i32 {
        return Ok(());
    }
    let name = Status::try_from(status).map_or("?", |s| s.as_str_name());
    Err(format!("{what} refused: {name}"))
}
