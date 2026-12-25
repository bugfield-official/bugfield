//! World levels: each opens once its goals are met (a player level and the level's
//! breakthrough battle, dungeons 950001-950005), is then unlocked by the player, and the
//! player's world may be set to any unlocked level or back to 0.

use bugfield::proto::pb::{self, MailOperateType, MailState};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, System};

use crate::aberrant_fields::{enter, exit, finish};
use crate::common::{Client, Frame, login, login_main, next_named, reply_named, server_with};

/// World level 1's battle goal (dungeon 950001 cleared).
const LEVEL_1_BATTLE: u32 = 16_000_202;
const BATTLE_1: u32 = 950_001;
const BATTLE_2: u32 = 950_002;
/// The quests that put world levels 1-5's battles in the fields, and their flags.
const BATTLE_QUESTS: [u32; 5] = [900_101, 900_102, 900_103, 900_104, 900_105];
const BATTLE_FLAGS: [u32; 5] = [15_401, 15_402, 15_403, 15_404, 15_405];
const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;
/// The player-level goals of world levels 1-5 and their targets.
const PLAYER_GOALS: [(u32, u64); 5] = [
    (16_000_201, 25),
    (16_000_301, 30),
    (16_000_401, 35),
    (16_000_501, 40),
    (16_000_601, 45),
];

async fn list(c: &mut Client) -> pb::WorldLevelAchieveListRsp {
    c.send(&pb::WorldLevelAchieveListReq {}).await;
    reply_named(c, "WorldLevelAchieveListRsp").await.msg()
}

async fn unlock(c: &mut Client, world_level: u32) -> pb::UnlockWorldLevelRsp {
    c.send(&pb::UnlockWorldLevelReq { world_level }).await;
    reply_named(c, "UnlockWorldLevelRsp").await.msg()
}

async fn change(c: &mut Client, world_level: u32) -> pb::ChangeWorldLevelRsp {
    c.send(&pb::ChangeWorldLevelReq { world_level }).await;
    reply_named(c, "ChangeWorldLevelRsp").await.msg()
}

fn counts(rsp: &pb::WorldLevelAchieveListRsp) -> Vec<(u32, u64)> {
    let mut v: Vec<(u32, u64)> = (rsp.achieves.iter())
        .map(|a| (a.achieve_id, a.count))
        .collect();
    v.sort_unstable();
    v
}

/// The counts of the world levels' goals (16…) that the AchieveNotices among these frames told.
fn told(frames: &[Frame]) -> Vec<(u32, u64)> {
    let mut v: Vec<(u32, u64)> = (frames.iter())
        .filter(|f| f.name == "AchieveNotice")
        .flat_map(|f| f.msg::<pb::AchieveNotice>().achieves)
        .map(|a| (a.achieve_id, a.count))
        .filter(|(id, _)| id / 1_000_000 == 16)
        .collect();
    v.sort_unstable();
    v
}

/// The frames that come until the server goes quiet.
async fn until_quiet(c: &mut Client) -> Vec<Frame> {
    let mut got = Vec::new();
    while let Some(f) = c.try_recv(std::time::Duration::from_millis(300)).await {
        got.push(f);
    }
    got
}

/// A player at `level` whose battles in `cleared` were finished once.
fn at(db: &Db, pid: u32, level: u32, cleared: &[u32]) {
    db.set_level_exp(pid, level, 0).unwrap();
    for &dungeon_id in cleared {
        let d = pb::DungeonData {
            dungeon_id,
            enter_times: 1,
            finish_times: 1,
            ..Default::default()
        };
        db.put_dungeon(pid, dungeon_id, &d.encode_to_vec()).unwrap();
    }
}

