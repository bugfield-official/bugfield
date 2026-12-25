//! Field challenges (game::challenge), with the client's requests: a run started
//! (ChallengeStateUpdateReq{challenge_id}) and ended ({challenge_id, Finish, use_time} or
//! {challenge_id, Fail}); the best time kept with its stars, the chest, what a first finish
//! counts for, times an imported account kept in its scenes, and the friends ranking.

use bugfield::config::{FatigueSettings, Settings};
use bugfield::proto::pb::{self, BattleState, TreasureBoxType};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, SceneRow, System};

use crate::chests::{open, pickup};
use crate::common::{
    Client, Frame, befriend, enter_field, game_day_start, give, held, login, login_main,
    next_named, reply_named, server, server_on_settings, server_with, settings,
};

const FIELD_1: u32 = 1;
const FIELD_2: u32 = 2;
/// Field 1's speed challenge in area 1001: stars within 90 s, 40 s and 35 s.
const SPEED: u32 = 100_001;
/// Field 1's star collection in area 1001.
const STARS: u32 = 200_001;
/// Field 1's speed challenge in area 1007.
const SPEED_2: u32 = 100_002;
/// Field 2's speed challenge.
const FIELD_2_SPEED: u32 = 102_001;
/// A challenge the tables list in no field.
const NO_FIELD: u32 = 999_900_001;
/// Field 1's challenge goals in the Atlas: 3, 5 and 8 of its challenges.
const ATLAS_3: u32 = 50_101_120;
const ATLAS_5: u32 = 50_101_121;
const ATLAS_8: u32 = 50_101_122;
/// Area 1001's level 2 mission: one of its challenges done.
const AREA: u32 = 1001;
const AREA_MISSION: u32 = 10_123;
/// The chests a first finish and a repeat drop.
const FIRST_BOX: u32 = 1002;
const REPEAT_BOX: u32 = 2002;
const GOLD: u32 = 101;
const STARSTONES: u32 = 102;
const PLAYER_EXP: u32 = 1;
/// Treasure Chest Spawn Points (game::fatigue).
const CHEST_POINTS: u32 = 115;
const BEST: i64 = 0;

pub(crate) async fn update(
    c: &mut Client,
    challenge_id: u32,
    state: BattleState,
    use_time: u32,
) -> pb::ChallengeStateUpdateRsp {
    c.send(&pb::ChallengeStateUpdateReq {
        challenge_id,
        battle_state: state as i32,
        use_time,
    })
    .await;
    reply_named(c, "ChallengeStateUpdateRsp").await.msg()
}

/// A whole run: started, then finished in `ms`; the finish's reply.
pub async fn run(c: &mut Client, challenge_id: u32, ms: u32) -> pb::ChallengeStateUpdateRsp {
    let r = update(c, challenge_id, BattleState::Start, 0).await;
    assert_eq!(r.status, Status::Ok as i32, "start {challenge_id}");
    let r = update(c, challenge_id, BattleState::Finish, ms).await;
    assert_eq!(r.status, Status::Ok as i32, "finish {challenge_id}");
    r
}

/// A reply's challenge as (id, best time, state, stars).
fn shown(r: &pb::ChallengeStateUpdateRsp) -> (u32, u32, i32, u32) {
    let d = r.challenge_data.unwrap();
    (d.challenge_id, d.use_time, d.state, d.star)
}

const START: i32 = BattleState::Start as i32;
const FINISH: i32 = BattleState::Finish as i32;

/// Into field 1 again: the challenges its scene data lists, as (id, time, state, stars).
async fn listed(c: &mut Client) -> Vec<(u32, u32, i32, u32)> {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: FIELD_1,
        ..Default::default()
    })
    .await;
    let data = next_named(c, "SceneDataNotice")
        .await
        .msg::<pb::SceneDataNotice>()
        .data
        .unwrap();
    let mut got: Vec<_> = (data.challenges.iter())
        .map(|d| (d.challenge_id, d.use_time, d.state, d.star))
        .collect();
    got.sort();
    got
}

/// A best time in a player's records (in `server_with`'s prepare).
fn best(db: &Db, player_id: u32, challenge_id: u32, use_time: u32) {
    let info = pb::PlayerChallengeInfo {
        challenge_id,
        use_time,
    };
    db.put_record(
        player_id,
        System::Challenges,
        BEST,
        challenge_id.into(),
        &info.encode_to_vec(),
    )
    .unwrap();
}

