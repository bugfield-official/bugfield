//! Exploration progress (game::explore): each scene's count of things found, sent at login in
//! SceneProcessListRsp (the map's %), and story quest condition SceneExplore (kind 113: scene 1
//! at 10% for quest 100093).

use std::collections::HashMap;

use bugfield::game::explore;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, SceneRow, System};

use crate::common::{
    Client, enter_field, found_before, game_data, login, login_main, next_named, reply_named,
    server_with,
};

const CRYSTALS: u32 = 8; // ECollectionType CollectCrystal
/// Scene 1's crystal pickups start here (CollectionItem ids 10801001-10801266).
const CRYSTAL: u32 = 10_801_001;
/// Story quest "explore Garden to 10%": SceneExplore [1], 1000 ten-thousandths.
const EXPLORE_QUEST: u32 = 100_093;
const EXPLORE_COND: u32 = 11_000_931;
const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

fn collection(kind: u32, items: impl IntoIterator<Item = u32>) -> pb::CollectionData {
    pb::CollectionData {
        r#type: kind,
        item_map: items
            .into_iter()
            .map(|item_id| {
                let r = pb::PbCollectionRewardData {
                    item_id,
                    ..Default::default()
                };
                (item_id, r)
            })
            .collect::<HashMap<_, _>>(),
        ..Default::default()
    }
}

fn flag(kind: pb::EMissionType, battle_id: u32, state: pb::BattleState) -> pb::FlagBattleData {
    pb::FlagBattleData {
        battle_id,
        r#type: kind as i32,
        state: state as i32,
        ..Default::default()
    }
}

/// A scene 1 (SceneDataNotice) whose SceneProcessListRsp says 85: 1 scenic spot, 1 collectible,
/// 64 crystals, 3 data, 2 files, 4 tapes, 4 teleports, 5 areas unlocked, 1 puzzle won (2 not),
/// 3 speed challenges not finished, 8 field battles finished (scene 1 has no battle total).
fn partly_explored_scene_1() -> pb::SceneData {
    use pb::{BattleState as B, EMissionType as M};
    let area = |area_id, unlocked: bool| pb::AreaData {
        area_id,
        area_state: if unlocked {
            pb::area_data::AreaState::Unlock as i32
        } else {
            pb::area_data::AreaState::Close as i32
        },
        level: 1,
        ..Default::default()
    };
    let mut flags: Vec<_> = (0..8)
        .map(|i| flag(M::NormalBattle, 110_000 + i, B::Finish))
        .collect();
    flags.push(flag(M::ScenicSpot, 1002, B::Finish));
    flags.push(flag(M::GatherBattle, 120_001, B::Finish));
    pb::SceneData {
        scene_id: 1,
        collections: vec![
            collection(2, [10_200_001]), // Collectibles
            collection(CRYSTALS, CRYSTAL..CRYSTAL + 64),
            collection(6, 10_600_001..10_600_004), // Data
            collection(1, 10_100_001..10_100_003), // Files
            collection(4, 10_400_001..10_400_005), // Tapes
            collection(5, 10_500_001..10_500_005), // Teleports
        ],
        areas: [1001, 1002, 1003, 1005, 1006]
            .map(|a| area(a, true))
            .into_iter()
            .chain([1004, 1007, 1008].map(|a| area(a, false)))
            .collect(),
        riddles: vec![
            pb::RiddleData {
                riddle_id: 100_002,
                is_win: true,
                ..Default::default()
            },
            pb::RiddleData {
                riddle_id: 100_001,
                ..Default::default()
            },
            pb::RiddleData {
                riddle_id: 100_003,
                ..Default::default()
            },
        ],
        challenges: (100_001..=100_003)
            .map(|challenge_id| pb::ChallengeData {
                challenge_id,
                ..Default::default()
            })
            .collect(),
        flags,
        ..Default::default()
    }
}