/// A new player (level 10, world level 0): the player-level goals count the level, the battles
/// nothing yet, and no level is unlocked.
#[tokio::test]
async fn the_goals_count_the_players_level() {
    let (srv, players) = server_with(&["a"], |_, _| {}).await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(main.world_level, 0);
    let rsp = list(&mut c).await;
    assert_eq!(rsp.status, Status::Ok as i32);
    let want: Vec<(u32, u64)> = PLAYER_GOALS.iter().map(|&(id, _)| (id, 10)).collect();
    assert_eq!(counts(&rsp), want);
    assert!(rsp.unlock_world_levels.is_empty(), "level 0 is not listed");
}

/// Each count stops at its goal's target; a cleared battle counts 1.
#[tokio::test]
async fn counts_stop_at_their_targets() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        at(db, rows[0].player_id, 50, &[BATTLE_1, BATTLE_2]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut want: Vec<(u32, u64)> = PLAYER_GOALS.to_vec();
    want.extend([(LEVEL_1_BATTLE, 1), (16_000_302, 1)]);
    want.sort_unstable();
    assert_eq!(counts(&list(&mut c).await), want);
}

/// Unlocking: refused while a goal is short (the level, or the battle), and for the levels that
/// can't be; at both goals met it unlocks, the world staying where it was.
#[tokio::test]
async fn a_level_unlocks_once_its_goals_are_met() {
    let (srv, players) = server_with(&["short", "no battle", "ready"], |db, rows| {
        at(db, rows[0].player_id, 24, &[BATTLE_1]);
        at(db, rows[1].player_id, 25, &[]);
        at(db, rows[2].player_id, 25, &[BATTLE_1]);
    })
    .await;
    for (row, token) in &players[..2] {
        let (mut c, _) = login(srv.gate, row, token).await;
        assert_eq!(
            unlock(&mut c, 1).await.status,
            Status::WorldLevelAchieveNotFinish as i32,
            "{}",
            row.name
        );
        assert!(list(&mut c).await.unlock_world_levels.is_empty());
    }

    let (row, token) = &players[2];
    let (mut c, _) = login(srv.gate, row, token).await;
    let refused = |r: pb::UnlockWorldLevelRsp| r.status;
    assert_eq!(
        refused(unlock(&mut c, 0).await),
        Status::WorldLevelAlreadyUnlock as i32,
        "level 0 is always open"
    );
    assert_eq!(
        refused(unlock(&mut c, 6).await),
        Status::WorldLevelUnlockFail as i32,
        "no world level 6"
    );
    assert_eq!(
        refused(unlock(&mut c, 2).await),
        Status::WorldLevelLocked as i32,
        "level 1 first"
    );
    let rsp = unlock(&mut c, 1).await;
    assert_eq!((rsp.status, rsp.world_level), (Status::Ok as i32, 1));
    assert_eq!(
        refused(unlock(&mut c, 1).await),
        Status::WorldLevelAlreadyUnlock as i32
    );
    assert_eq!(list(&mut c).await.unlock_world_levels, [1]);

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(main.world_level, 0, "unlocking doesn't move the world");
    assert_eq!(list(&mut c).await.unlock_world_levels, [1], "kept");
}

/// Changing: to an unlocked level or back to 0; the level the world is at is
/// WORLD_LEVEL_NOW_IN, one not unlocked (or none such) WORLD_LEVEL_LOCKED. Main data carries it
/// after.
#[tokio::test]
async fn the_world_changes_to_an_unlocked_level_or_back() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        db.put_record(rows[0].player_id, System::WorldLevel, 1, 1, &[])
            .unwrap();
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let status = |r: pb::ChangeWorldLevelRsp| r.status;
    assert_eq!(
        status(change(&mut c, 0).await),
        Status::WorldLevelNowIn as i32
    );
    assert_eq!(
        status(change(&mut c, 2).await),
        Status::WorldLevelLocked as i32
    );
    assert_eq!(
        status(change(&mut c, 5).await),
        Status::WorldLevelLocked as i32,
        "the last there is"
    );
    assert_eq!(
        status(change(&mut c, 6).await),
        Status::WorldSwitchFail as i32,
        "no world level 6"
    );
    let rsp = change(&mut c, 1).await;
    assert_eq!((rsp.status, rsp.world_level), (Status::Ok as i32, 1));
    assert_eq!(
        status(change(&mut c, 1).await),
        Status::WorldLevelNowIn as i32
    );

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(main.world_level, 1, "kept");
    let rsp = change(&mut c, 0).await;
    assert_eq!((rsp.status, rsp.world_level), (Status::Ok as i32, 0));
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, main, _) = login_main(srv.gate, row, token).await;
    assert_eq!(main.world_level, 0);
}

