//! What a quest keeps shut (game::gates): fields, by the map, to a friend and at login; the
//! entrances of dungeons the story leads to; the world levels' breakthrough battles.

use bugfield::game::scene::LAST_LOGOUT;
use bugfield::log::unix_now;
use bugfield::proto::pb::QuestStatus::{self, Completed, Finish, InProgress, Locked};
use bugfield::proto::{Status, pb};
use bugfield::store::{Db, PlayerRow};

use crate::aberrant_fields::{enter, exit, finish};
use crate::common::{
    Client, Frame, TestServer, before_the_story, game_data, in_progress, login, next_named,
    quest_at, reply_named, server_on_settings, server_with, settings, shut, until_quiet,
};

const OK: i32 = Status::Ok as i32;
const SHUT: i32 = Status::SceneNotUnlock as i32;
const NOT_SHOWN: i32 = Status::DungeonUnlock as i32;

const PLAZA: u32 = 9999;
const NIGHT: u32 = 3;
/// The fields and event maps players go to.
const FIELDS: [u32; 7] = [1, 2, NIGHT, 5, 1001, 1002, 1003];
/// Those the game does not have: no player gets their quest.
const MISSING: [u32; 2] = [4, 6];

/// A story's entrance in Garden - Night, its Aberrant Field and the quest that asks for it.
const ENTRANCE: u32 = 35009;
const DUNGEON: u32 = 31104;
const STEP: u32 = 103_057;
/// The first breakthrough battle: its entrance in field 1, its dungeon, its quest.
const BATTLE_ENTRANCE: u32 = 15401;
const BATTLE: u32 = 950_001;
const BATTLE_QUEST: u32 = 900_101;

