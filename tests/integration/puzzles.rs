//! World puzzles (game::puzzles), with the client's requests: a puzzle started
//! (RiddleStateUpdateReq{riddle_id}), given up ({riddle_id, Fail}) or ended ({riddle_id, Finish,
//! is_win}); the won ones kept, their chests, what a win counts for, and wins an imported
//! account kept in its scenes.

use bugfield::proto::pb::{self, BattleState, TreasureBoxType};
use bugfield::proto::{Message, Status};
use bugfield::store::{Db, System};

use crate::challenge::{contents, no_refill, process, rate_told, run, scene};
use crate::chests::{open, pickup};
use crate::common::{
    Client, Frame, enter_field, game_day_start, give, held, login, login_main, next_named,
    reply_named, server, server_on_settings, server_with,
};

const FIELD_1: u32 = 1;
const FIELD_2: u32 = 2;
/// Field 1's puzzles of area 1006.
const DRUM: u32 = 100_002;
const DRUM_2: u32 = 400_003;
/// Another puzzle of field 1, in area 1004.
const THIRD: u32 = 100_001;
/// Field 2's puzzle.
const FIELD_2_PUZZLE: u32 = 602_001;
/// Area 1006's mission at level 2: both its puzzles won.
const AREA: u32 = 1006;
const AREA_MISSION: u32 = 10_622;
/// The Atlas's goals of puzzles won in field 1: 3, 6 and 10.
const ATLAS: [u32; 3] = [50_101_130, 50_101_131, 50_101_132];
/// The book's goals of 10, 30 and 50 puzzles won anywhere.
const BOOK: [u32; 3] = [60_020_101, 60_020_102, 60_020_103];
/// Field 1001, a puzzle of its, and the book's goals of 10, 20 and 30 puzzles won there.
const CHRISTMAS: u32 = 1001;
const GIFT_BOXES: u32 = 1_551_003;
const BOOK_CHRISTMAS: [u32; 3] = [60_100_101, 60_100_102, 60_100_103];
/// The chests a first win and a repeat drop.
const FIRST_BOX: u32 = 1002;
const REPEAT_BOX: u32 = 2002;
const PLAYER_EXP: u32 = 1;
const GOLD: u32 = 101;
const STARSTONES: u32 = 102;
/// Treasure Chest Spawn Points (game::fatigue).
const CHEST_POINTS: u32 = 115;
/// A challenge of field 1.
const SPEED: u32 = 100_001;
/// Challenges record kind of a won puzzle.
const WON: i64 = 1;

const START: BattleState = BattleState::Start;
const FINISH: BattleState = BattleState::Finish;
const FAIL: BattleState = BattleState::Fail;
const OK: i32 = Status::Ok as i32;

/// The frames a request brings, up to its reply.
async fn frames(c: &mut Client, riddle_id: u32, state: BattleState, is_win: bool) -> Vec<Frame> {
    c.send(&pb::RiddleStateUpdateReq {
        riddle_id,
        battle_state: state as i32,
        is_win,
    })
    .await;
    let mut got: Vec<Frame> = Vec::new();
    while got.last().is_none_or(|f| f.name != "RiddleStateUpdateRsp") {
        got.push(c.recv_one().await);
    }
    got
}

async fn update(
    c: &mut Client,
    riddle_id: u32,
    state: BattleState,
    is_win: bool,
) -> pb::RiddleStateUpdateRsp {
    (frames(c, riddle_id, state, is_win).await.last().unwrap()).msg()
}

/// A puzzle started and won: the frames up to the win's reply, and that reply.
async fn win(c: &mut Client, riddle_id: u32) -> (Vec<Frame>, pb::RiddleStateUpdateRsp) {
    let r = update(c, riddle_id, START, false).await;
    assert_eq!(r.status, OK, "start {riddle_id}");
    let got = frames(c, riddle_id, FINISH, true).await;
    let r: pb::RiddleStateUpdateRsp = got.last().unwrap().msg();
    assert_eq!(r.status, OK, "win {riddle_id}");
    (got, r)
}

/// A reply's puzzle as (id, won, state).
fn shown(r: &pb::RiddleStateUpdateRsp) -> (u32, bool, i32) {
    assert_eq!(r.status, OK);
    let d = r.riddle_data.unwrap();
    (d.riddle_id, d.is_win, d.state)
}

/// Into field 1 again: the puzzles its scene data lists, as (id, won).
async fn listed(c: &mut Client) -> Vec<(u32, bool)> {
    c.send(&pb::ChangeSceneChannelReq {
        scene_id: FIELD_1,
        ..Default::default()
    })
    .await;
    let n: pb::SceneDataNotice = next_named(c, "SceneDataNotice").await.msg();
    (n.data.unwrap().riddles.iter())
        .map(|r| (r.riddle_id, r.is_win))
        .collect()
}