/// Clearing the breakthrough battle counts its goal, told (AchieveNotice) after the finish.
#[tokio::test]
async fn clearing_the_battle_counts_its_goal() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        at(db, rows[0].player_id, 25, &[]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter(&mut c, BATTLE_1).await;
    c.send(&pb::DungeonFinishReq::default()).await;
    let mut frames = vec![next_named(&mut c, "DungeonFinishRsp").await];
    frames.extend(until_quiet(&mut c).await);
    assert_eq!(told(&frames), [(LEVEL_1_BATTLE, 1)]);
    exit(&mut c).await;
    assert_eq!(unlock(&mut c, 1).await.status, Status::Ok as i32);

    // Again: counted already, nothing told.
    enter(&mut c, BATTLE_1).await;
    finish(&mut c).await;
    assert!(told(&until_quiet(&mut c).await).is_empty());
}

/// An unclaimed mail of `exp` player EXP, mail 1 (in `server_with`'s prepare).
fn exp_mail(db: &Db, pid: u32, exp: i64) {
    let m = pb::MailBriefData {
        mail_id: 1,
        mail_state: MailState::Unclaim as i32,
        title: "exp".into(),
        overdue_day: 30,
        send_time: bugfield::log::unix_now(),
        items: vec![pb::BaseItem {
            item_id: 1, // Player EXP
            num: exp,
        }],
        ..Default::default()
    };
    db.put_record(pid, System::Mails, 0, 1, &m.encode_to_vec())
        .unwrap();
}

/// Claim mail 1; the frames up to the server going quiet.
async fn claim_mail(c: &mut Client) -> Vec<Frame> {
    c.send(&pb::OperateMailsReq {
        operate_type: MailOperateType::Claim as i32,
        mail_id: 1,
    })
    .await;
    let mut frames = vec![reply_named(c, "OperateMailsRsp").await];
    frames.extend(until_quiet(c).await);
    frames
}

/// The quests these frames' QuestNotices list, with their status.
fn quests_told(frames: &[Frame]) -> Vec<(u32, i32)> {
    (frames.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .map(|q| (q.quest_id, q.status))
        .collect()
}

/// The flags these frames open and close.
fn flags_told(frames: &[Frame]) -> (Vec<u32>, Vec<u32>) {
    let ids = |name: &str| -> Vec<u32> {
        (frames.iter())
            .filter(|f| f.name == name)
            .flat_map(|f| match name {
                "FlagUnlockAddNotice" => f.msg::<pb::FlagUnlockAddNotice>().flag_ids,
                _ => f.msg::<pb::FlagUnLockRemoveNotice>().flag_ids,
            })
            .collect()
    };
    (ids("FlagUnlockAddNotice"), ids("FlagUnLockRemoveNotice"))
}

/// A level gained counts the player-level goals up to their targets and starts the battle
/// quest it reached (its flag opens), all told after the request that gave the EXP.
#[tokio::test]
async fn a_level_gained_counts_the_goals_and_starts_the_battle_quest() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        at(db, rows[0].player_id, 24, &[]);
        exp_mail(db, rows[0].player_id, 4_300);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let quiet = until_quiet(&mut c).await;
    assert!(told(&quiet).is_empty(), "nothing moved yet");
    assert!(quests_told(&quiet).is_empty());
    let frames = claim_mail(&mut c).await;
    let want: Vec<(u32, u64)> = PLAYER_GOALS.iter().map(|&(id, _)| (id, 25)).collect();
    assert_eq!(
        told(&frames),
        want,
        "level 25: world level 1's goal at its target"
    );
    assert_eq!(counts(&list(&mut c).await), want);
    assert_eq!(quests_told(&frames), [(BATTLE_QUESTS[0], IN_PROGRESS)]);
    assert_eq!(flags_told(&frames), (vec![BATTLE_FLAGS[0]], vec![]));
}