/// The rule on a whole scene, then each kind's edges: capped at its total, unfinished
/// flags, closed areas, lost puzzles and challenges without a time counting nothing, kinds the
/// scene has no total for counting nothing, collections that are no progress kind ignored.
#[test]
fn a_scene_counts_each_kind_up_to_its_total() {
    let data = game_data();
    let partly = partly_explored_scene_1();
    assert_eq!(
        explore::process(data, 1, &partly, &[]),
        85,
        "the partly explored scene 1"
    );
    assert_eq!(data.scene_progress.total(1), 456, "scene 1 at 100%");
    assert_eq!(data.scene_progress.total(9999), 37);
    assert_eq!(data.scene_progress.total(100), 9);

    // More crystals than the scene has: capped at 266.
    let mut d = partly.clone();
    d.collections[1] = collection(CRYSTALS, CRYSTAL..CRYSTAL + 300);
    assert_eq!(explore::process(data, 1, &d, &[]), 85 - 64 + 266);

    // A challenge of the field with a best time counts; the scene data's own challenge runs, not
    // finished, do not, and neither does one of another field. A moon piece collection (type 10)
    // is no kind.
    let time = |challenge_id| pb::PlayerChallengeInfo {
        challenge_id,
        use_time: 30_000,
    };
    let mut d = partly.clone();
    d.collections.push(collection(10, 11_000_001..11_000_005));
    assert_eq!(explore::process(data, 1, &d, &[time(100_001)]), 86);
    assert_eq!(
        explore::process(data, 1, &d, &[time(100_001), time(102_001)]),
        86,
        "102001 is field 2's"
    );
    let every: Vec<_> = (100_001..=100_003)
        .chain(200_001..=200_003)
        .chain(300_001..=300_003)
        .chain(400_001..=400_003)
        .map(time)
        .collect();
    assert_eq!(
        explore::process(data, 1, &d, &every),
        85 + 12,
        "field 1's 12 challenges, its total"
    );

    // A scenic spot not finished does not count.
    let mut d = partly.clone();
    for f in &mut d.flags {
        if f.r#type == pb::EMissionType::ScenicSpot as i32 {
            f.state = pb::BattleState::Start as i32;
        }
    }
    assert_eq!(explore::process(data, 1, &d, &[]), 84);

    // Nothing found, or a scene that counts nothing (no SceneProgress: the music stage 1000).
    assert_eq!(explore::process(data, 1, &pb::SceneData::default(), &[]), 0);
    assert_eq!(explore::process(data, 1000, &partly, &[time(100_001)]), 0);
}

async fn process_list(c: &mut Client) -> Vec<(u32, u32)> {
    c.send(&pb::SceneProcessListReq {}).await;
    let r = reply_named(c, "SceneProcessListRsp")
        .await
        .msg::<pb::SceneProcessListRsp>();
    assert_eq!(r.status, Status::Ok as i32);
    let mut l: Vec<(u32, u32)> = (r.scene_process_list.iter())
        .map(|s| (s.scene_id, s.process))
        .collect();
    l.sort();
    l
}