/// One player whose quests are in these states.
async fn with_quests(quests: &[(u32, QuestStatus)]) -> (TestServer, Client) {
    let (srv, players) = server_with(&["a"], |db, p| {
        for &(quest, state) in quests {
            quest_at(db, p[0].player_id, quest, state);
        }
    })
    .await;
    let (c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    (srv, c)
}

async fn go(c: &mut Client, req: pb::ChangeSceneChannelReq) -> pb::ChangeSceneChannelRsp {
    c.send(&req).await;
    reply_named(c, "ChangeSceneChannelRsp").await.msg()
}

async fn go_to(c: &mut Client, scene_id: u32) -> i32 {
    let req = pb::ChangeSceneChannelReq {
        scene_id,
        ..Default::default()
    };
    go(c, req).await.status
}

async fn teleport(c: &mut Client, to: &PlayerRow) -> (i32, u32) {
    let req = pb::ChangeSceneChannelReq {
        target_player_label: to.label,
        ..Default::default()
    };
    let r = go(c, req).await;
    (r.status, r.scene_id)
}

/// The flags a field lists on entering it.
async fn flags_of(c: &mut Client, scene_id: u32) -> Vec<u32> {
    assert_eq!(go_to(c, scene_id).await, OK, "into {scene_id}");
    let field: pb::SceneDataNotice = next_named(c, "SceneDataNotice").await.msg();
    field.data.unwrap().flag_ids
}

async fn find(c: &mut Client, flag_id: u32) -> i32 {
    c.send(&pb::ManualFlagUnlockReq { flag_id }).await;
    let r: pb::ManualFlagUnlockRsp = reply_named(c, "ManualFlagUnlockRsp").await.msg();
    r.status
}

/// The scene a login's frames put the player in.
fn first_scene(frames: &[Frame]) -> Option<u32> {
    let f = frames.iter().find(|f| f.name == "SceneDataNotice")?;
    Some(f.msg::<pb::SceneDataNotice>().data?.scene_id)
}

fn removed(frames: &[Frame]) -> Vec<u32> {
    (frames.iter())
        .filter(|f| f.name == "FlagUnLockRemoveNotice")
        .flat_map(|f| f.msg::<pb::FlagUnLockRemoveNotice>().flag_ids)
        .collect()
}

/// Each field in each state of its quest, by the map.
#[tokio::test]
async fn a_field_opens_with_its_quest() {
    for state in [Locked, InProgress, Completed, Finish] {
        let quests = FIELDS.map(|f| (game_data().gates.fields[&f].quest, state));
        let (_srv, mut c) = with_quests(&quests).await;
        for field in FIELDS {
            // Garden - Night opens as soon as its quest is taken.
            let open = state == Finish || field == NIGHT && state != Locked;
            let want = if open { OK } else { SHUT };
            assert_eq!(go_to(&mut c, field).await, want, "{field}, {state:?}");
        }
        assert_eq!(go_to(&mut c, PLAZA).await, OK, "the plaza is never shut");
    }
}

#[tokio::test]
async fn a_field_the_game_lacks_stays_shut() {
    let (_srv, mut c) = with_quests(&[]).await;
    for field in MISSING {
        assert_eq!(go_to(&mut c, field).await, SHUT, "{field}");
    }
    assert_eq!(go_to(&mut c, 1000).await, OK, "the stage goes by its hours");
}

/// The stage is open from 19:00 to 24:00, every day: else the map does not lead there, and a player
/// who left the game there comes back in the plaza.
#[tokio::test]
async fn the_stage_opens_by_its_hours() {
    const STAGE: u32 = 1000;
    let now = unix_now();
    for (hour, open) in [(18, false), (19, true), (23, true), (0, false)] {
        // A time zone in which it is half past this hour.
        let zone = (hour * 3600 + 1800 - now.rem_euclid(86_400)) as i32;
        let mut hours = settings();
        hours.time_zone = zone;
        hours.world.stage_always_open = false;
        let db = Db::open_in_memory().unwrap();
        let (srv, players) = server_on_settings(db, &["goes", "left"], hours, |db, p| {
            let id = p[1].player_id;
            db.set_location(id, STAGE, id).unwrap();
            db.put_counter(id, LAST_LOGOUT, now).unwrap();
        })
        .await;
        let (_c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
        let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
        let (status, scene) = if open { (OK, STAGE) } else { (SHUT, PLAZA) };
        assert_eq!(first_scene(&frames), Some(scene), "{hour}: the login");
        assert_eq!(go_to(&mut c, STAGE).await, status, "{hour}: by the map");
    }
}

/// A refused change leaves the player where they were.
#[tokio::test]
async fn a_shut_field_does_not_move_the_player() {
    let (srv, players) = server_with(&["a", "b"], |db, p| shut(db, p[0].player_id, 2)).await;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(go_to(&mut a, 1).await, OK);
    until_quiet(&mut a).await;
    assert_eq!(go_to(&mut a, 2).await, SHUT);
    let told: Vec<_> = until_quiet(&mut a).await.iter().map(|f| f.name).collect();
    assert!(!told.contains(&"SceneDataNotice"), "{told:?}");
    assert_eq!(
        teleport(&mut b, &players[0].0).await,
        (OK, 1),
        "still there"
    );
}

/// To a friend: into every field open to the player who goes, whoever is there.
#[tokio::test]
async fn a_friend_in_a_shut_field_cannot_be_joined() {
    let (srv, players) =
        server_with(&["a", "b"], |db, p| before_the_story(db, p[0].player_id)).await;
    let friend = &players[1].0;
    let (mut a, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let (mut b, _) = login(srv.gate, friend, &players[1].1).await;
    for field in FIELDS {
        assert_eq!(go_to(&mut b, field).await, OK);
        assert_eq!(teleport(&mut a, friend).await, (SHUT, 0), "{field}");
    }
    assert_eq!(go_to(&mut b, PLAZA).await, OK);
    assert_eq!(teleport(&mut a, friend).await, (OK, PLAZA), "their plaza");
}

/// A player saved in a field: back there soon after leaving if it is open, else in the plaza.
#[tokio::test]
async fn a_login_never_ends_in_a_shut_field() {
    let now = unix_now();
    let (srv, players) = server_with(&["open", "shut"], |db, p| {
        for row in p {
            db.set_location(row.player_id, 2, row.player_id).unwrap();
            db.put_counter(row.player_id, LAST_LOGOUT, now).unwrap();
        }
        shut(db, p[1].player_id, 2);
    })
    .await;
    for ((row, token), want) in players.iter().zip([2, PLAZA]) {
        let (_c, frames) = login(srv.gate, row, token).await;
        assert_eq!(first_scene(&frames), Some(want), "{}", row.name);
    }
}

/// A story's Aberrant Field before its step, in it and after it: listed, found and entered.
#[tokio::test]
async fn a_storys_entrance_shows_from_its_step_on() {
    for state in [Locked, InProgress, Completed, Finish] {
        let (_srv, mut c) = with_quests(&[(STEP, state)]).await;
        let shown = state != Locked;
        let flags = flags_of(&mut c, NIGHT).await;
        let times = flags.iter().filter(|f| **f == ENTRANCE).count();
        assert_eq!(times, usize::from(shown), "listed, {state:?}");
        assert!(flags.contains(&35002), "an entrance without a quest");
        let (found, entered) = if shown {
            (OK, OK)
        } else {
            (Status::BadReq as i32, NOT_SHOWN)
        };
        assert_eq!(find(&mut c, ENTRANCE).await, found, "found, {state:?}");
        let status = enter(&mut c, DUNGEON).await.status;
        assert_eq!(status, entered, "entered, {state:?}");
    }
}

/// Every story's entrance, and those no story leads to, for a player before any of the steps.
#[tokio::test]
async fn no_storys_entrance_shows_before_its_step() {
    let (_srv, mut c) = with_quests(&[]).await;
    let gates = &game_data().gates;
    for field in [1, 2, NIGHT] {
        let flags = flags_of(&mut c, field).await;
        let early: Vec<_> = (flags.iter())
            .filter(|f| gates.entrances.contains_key(f))
            .collect();
        assert!(early.is_empty(), "field {field}: {early:?}");
    }
    for &dungeon in gates.dungeons.keys() {
        assert_eq!(enter(&mut c, dungeon).await.status, NOT_SHOWN, "{dungeon}");
    }
}

/// The field cleared: the step is done and its entrance stays.
#[tokio::test]
async fn clearing_a_storys_field_keeps_its_entrance() {
    let (srv, players) = server_with(&["a"], |db, p| in_progress(db, p[0].player_id, STEP)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert!(flags_of(&mut c, NIGHT).await.contains(&ENTRANCE));
    assert_eq!(enter(&mut c, DUNGEON).await.status, OK);
    finish(&mut c).await;
    let told = until_quiet(&mut c).await;
    let done = (told.iter())
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .any(|q| q.quest_id == STEP && q.status == Finish as i32);
    assert!(done, "the step is done");
    assert!(!removed(&told).contains(&ENTRANCE), "{:?}", removed(&told));
    exit(&mut c).await;
    until_quiet(&mut c).await;
    assert!(flags_of(&mut c, NIGHT).await.contains(&ENTRANCE));
    assert_eq!(enter(&mut c, DUNGEON).await.status, OK, "and again");
}

/// A breakthrough battle: only in its quest, gone once it is won.
#[tokio::test]
async fn a_breakthrough_battle_goes_with_its_quest() {
    let (srv, players) = server_with(&["before", "in", "after"], |db, p| {
        in_progress(db, p[1].player_id, BATTLE_QUEST);
        quest_at(db, p[2].player_id, BATTLE_QUEST, Finish);
    })
    .await;
    for ((row, token), open) in players.iter().zip([false, true, false]) {
        let (mut c, _) = login(srv.gate, row, token).await;
        let flags = flags_of(&mut c, 1).await;
        assert_eq!(flags.contains(&BATTLE_ENTRANCE), open, "{}", row.name);
        let want = if open { OK } else { NOT_SHOWN };
        assert_eq!(enter(&mut c, BATTLE).await.status, want, "{}", row.name);
        if open {
            finish(&mut c).await;
            let told = until_quiet(&mut c).await;
            assert_eq!(removed(&told), [BATTLE_ENTRANCE]);
            exit(&mut c).await;
            assert_eq!(enter(&mut c, BATTLE).await.status, NOT_SHOWN, "won");
        }
    }
}