/// A scene's data stored for a player (in `server_with`'s prepare).
pub fn scene(db: &Db, player_id: u32, data: pb::SceneData) {
    let row = SceneRow {
        scene_id: data.scene_id,
        process: 0,
        pos: None,
        rot: None,
        data: data.encode_to_vec(),
        source: "imported".into(),
    };
    db.put_scene(player_id, &row).unwrap();
}

pub async fn process(c: &mut Client, scene_id: u32) -> u32 {
    c.send(&pb::SceneProcessListReq {}).await;
    let r = reply_named(c, "SceneProcessListRsp")
        .await
        .msg::<pb::SceneProcessListRsp>();
    (r.scene_process_list.iter())
        .find(|s| s.scene_id == scene_id)
        .map_or(0, |s| s.process)
}

/// A run is kept as the player's best time: a slower one keeps it, a faster one replaces it;
/// the stars are the limits it is within (35 s exactly is three); a failed run keeps nothing.
/// Every scene's data lists the best times (id and time), kept over a login.
#[tokio::test]
async fn a_run_keeps_the_best_time() {
    let (srv, players) = server(&["a"]).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;

    let r = update(&mut c, SPEED, BattleState::Start, 0).await;
    assert_eq!(shown(&r), (SPEED, 0, START, 0), "never run");
    assert!(r.dynamic_treasure_box_base_info.is_none());
    let r = update(&mut c, SPEED, BattleState::Finish, 50_000).await;
    assert_eq!(shown(&r), (SPEED, 50_000, FINISH, 1), "within 90 s");
    let chest = r.dynamic_treasure_box_base_info.unwrap();
    assert_eq!(chest.box_id, FIRST_BOX, "a first finish's chest");

    let r = update(&mut c, SPEED, BattleState::Start, 0).await;
    assert_eq!(shown(&r), (SPEED, 50_000, START, 1), "the best so far");
    let r = update(&mut c, SPEED, BattleState::Finish, 60_000).await;
    assert_eq!(shown(&r), (SPEED, 50_000, FINISH, 1), "slower: kept");
    assert_eq!(
        r.dynamic_treasure_box_base_info.map(|c| c.box_id),
        Some(REPEAT_BOX),
        "a repeat's chest"
    );
    for (ms, stars) in [(40_000, 2), (35_001, 2), (35_000, 3)] {
        let r = run(&mut c, SPEED, ms).await;
        assert_eq!(shown(&r), (SPEED, ms, FINISH, stars), "{ms} ms");
    }

    let r = update(&mut c, SPEED, BattleState::Start, 0).await;
    assert_eq!(r.status, Status::Ok as i32);
    let r = update(&mut c, SPEED, BattleState::Fail, 0).await;
    assert_eq!(
        (r.status, shown(&r)),
        (Status::Ok as i32, (SPEED, 35_000, FINISH, 3)),
        "the run ended, the best kept"
    );
    assert!(r.dynamic_treasure_box_base_info.is_none());
    let r = update(&mut c, STARS, BattleState::Start, 0).await;
    assert_eq!(r.status, Status::Ok as i32);
    let r = update(&mut c, STARS, BattleState::Fail, 0).await;
    assert_eq!(
        shown(&r),
        (STARS, 0, FINISH, 0),
        "a failed first run keeps nothing"
    );

    assert_eq!(listed(&mut c).await, [(SPEED, 35_000, 0, 0)]);
    drop(c);
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    assert_eq!(
        listed(&mut c).await,
        [(SPEED, 35_000, 0, 0)],
        "kept over a login"
    );
}