fn with_process(db: &Db, player_id: u32, scene_id: u32, process: u32, d: &pb::SceneData) {
    let row = SceneRow {
        scene_id,
        process,
        pos: None,
        rot: None,
        data: d.encode_to_vec(),
        source: "capture".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

/// At login the client asks for every scene's count: what the scene's data shows, or the stored
/// count when that is more (an imported account keeps its own); scenes at 0 are left out.
#[tokio::test]
async fn the_map_gets_every_scenes_count() {
    let (srv, players) = server_with(&["found", "imported"], |db, p| {
        found_before(db, p[0].player_id, 1, CRYSTALS, CRYSTAL..CRYSTAL + 30);
        with_process(db, p[1].player_id, 1, 456, &partly_explored_scene_1()); // Data shows 85
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let l = process_list(&mut c).await;
    assert!(l.contains(&(1, 30)), "{l:?}");
    assert!(l.iter().all(|&(_, n)| n > 0), "no scene at 0: {l:?}");
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert!(process_list(&mut c).await.contains(&(1, 456)));
}

/// A find raises the count once: a crystal picked up counts, picking it up again does not; the
/// count is kept for the next login.
#[tokio::test]
async fn a_find_counts_once_and_is_kept() {
    let (srv, players) = server_with(&["a"], |db, p| {
        found_before(db, p[0].player_id, 1, CRYSTALS, CRYSTAL..CRYSTAL + 10);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await; // Garden (scene 1)
    for _ in 0..2 {
        c.send(&pb::CollectingReq {
            item_id: CRYSTAL + 10,
        })
        .await;
        let r: pb::CollectingRsp = next_named(&mut c, "CollectingRsp").await.msg();
        assert_eq!(r.status, Status::Ok as i32);
    }
    assert!(process_list(&mut c).await.contains(&(1, 11)));
    drop(c);
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(process_list(&mut c).await.contains(&(1, 11)), "kept");
}

fn at_explore_quest(db: &Db, player_id: u32) {
    let q = pb::Quest {
        quest_id: EXPLORE_QUEST,
        conditions: vec![pb::Condition {
            condition_id: EXPLORE_COND,
            progress: 0,
            status: IN_PROGRESS,
        }],
        status: IN_PROGRESS,
        complete_count: 0,
        bonus_times: 1,
        activity_id: 0,
    };
    db.put_record(
        player_id,
        System::Quests,
        0,
        EXPLORE_QUEST.into(),
        &q.encode_to_vec(),
    )
    .unwrap();
}

fn status(quests: &[pb::Quest], id: u32) -> Option<i32> {
    quests.iter().find(|q| q.quest_id == id).map(|q| q.status)
}

/// Quest 100093 needs scene 1 at 10% (1000 ten-thousandths of 456: 46 things, 45 is 9.86%): a
/// find that reaches it finishes the quest and starts 100094; finds in another scene do not
/// count; a player already that far when logging in has it done at login.
#[tokio::test]
async fn the_story_step_finishes_at_ten_percent_of_garden() {
    let (srv, players) = server_with(&["below", "already"], |db, p| {
        at_explore_quest(db, p[0].player_id);
        found_before(db, p[0].player_id, 1, CRYSTALS, CRYSTAL..CRYSTAL + 45);
        found_before(db, p[0].player_id, 2, CRYSTALS, 10_802_001..10_802_100);
        at_explore_quest(db, p[1].player_id);
        found_before(db, p[1].player_id, 1, CRYSTALS, CRYSTAL..CRYSTAL + 46);
    })
    .await;

    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let q = main.quest_detail.unwrap().quests;
    assert_eq!(status(&q, EXPLORE_QUEST), Some(IN_PROGRESS), "9.86%");
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    c.send(&pb::CollectingReq {
        item_id: CRYSTAL + 45,
    })
    .await;
    let changed = next_named(&mut c, "QuestNotice")
        .await
        .msg::<pb::QuestNotice>()
        .quests;
    assert_eq!(status(&changed, EXPLORE_QUEST), Some(FINISH), "{changed:?}");
    assert_eq!(
        status(&changed, 100_094),
        Some(IN_PROGRESS),
        "the next step"
    );

    drop(c);
    // Already at 10.09%: done during the login, told in its QuestNotice.
    let (_c, notices) = login(srv.gate, &players[1].0, &players[1].1).await;
    let told: Vec<pb::Quest> = (notices.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .collect();
    assert_eq!(status(&told, EXPLORE_QUEST), Some(FINISH), "{told:?}");
    assert_eq!(status(&told, 100_094), Some(IN_PROGRESS));
    drop(_c);
    let (_c, main, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    let q = main.quest_detail.unwrap().quests;
    assert_eq!(status(&q, EXPLORE_QUEST), Some(FINISH), "kept");
}