/// A level that reached a battle's player level gets its quest at login (in progress in main
/// data, its flag announced); higher battles wait for their levels.
#[tokio::test]
async fn each_battle_quest_waits_for_its_player_level() {
    let (srv, players) = server_with(&["24", "25", "34", "45"], |db, rows| {
        for (row, level) in rows.iter().zip([24, 25, 34, 45]) {
            at(db, row.player_id, level, &[]);
        }
    })
    .await;
    for ((row, token), reached) in players.iter().zip([0, 1, 2, 5]) {
        let (mut c, main, mut notices) = login_main(srv.gate, row, token).await;
        notices.extend(until_quiet(&mut c).await);
        let listed: Vec<(u32, i32)> = (main.quest_detail.unwrap().quests.into_iter())
            .filter(|q| BATTLE_QUESTS.contains(&q.quest_id))
            .map(|q| (q.quest_id, q.status))
            .collect();
        let want: Vec<(u32, i32)> = (BATTLE_QUESTS[..reached].iter())
            .map(|&q| (q, IN_PROGRESS))
            .collect();
        assert_eq!(listed, want, "level {}", row.name);
        let mut opened = flags_told(&notices).0;
        opened.retain(|f| BATTLE_FLAGS.contains(f));
        assert_eq!(opened, BATTLE_FLAGS[..reached], "level {}", row.name);
    }
}

/// Clearing the battle finishes its quest and closes its flag; a finished battle quest is not
/// started again at the next login.
#[tokio::test]
async fn clearing_the_battle_finishes_its_quest() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        at(db, rows[0].player_id, 25, &[]);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    until_quiet(&mut c).await;
    enter(&mut c, BATTLE_1).await;
    c.send(&pb::DungeonFinishReq::default()).await;
    let mut frames = vec![next_named(&mut c, "DungeonFinishRsp").await];
    frames.extend(until_quiet(&mut c).await);
    assert_eq!(quests_told(&frames), [(BATTLE_QUESTS[0], FINISH)]);
    assert_eq!(flags_told(&frames), (vec![], vec![BATTLE_FLAGS[0]]));
    exit(&mut c).await;

    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (mut c, main, mut notices) = login_main(srv.gate, row, token).await;
    notices.extend(until_quiet(&mut c).await);
    let q = (main.quest_detail.unwrap().quests.into_iter())
        .find(|q| q.quest_id == BATTLE_QUESTS[0])
        .expect("kept");
    assert_eq!(q.status, FINISH, "not started again");
    assert!(!flags_told(&notices).0.contains(&BATTLE_FLAGS[0]));
}

/// A count kept from before (an imported account's) stays, even above what the player has now.
#[tokio::test]
async fn a_kept_count_stays() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let a = pb::Achieve {
            achieve_id: LEVEL_1_BATTLE,
            count: 1,
        };
        db.put_record(
            rows[0].player_id,
            System::WorldLevel,
            0,
            LEVEL_1_BATTLE.into(),
            &a.encode_to_vec(),
        )
        .unwrap();
        at(db, rows[0].player_id, 25, &[]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(counts(&list(&mut c).await).contains(&(LEVEL_1_BATTLE, 1)));
    assert_eq!(unlock(&mut c, 1).await.status, Status::Ok as i32);
}