/// Refusals, and that they keep nothing.
#[tokio::test]
async fn refusals_change_nothing() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let status = async |c: &mut Client, id, state, ms| update(c, id, state, ms).await.status;
    let start = BattleState::Start;
    let finish = BattleState::Finish;

    assert_eq!(
        status(&mut c, SPEED, start, 0).await,
        Status::BadReq as i32,
        "in the plaza, not its field"
    );
    enter_field(&mut c).await;
    for (id, why) in [(12_345, "no such challenge"), (NO_FIELD, "in no field")] {
        assert_eq!(
            status(&mut c, id, start, 0).await,
            Status::CfgNotFound as i32,
            "{why}"
        );
    }
    assert_eq!(
        status(&mut c, FIELD_2_SPEED, start, 0).await,
        Status::BadReq as i32,
        "another field's"
    );
    for state in [
        finish,
        BattleState::Fail,
        BattleState::Reset,
        BattleState::Close,
    ] {
        assert_eq!(
            status(&mut c, SPEED, state, 30_000).await,
            Status::ChallengeNotStart as i32,
            "{state:?} without a start"
        );
    }

    assert_eq!(status(&mut c, SPEED, start, 0).await, Status::Ok as i32);
    assert_eq!(
        status(&mut c, SPEED_2, finish, 30_000).await,
        Status::ChallengeNotStart as i32,
        "another challenge's end"
    );
    assert_eq!(
        status(&mut c, SPEED, finish, 0).await,
        Status::BadReq as i32,
        "no time"
    );
    // While it runs no other starts; it can start over, and once it ended the other can.
    let not_over = Status::ChallengeNotEnd as i32;
    assert_eq!(status(&mut c, SPEED_2, start, 0).await, not_over);
    for (id, state) in [(SPEED, start), (SPEED, BattleState::Fail), (SPEED_2, start)] {
        let r = status(&mut c, id, state, 0).await;
        assert_eq!(r, Status::Ok as i32, "{id} {state:?}");
    }
    // Leaving the field ends it.
    assert_eq!(listed(&mut c).await, [], "nothing kept");
    assert_eq!(
        status(&mut c, SPEED_2, finish, 30_000).await,
        Status::ChallengeNotStart as i32,
        "left"
    );

    assert_eq!(status(&mut c, SPEED_2, start, 0).await, Status::Ok as i32);
    assert_eq!(
        status(&mut c, SPEED_2, finish, 30_000).await,
        Status::Ok as i32
    );
    assert_eq!(
        status(&mut c, SPEED_2, finish, 20_000).await,
        Status::ChallengeNotStart as i32,
        "the run ended"
    );
    assert_eq!(listed(&mut c).await, [(SPEED_2, 30_000, 0, 0)]);
}

/// A whole run whose finish is told among other frames: the frames up to the finish's reply.
async fn run_frames(c: &mut Client, challenge_id: u32, ms: u32) -> Vec<Frame> {
    let r = update(c, challenge_id, BattleState::Start, 0).await;
    assert_eq!(r.status, Status::Ok as i32, "start {challenge_id}");
    c.send(&pb::ChallengeStateUpdateReq {
        challenge_id,
        battle_state: BattleState::Finish as i32,
        use_time: ms,
    })
    .await;
    let mut frames = Vec::new();
    while frames
        .last()
        .is_none_or(|f: &Frame| f.name != "ChallengeStateUpdateRsp")
    {
        frames.push(c.recv_one().await);
    }
    frames
}

/// The chest rate a PlayerTiredDropNotice among the frames told, if one did.
pub fn rate_told(frames: &[Frame]) -> Option<u32> {
    (frames.iter().find(|f| f.name == "PlayerTiredDropNotice")).map(|f| {
        f.msg::<pb::PlayerTiredDropNotice>()
            .drop_rate_info
            .unwrap()
            .treasure_drop_rate
    })
}