/// A puzzle won before, in a player's records (in `server_with`'s prepare).
fn won(db: &Db, player_id: u32, riddle_id: u32) {
    let data = pb::RiddleData {
        riddle_id,
        is_win: true,
        ..Default::default()
    };
    let data = data.encode_to_vec();
    db.put_record(player_id, System::Challenges, WON, riddle_id.into(), &data)
        .unwrap();
}

/// A puzzle starts, and is given up or ended without a win with nothing kept and no chest. Won,
/// it stays won: through a start, a give-up and a login, and in every scene's data.
#[tokio::test]
async fn a_won_puzzle_stays_won() {
    let (srv, players) = server(&["a"]).await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;

    let r = update(&mut c, DRUM, START, false).await;
    assert_eq!(shown(&r), (DRUM, false, START as i32));
    for (state, is_win) in [
        (FAIL, false),
        (FAIL, true),
        (BattleState::Reset, false),
        (BattleState::Close, false),
        (FINISH, false),
    ] {
        update(&mut c, DRUM, START, false).await;
        let r = update(&mut c, DRUM, state, is_win).await;
        assert_eq!(shown(&r), (DRUM, false, state as i32), "{state:?}");
        assert!(r.dynamic_treasure_box_base_info.is_none(), "{state:?}");
    }
    assert_eq!(listed(&mut c).await, []);

    let (_, r) = win(&mut c, DRUM).await;
    assert_eq!(shown(&r), (DRUM, true, FINISH as i32));
    let r = update(&mut c, DRUM, START, false).await;
    assert_eq!(shown(&r), (DRUM, true, START as i32), "won before");
    let r = update(&mut c, DRUM, FAIL, false).await;
    assert_eq!(shown(&r), (DRUM, true, FAIL as i32), "still won");
    update(&mut c, DRUM, START, false).await;
    let r = update(&mut c, DRUM, FINISH, false).await;
    assert_eq!(shown(&r), (DRUM, true, FINISH as i32), "still won");
    assert!(r.dynamic_treasure_box_base_info.is_none(), "but not again");
    assert_eq!(listed(&mut c).await, [(DRUM, true)]);

    drop(c);
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    assert_eq!(listed(&mut c).await, [(DRUM, true)]);
    let r = update(&mut c, DRUM, START, false).await;
    assert_eq!(shown(&r), (DRUM, true, START as i32));
}

/// Refused, with nothing kept: a puzzle the tables lack, one of another field, an end without a
/// start, a start while another runs, another puzzle's end, the end of one left behind, a second
/// end.
#[tokio::test]
async fn refusals_change_nothing() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let status = async |c: &mut Client, id, state| {
        let r = update(c, id, state, state == FINISH).await;
        if r.status != OK {
            assert!(r.riddle_data.is_none() && r.dynamic_treasure_box_base_info.is_none());
        }
        r.status
    };
    let (bad, unknown, not_started) = (
        Status::BadReq as i32,
        Status::CfgNotFound as i32,
        Status::RiddleNotStart as i32,
    );

    assert_eq!(status(&mut c, DRUM, START).await, bad, "in the plaza");
    enter_field(&mut c).await;
    assert_eq!(status(&mut c, 0, START).await, unknown);
    assert_eq!(status(&mut c, 12_345, START).await, unknown);
    assert_eq!(status(&mut c, FIELD_2_PUZZLE, START).await, bad);
    for state in [FINISH, FAIL, BattleState::Reset, BattleState::Close] {
        assert_eq!(status(&mut c, DRUM, state).await, not_started, "{state:?}");
    }

    assert_eq!(status(&mut c, DRUM, START).await, OK);
    assert_eq!(status(&mut c, DRUM_2, FINISH).await, not_started, "another");
    let not_over = Status::RiddleNotEnd as i32;
    assert_eq!(status(&mut c, DRUM_2, START).await, not_over);
    for (id, state) in [(DRUM, START), (DRUM, FAIL), (DRUM_2, START)] {
        assert_eq!(status(&mut c, id, state).await, OK, "{id} {state:?}");
    }
    assert_eq!(listed(&mut c).await, [], "nothing kept");
    assert_eq!(status(&mut c, DRUM_2, FINISH).await, not_started, "left");

    assert_eq!(status(&mut c, DRUM_2, START).await, OK);
    assert_eq!(status(&mut c, DRUM_2, FINISH).await, OK);
    assert_eq!(status(&mut c, DRUM_2, FINISH).await, not_started, "ended");
    assert_eq!(listed(&mut c).await, [(DRUM_2, true)]);
}