/// A chest's contents as (item, count).
pub fn contents(opened: &pb::TreasureBoxOpenRsp) -> Vec<(u32, i64)> {
    (opened.items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .filter_map(|i| match &i.item {
            Some(pb::item_info::Item::BaseItem(b)) => Some((b.item_id, b.num)),
            _ => None,
        })
        .collect()
}

/// Settings whose game day refills no points, so a test sets them itself.
pub fn no_refill() -> Settings {
    Settings {
        fatigue: FatigueSettings {
            daily_chest_points: 0,
            daily_kill_points: 0,
        },
        ..settings()
    }
}

/// Every chest takes a chest point as a field chest does (100 points -> 99 -> 98: the rate told
/// before the reply). A repeat's chest holds the field drop pool's gold alone (level 10, world
/// level 0: 10 gold), ten a day, after which a repeat drops none, takes no point and keeps its
/// time; a first finish's chest is no part of the ten.
#[tokio::test]
async fn every_chest_takes_a_point_and_repeats_drop_ten_a_day() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        no_refill(),
        |db, rows| {
            let pid = rows[0].player_id;
            give(db, pid, CHEST_POINTS, 100);
            db.put_counter(pid, "riddle_chests", 9).unwrap();
            db.put_counter(pid, "riddle_chests_day", game_day_start())
                .unwrap();
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let frames = run_frames(&mut c, SPEED, 50_000).await;
    assert_eq!(rate_told(&frames), Some(99), "a point taken");
    let r: pb::ChallengeStateUpdateRsp = frames.last().unwrap().msg();
    assert_eq!(
        r.dynamic_treasure_box_base_info.map(|c| c.box_id),
        Some(FIRST_BOX),
        "the first finish's, beyond the day's nine"
    );

    let frames = run_frames(&mut c, SPEED, 45_000).await;
    assert_eq!(rate_told(&frames), Some(98), "a point taken");
    let r: pb::ChallengeStateUpdateRsp = frames.last().unwrap().msg();
    let chest = r
        .dynamic_treasure_box_base_info
        .expect("the tenth repeat's");
    assert_eq!(chest.box_id, REPEAT_BOX);
    let opened = open(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(opened.status, Status::Ok as i32);
    assert_eq!(contents(&opened), [(GOLD, 10)]);
    let picked = pickup(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(picked.status, Status::Ok as i32);

    let frames = run_frames(&mut c, SPEED, 40_000).await;
    assert_eq!(rate_told(&frames), None, "no chest, no point");
    let r: pb::ChallengeStateUpdateRsp = frames.last().unwrap().msg();
    assert!(r.dynamic_treasure_box_base_info.is_none(), "ten today");
    assert_eq!(shown(&r), (SPEED, 40_000, FINISH, 2), "the time still kept");
}

/// A first finish's chest holds 175 player EXP and 10 Starstones at any level: the EXP is taken
/// in at once, the Starstones go into the bag, nothing into the exploration bag. It drops even
/// past the day's ten.
#[tokio::test]
async fn a_first_finish_drops_its_reward() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        db.put_counter(pid, "riddle_chests", 10).unwrap();
        db.put_counter(pid, "riddle_chests_day", game_day_start())
            .unwrap();
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, before, notices) = login_main(srv.gate, row, token).await;
    let starstones = held(&notices, STARSTONES);
    enter_field(&mut c).await;

    let chest = run(&mut c, SPEED, 50_000)
        .await
        .dynamic_treasure_box_base_info
        .expect("past the day's ten");
    assert_eq!(chest.box_id, FIRST_BOX);
    let opened = open(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(contents(&opened), [(PLAYER_EXP, 175), (STARSTONES, 10)]);
    let picked = pickup(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(picked.status, Status::Ok as i32);
    assert!(
        (picked.items.iter()).all(|d| d.pack_type != pb::item_detail::PackType::TempPack as i32),
        "nothing waits in the exploration bag"
    );
    assert!(
        run(&mut c, SPEED, 40_000)
            .await
            .dynamic_treasure_box_base_info
            .is_none(),
        "a repeat past the ten: none"
    );

    drop(c);
    let (_c, after, notices) = login_main(srv.gate, row, token).await;
    assert_eq!(held(&notices, STARSTONES), starstones + 10);
    let total = |m: &pb::PlayerMainDataRsp| (m.level, m.exp);
    assert_ne!(total(&after), total(&before), "the EXP was taken in");
    assert!(
        after.level > before.level || after.exp == before.exp + 175,
        "175 EXP: {:?} -> {:?}",
        total(&before),
        total(&after)
    );
}

/// Field 1 as a player left it: area 1001 open at level 2 (its missions: a document, three
/// archives, one of its challenges).
fn area_at_level_2(db: &Db, player_id: u32) {
    let data = pb::SceneData {
        scene_id: FIELD_1,
        areas: vec![pb::AreaData {
            area_id: AREA,
            area_state: pb::area_data::AreaState::Unlock as i32,
            level: 2,
            ..Default::default()
        }],
        ..Default::default()
    };
    scene(db, player_id, data);
}

/// The Atlas goals the client is told of after a request, until a list asked after it.
async fn heard(c: &mut Client, challenge_id: u32, ms: u32) -> Vec<(u32, u64)> {
    run(c, challenge_id, ms).await;
    c.send(&pb::AbilityBadgeListReq { scene_id: FIELD_1 }).await;
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        match f.name {
            "AbilityBadgeListRsp" => return got,
            "AchieveNotice" => got.extend(
                (f.msg::<pb::AchieveNotice>().achieves.iter())
                    .map(|a| (a.achieve_id, a.count))
                    .filter(|(id, _)| id / 1_000_000 == 50),
            ),
            _ => {}
        }
    }
}

async fn area_mission(c: &mut Client) -> u64 {
    c.send(&pb::AreaAchieveListReq { area_id: AREA }).await;
    let r: pb::AreaAchieveListRsp = next_named(c, "AreaAchieveListRsp").await.msg();
    (r.achieves.iter())
        .find(|a| a.achieve_id == AREA_MISSION)
        .map_or(0, |a| a.count)
}

/// A first finish counts once for the field's exploration and its area's mission; every
/// finish, repeats too, counts for the Atlas's challenge goals (told as they move, each
/// stopping at its target).
#[tokio::test]
async fn finishes_count_for_the_field_and_the_atlas() {
    let (srv, players) =
        server_with(&["a"], |db, rows| area_at_level_2(db, rows[0].player_id)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let explored = process(&mut c, FIELD_1).await;
    assert_eq!(area_mission(&mut c).await, 0);

    assert_eq!(
        heard(&mut c, SPEED, 50_000).await,
        [(ATLAS_3, 1), (ATLAS_5, 1), (ATLAS_8, 1)]
    );
    assert_eq!(process(&mut c, FIELD_1).await, explored + 1);
    assert_eq!(area_mission(&mut c).await, 1);

    assert_eq!(
        heard(&mut c, SPEED, 40_000).await,
        [(ATLAS_3, 2), (ATLAS_5, 2), (ATLAS_8, 2)],
        "a repeat counts for the Atlas"
    );
    assert_eq!(
        process(&mut c, FIELD_1).await,
        explored + 1,
        "not for exploration"
    );

    assert_eq!(
        heard(&mut c, STARS, 50_000).await,
        [(ATLAS_3, 3), (ATLAS_5, 3), (ATLAS_8, 3)]
    );
    assert_eq!(process(&mut c, FIELD_1).await, explored + 2);
    assert_eq!(area_mission(&mut c).await, 1, "its target is 1");
    assert_eq!(
        heard(&mut c, STARS, 45_000).await,
        [(ATLAS_5, 4), (ATLAS_8, 4)],
        "ATLAS_3 stopped at its 3"
    );

    // A failed run counts nothing.
    update(&mut c, SPEED, BattleState::Start, 0).await;
    update(&mut c, SPEED, BattleState::Fail, 0).await;
    c.send(&pb::AbilityBadgeListReq { scene_id: FIELD_1 }).await;
    let list: pb::AbilityBadgeListRsp = reply_named(&mut c, "AbilityBadgeListRsp").await.msg();
    let mut goals: Vec<(u32, u64)> = (list.ability_badge_achieves.iter())
        .filter(|a| [ATLAS_3, ATLAS_5, ATLAS_8].contains(&a.achieve_id))
        .map(|a| (a.achieve_id, a.count))
        .collect();
    goals.sort();
    assert_eq!(goals, [(ATLAS_3, 3), (ATLAS_5, 4), (ATLAS_8, 4)]);
}

/// An imported account's times came in its scenes' data, the same list in each: at login each
/// challenge's best moves to the records (a time already better is kept, a challenge without a
/// time dropped), the scenes keep none of their own, and each field counts its challenges.
#[tokio::test]
async fn times_in_imported_scenes_move_at_login() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        let times = |list: &[(u32, u32)]| -> Vec<pb::ChallengeData> {
            (list.iter())
                .map(|&(challenge_id, use_time)| pb::ChallengeData {
                    challenge_id,
                    use_time,
                    ..Default::default()
                })
                .collect()
        };
        scene(
            db,
            pid,
            pb::SceneData {
                scene_id: FIELD_1,
                challenges: times(&[(SPEED, 40_000), (FIELD_2_SPEED, 30_000), (STARS, 0)]),
                ..Default::default()
            },
        );
        scene(
            db,
            pid,
            pb::SceneData {
                scene_id: FIELD_2,
                challenges: times(&[(SPEED, 38_000), (FIELD_2_SPEED, 31_000), (SPEED_2, 20_000)]),
                ..Default::default()
            },
        );
        best(db, pid, SPEED_2, 15_000);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let want = [
        (SPEED, 38_000, 0, 0),
        (SPEED_2, 15_000, 0, 0),
        (FIELD_2_SPEED, 30_000, 0, 0),
    ];
    enter_field(&mut c).await;
    assert_eq!(listed(&mut c).await, want);
    assert_eq!(process(&mut c, FIELD_1).await, 2, "SPEED and SPEED_2");
    assert_eq!(process(&mut c, FIELD_2).await, 1, "FIELD_2_SPEED");

    drop(c);
    let pid = row.player_id;
    let stored = srv
        .store
        .call(move |db| {
            [FIELD_1, FIELD_2]
                .into_iter()
                .map(|s| db.scene_row(pid, s))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await
        .unwrap();
    for scene_row in stored {
        let data = pb::SceneData::decode(scene_row.unwrap().data.as_slice()).unwrap();
        assert!(data.challenges.is_empty(), "the scenes keep none");
    }
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    assert_eq!(listed(&mut c).await, want, "nothing moved twice");
}

/// A friend as the ranking shows them: id, online, name, their best times.
type Ranked = (u32, bool, String, Vec<(u32, u32)>);

/// The ranking lists each friend with a time (online ones from memory, a new best at once;
/// offline ones from the database), with their card and every best time; friends without a
/// time and players who are no friends are left out; the player's own times come apart.
#[tokio::test]
async fn friends_with_times_are_ranked() {
    let (srv, players) = server_with(
        &["me", "online", "offline", "none", "stranger"],
        |db, rows| {
            let [me, online, offline, none, stranger] = [0, 1, 2, 3, 4].map(|i| rows[i].player_id);
            for friend in [online, offline, none] {
                befriend(db, me, friend, 0);
            }
            best(db, me, SPEED, 30_000);
            best(db, online, STARS, 45_000);
            best(db, offline, SPEED_2, 20_000);
            best(db, offline, SPEED, 25_000);
            best(db, stranger, SPEED, 10_000);
        },
    )
    .await;
    let id = |i: usize| players[i].0.player_id;
    let (mut friend, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;

    let ranking = async |c: &mut Client| {
        c.send(&pb::ChallengeFriendRankReq {}).await;
        reply_named(c, "ChallengeFriendRankRsp")
            .await
            .msg::<pb::ChallengeFriendRankRsp>()
    };
    let times = |cache: &pb::PlayerChallengeCache| -> Vec<(u32, u32)> {
        (cache.challenge_infos.iter())
            .map(|i| (i.challenge_id, i.use_time))
            .collect()
    };
    let r = ranking(&mut c).await;
    assert_eq!(r.status, Status::Ok as i32);
    let own = r.self_challenge.unwrap();
    assert_eq!((own.player_id, times(&own)), (id(0), vec![(SPEED, 30_000)]));
    let mut ranked: Vec<Ranked> = (r.rank_info.iter())
        .map(|f| {
            let card = f.player_info.as_ref().unwrap();
            let cache = f.challenge.as_ref().unwrap();
            assert_eq!(cache.player_id, card.player_id);
            (
                card.player_id,
                card.is_online,
                card.nick_name.clone(),
                times(cache),
            )
        })
        .collect();
    ranked.sort();
    assert_eq!(
        ranked,
        [
            (id(1), true, "online".into(), vec![(STARS, 45_000)]),
            (
                id(2),
                false,
                "offline".into(),
                vec![(SPEED, 25_000), (SPEED_2, 20_000)]
            ),
        ]
    );

    enter_field(&mut friend).await;
    run(&mut friend, SPEED, 33_000).await;
    let r = ranking(&mut c).await;
    let online = (r.rank_info.iter())
        .find(|f| f.challenge.as_ref().unwrap().player_id == id(1))
        .unwrap();
    assert_eq!(
        times(online.challenge.as_ref().unwrap()),
        [(SPEED, 33_000), (STARS, 45_000)],
        "a new best at once"
    );

    // A player without friends: only their own.
    let (mut lone, _) = login(srv.gate, &players[4].0, &players[4].1).await;
    let r = ranking(&mut lone).await;
    assert!(r.rank_info.is_empty());
    assert_eq!(times(&r.self_challenge.unwrap()), [(SPEED, 10_000)]);
}