/// A challenge and a puzzle run side by side, and a dungeon entered ends both.
#[tokio::test]
async fn a_challenge_and_a_puzzle_do_not_wait_for_each_other() {
    let (srv, players) = server(&["a"]).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let challenge = async |c: &mut Client, id, state| {
        crate::challenge::update(c, id, state, 30_000).await.status
    };
    assert_eq!(challenge(&mut c, SPEED, START).await, OK);
    assert_eq!(update(&mut c, DRUM, START, false).await.status, OK);
    assert_eq!(challenge(&mut c, SPEED, FINISH).await, OK);
    assert_eq!(update(&mut c, DRUM, FINISH, true).await.status, OK);

    assert_eq!(challenge(&mut c, SPEED, START).await, OK);
    assert_eq!(update(&mut c, DRUM, START, false).await.status, OK);
    let entered = crate::aberrant_fields::enter(&mut c, crate::aberrant_fields::FIELD).await;
    assert_eq!(entered.status, OK);
    crate::aberrant_fields::exit(&mut c).await;
    let not_started = (
        Status::ChallengeNotStart as i32,
        Status::RiddleNotStart as i32,
    );
    let ends = (
        challenge(&mut c, SPEED, FINISH).await,
        update(&mut c, DRUM, FINISH, true).await.status,
    );
    assert_eq!(ends, not_started);
}

/// A first win's chest holds 175 player EXP and 10 Starstones and drops even past the day's
/// ten, once.
#[tokio::test]
async fn a_first_win_drops_its_reward() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        db.put_counter(pid, "riddle_chests", 10).unwrap();
        db.put_counter(pid, "riddle_chests_day", game_day_start())
            .unwrap();
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _, notices) = login_main(srv.gate, row, token).await;
    let starstones = held(&notices, STARSTONES);
    enter_field(&mut c).await;

    let (_, r) = win(&mut c, DRUM).await;
    let chest = r.dynamic_treasure_box_base_info.expect("a first win's");
    assert_eq!(chest.box_id, FIRST_BOX);
    let opened = open(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(contents(&opened), [(PLAYER_EXP, 175), (STARSTONES, 10)]);
    let picked = pickup(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(picked.status, OK);
    let (_, r) = win(&mut c, DRUM).await;
    assert!(
        r.dynamic_treasure_box_base_info.is_none(),
        "a repeat past the ten"
    );
    assert_eq!(shown(&r), (DRUM, true, FINISH as i32));

    drop(c);
    let (_c, _, notices) = login_main(srv.gate, row, token).await;
    assert_eq!(held(&notices, STARSTONES), starstones + 10);
}

/// Every chest takes a chest point. A repeat's holds the field's gold alone; puzzles and
/// challenges share the day's ten.
#[tokio::test]
async fn repeats_share_the_days_ten_chests_with_challenges() {
    let (srv, players) = server_on_settings(
        Db::open_in_memory().unwrap(),
        &["a"],
        no_refill(),
        |db, rows| {
            let pid = rows[0].player_id;
            give(db, pid, CHEST_POINTS, 100);
            db.put_counter(pid, "riddle_chests", 8).unwrap();
            db.put_counter(pid, "riddle_chests_day", game_day_start())
                .unwrap();
        },
    )
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;

    let (got, _) = win(&mut c, DRUM).await;
    assert_eq!(rate_told(&got), Some(99), "a first win's takes a point");
    let (got, r) = win(&mut c, DRUM).await;
    assert_eq!(rate_told(&got), Some(98), "a repeat's too");
    let chest = r.dynamic_treasure_box_base_info.expect("the ninth");
    assert_eq!(chest.box_id, REPEAT_BOX);
    let opened = open(&mut c, TreasureBoxType::Dynamic, chest.index).await;
    assert_eq!(contents(&opened), [(GOLD, 10)]);

    run(&mut c, SPEED, 50_000).await;
    let r = run(&mut c, SPEED, 40_000).await;
    let chest = r.dynamic_treasure_box_base_info.expect("the tenth");
    assert_eq!(chest.box_id, REPEAT_BOX);
    let (got, r) = win(&mut c, DRUM).await;
    assert!(r.dynamic_treasure_box_base_info.is_none(), "ten today");
    assert_eq!(rate_told(&got), None, "no chest, no point");
    let r = run(&mut c, SPEED, 39_000).await;
    assert!(r.dynamic_treasure_box_base_info.is_none(), "for both");
}

/// The puzzle goals the client is told of after a win, until a list asked after it.
async fn heard(c: &mut Client, riddle_id: u32) -> Vec<(u32, u64)> {
    win(c, riddle_id).await;
    c.send(&pb::AbilityBadgeListReq { scene_id: FIELD_1 }).await;
    let ours = [ATLAS, BOOK, BOOK_CHRISTMAS].concat();
    let mut got = Vec::new();
    loop {
        let f = c.recv_one().await;
        match f.name {
            "AbilityBadgeListRsp" => break,
            "AchieveNotice" => got.extend(
                (f.msg::<pb::AchieveNotice>().achieves.iter())
                    .map(|a| (a.achieve_id, a.count))
                    .filter(|(id, _)| ours.contains(id)),
            ),
            _ => {}
        }
    }
    got.sort();
    got
}

async fn area_mission(c: &mut Client) -> u64 {
    c.send(&pb::AreaAchieveListReq { area_id: AREA }).await;
    let r: pb::AreaAchieveListRsp = reply_named(c, "AreaAchieveListRsp").await.msg();
    (r.achieves.iter())
        .find(|a| a.achieve_id == AREA_MISSION)
        .expect("the level's mission")
        .count
}

/// A first win counts once for the field's exploration and its area's mission; every win,
/// repeats too, for the goals of puzzles won, each stopping at its target. A puzzle given up
/// counts for nothing.
#[tokio::test]
async fn wins_count_for_the_field_and_the_goals() {
    let (srv, players) = server_with(&["a"], |db, rows| {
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
        scene(db, rows[0].player_id, data);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    enter_field(&mut c).await;
    let explored = process(&mut c, FIELD_1).await;
    update(&mut c, DRUM, START, false).await;
    update(&mut c, DRUM, FAIL, false).await;
    assert_eq!(process(&mut c, FIELD_1).await, explored);
    assert_eq!(area_mission(&mut c).await, 0);

    let all = |n| {
        [ATLAS, BOOK]
            .concat()
            .iter()
            .map(|g| (*g, n))
            .collect::<Vec<_>>()
    };
    assert_eq!(heard(&mut c, DRUM).await, all(1));
    assert_eq!(process(&mut c, FIELD_1).await, explored + 1);
    assert_eq!(area_mission(&mut c).await, 1);

    assert_eq!(heard(&mut c, DRUM).await, all(2), "a repeat counts");
    assert_eq!(process(&mut c, FIELD_1).await, explored + 1, "not here");
    assert_eq!(area_mission(&mut c).await, 1, "nor here");

    assert_eq!(heard(&mut c, DRUM_2).await, all(3));
    assert_eq!(process(&mut c, FIELD_1).await, explored + 2);
    assert_eq!(area_mission(&mut c).await, 2);

    assert_eq!(
        heard(&mut c, THIRD).await,
        all(4)[1..],
        "the goal of three stopped"
    );
    assert_eq!(process(&mut c, FIELD_1).await, explored + 3);
    assert_eq!(area_mission(&mut c).await, 2, "another area's");

    c.send(&pb::ChangeSceneChannelReq {
        scene_id: CHRISTMAS,
        ..Default::default()
    })
    .await;
    next_named(&mut c, "SceneDataNotice").await;
    let there = |here, anywhere| {
        let goals = BOOK.map(|g| (g, anywhere));
        [goals, BOOK_CHRISTMAS.map(|g| (g, here))].concat()
    };
    assert_eq!(heard(&mut c, GIFT_BOXES).await, there(1, 5));
    assert_eq!(heard(&mut c, GIFT_BOXES).await, there(2, 6));
    assert_eq!(process(&mut c, CHRISTMAS).await, 1);
    assert_eq!(process(&mut c, FIELD_1).await, explored + 3);
}

/// An imported account's won puzzles came in its scenes' data, the same list in each: at login
/// they move to the records (one not won is dropped), the scenes keep none of their own, and
/// each field counts its puzzles.
#[tokio::test]
async fn wins_in_imported_scenes_move_at_login() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        let riddles = |list: &[(u32, bool)]| -> Vec<pb::RiddleData> {
            (list.iter())
                .map(|&(riddle_id, is_win)| pb::RiddleData {
                    riddle_id,
                    is_win,
                    ..Default::default()
                })
                .collect()
        };
        for (scene_id, list) in [
            (
                FIELD_1,
                [(DRUM, true), (FIELD_2_PUZZLE, true), (THIRD, false)],
            ),
            (
                FIELD_2,
                [(DRUM, true), (FIELD_2_PUZZLE, true), (THIRD, false)],
            ),
        ] {
            let data = pb::SceneData {
                scene_id,
                riddles: riddles(&list),
                ..Default::default()
            };
            scene(db, pid, data);
        }
        won(db, pid, DRUM_2);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    let want = [(DRUM, true), (DRUM_2, true), (FIELD_2_PUZZLE, true)];
    enter_field(&mut c).await;
    assert_eq!(listed(&mut c).await, want);
    assert_eq!(process(&mut c, FIELD_1).await, 2, "DRUM and DRUM_2");
    assert_eq!(process(&mut c, FIELD_2).await, 1, "FIELD_2_PUZZLE");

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
        assert!(data.riddles.is_empty(), "the scenes keep none");
    }
    let (mut c, _) = login(srv.gate, row, token).await;
    enter_field(&mut c).await;
    assert_eq!(listed(&mut c).await, want, "nothing moved twice");
}
