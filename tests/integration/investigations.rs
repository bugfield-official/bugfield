//! Investigations (game::investigations): sending characters to an area, what comes back, and the
//! gap it may uncover.

use std::collections::BTreeSet;

use bugfield::config::Settings;
use bugfield::log::unix_ms;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, game_data, give, held, login, reply_named, server_on_settings, server_with, settings,
};

/// "Unlock Interstice".
const UNLOCK: u32 = 100_000_023;
const BEHAIM: u32 = 100_001_502;
const SAKURABA: u32 = 100_001_503;
const STARSTONES: u32 = 102;
/// Easy: 10 minutes for gold or Feline Tokens, and 30 minutes.
const EASY: u32 = 10101;
const LONGER: u32 = 10102;
const MIDDLE: u32 = 10201;
const HARD: u32 = 10301;
const OK: i32 = Status::Ok as i32;

/// How often a gap is found, in percent.
fn finding(found_percent: f64) -> Settings {
    let mut s = settings();
    s.gaps.found_percent = found_percent;
    s
}

fn started(db: &Db, player_id: u32, explore_id: u32, ago_s: i64, found: &[u32]) {
    let state = pb::PlayerExploreInfo {
        explore_id,
        start_time: unix_ms() - ago_s * 1000,
        collect_item_id: found.to_vec(),
        ..Default::default()
    };
    let state = state.encode_to_vec();
    db.put_record(player_id, System::Explores, 0, explore_id.into(), &state)
        .unwrap();
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> R {
    c.send(req).await;
    reply_named(c, R::NAME).await.msg()
}

async fn start(c: &mut Client, explore_id: u32) -> pb::ExploreRsp {
    let req = pb::ExploreReq {
        explore_id,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn hurry(c: &mut Client, explore_id: u32) -> pb::ExploreQuickFinishRsp {
    let req = pb::ExploreQuickFinishReq {
        explore_id,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn cancel(c: &mut Client, explore_id: u32) -> pb::ExploreCancelRsp {
    let req = pb::ExploreCancelReq {
        explore_id,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn collect(c: &mut Client, explore_id: u32) -> pb::ExploreRewardRsp {
    let req = pb::ExploreRewardReq {
        explore_id,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn perfect(c: &mut Client, explore_id: u32) -> pb::ExploreCollectRewardRsp {
    let req = pb::ExploreCollectRewardReq {
        explore_id,
        ..Default::default()
    };
    ask(c, &req).await
}

async fn list(c: &mut Client) -> Vec<pb::PlayerExploreInfo> {
    let r: pb::ExploreInitRsp = ask(c, &pb::ExploreInitReq {}).await;
    assert_eq!((r.status, r.activity_explore.len()), (OK, 0));
    r.explore
}

fn gained(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    let count = |d: &pb::ItemDetail| {
        let item = d.main_item.as_ref()?;
        match item.item.as_ref()? {
            pb::item_info::Item::BaseItem(b) => Some((item.item_id, b.num)),
            _ => None,
        }
    };
    items.iter().filter_map(count).collect()
}

/// One investigation from its start to its item, which the player holds after the next login; the
/// area remembers what was found there.
#[tokio::test]
async fn an_investigation_brings_an_item_of_its_area() {
    let (srv, players) = server_with(&["now", "later"], |db, p| {
        for p in p {
            give(db, p.player_id, UNLOCK, 1);
        }
        started(db, p[1].player_id, EASY, 600, &[]);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(list(&mut c).await, [], "nothing investigated yet");
    let before = unix_ms();
    let r = start(&mut c, EASY).await;
    let run = r.explore.expect("the area");
    assert_eq!((r.status, run.explore_id), (OK, EASY));
    assert!((before..=unix_ms()).contains(&run.start_time));
    assert_eq!(list(&mut c).await, [run]);
    let early = collect(&mut c, EASY).await.status;
    assert_eq!(early, Status::ExploreNotFinish as i32);

    let (mut c, frames) = login(srv.gate, &players[1].0, &players[1].1).await;
    let r = collect(&mut c, EASY).await;
    let [(item, count)] = gained(&r.reward_item)[..] else {
        panic!("one item: {:?}", r.reward_item);
    };
    assert_eq!((r.status, r.explore_id), (OK, EASY));
    assert!([(101, 100), (109, 20)].contains(&(item, count)));
    let state = r.explore.unwrap();
    assert_eq!((state.start_time, &state.collect_item_id), (0, &vec![item]));
    assert_eq!(list(&mut c).await, [state]);
    let again = collect(&mut c, EASY).await.status;
    assert_eq!(again, Status::ExploreNotExists as i32, "collected once");
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, after) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(held(&after, item), held(&frames, item) + count);
}

/// Ending one early costs a Starstone for each whole minute left; a cancelled one costs and gives
/// nothing, and the area can be investigated again.
#[tokio::test]
async fn an_investigation_can_be_hurried_or_cancelled() {
    let (srv, players) = server_with(&["a", "poor", "last minute"], |db, p| {
        for p in p {
            give(db, p.player_id, UNLOCK, 1);
        }
        give(db, p[0].player_id, STARSTONES, 100);
        give(db, p[1].player_id, STARSTONES, 28);
        started(db, p[2].player_id, EASY, 541, &[]);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _) = login(srv.gate, row, token).await;
    assert_eq!(start(&mut c, LONGER).await.status, OK);
    let r = cancel(&mut c, LONGER).await;
    assert_eq!((r.status, r.explore_id), (OK, LONGER));
    assert_eq!(r.explore.unwrap().start_time, 0);
    assert_eq!(start(&mut c, LONGER).await.status, OK, "again");
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let r = hurry(&mut c, LONGER).await;
    assert_eq!(r.status, OK);
    assert!(r.explore.unwrap().is_quick_finish);
    let twice = hurry(&mut c, LONGER).await.status;
    assert_eq!(twice, Status::BadReq as i32, "over already");
    let r = collect(&mut c, LONGER).await;
    let state = r.explore.unwrap();
    assert_eq!((r.status, r.reward_item.len()), (OK, 1));
    assert!(!state.is_quick_finish && state.start_time == 0);
    drop(c);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_c, frames) = login(srv.gate, row, token).await;
    assert_eq!(held(&frames, STARSTONES), 71, "29 whole minutes of 30");

    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    start(&mut c, LONGER).await;
    let r = hurry(&mut c, LONGER).await.status;
    assert_eq!(r, Status::ItemNotEnough as i32);
    let run = list(&mut c).await;
    assert!(run[0].start_time > 0 && !run[0].is_quick_finish, "goes on");
    let (mut c, _) = login(srv.gate, &players[2].0, &players[2].1).await;
    assert_eq!(hurry(&mut c, EASY).await.status, OK, "under a minute left");
}

/// Every refusal: the feature closed, no such area, one closed, one too many, none running.
#[tokio::test]
async fn what_cannot_be_investigated() {
    let (srv, players) = server_with(&["a", "closed"], |db, p| {
        give(db, p[0].player_id, UNLOCK, 1);
        give(db, p[0].player_id, BEHAIM, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let closed = Status::FunctionUnlock as i32;
    assert_eq!(start(&mut c, EASY).await.status, closed);
    assert_eq!(hurry(&mut c, EASY).await.status, closed);
    assert_eq!(cancel(&mut c, EASY).await.status, closed);
    assert_eq!(collect(&mut c, EASY).await.status, closed);
    assert_eq!(perfect(&mut c, EASY).await.status, closed);

    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let unknown = Status::CfgNotFound as i32;
    for id in [0, 101, 99_999] {
        assert_eq!(start(&mut c, id).await.status, unknown);
        assert_eq!(hurry(&mut c, id).await.status, unknown);
        assert_eq!(cancel(&mut c, id).await.status, unknown);
        assert_eq!(collect(&mut c, id).await.status, unknown);
        assert_eq!(perfect(&mut c, id).await.status, unknown);
    }
    let event = pb::ExploreReq {
        explore_id: EASY,
        is_activity: true,
    };
    let event: pb::ExploreRsp = ask(&mut c, &event).await;
    assert_eq!(event.status, unknown, "an event's area");

    let none = Status::ExploreNotExists as i32;
    assert_eq!(hurry(&mut c, EASY).await.status, none);
    assert_eq!(cancel(&mut c, EASY).await.status, none);
    assert_eq!(collect(&mut c, EASY).await.status, none);
    let locked = start(&mut c, HARD).await.status;
    assert_eq!(locked, Status::SceneNotUnlock as i32);
    assert_eq!(list(&mut c).await, [], "nothing was kept");

    assert_eq!(start(&mut c, MIDDLE).await.status, OK, "its item is held");
    let same = start(&mut c, MIDDLE).await.status;
    assert_eq!(same, Status::ExploreInProgress as i32);
    let second = start(&mut c, EASY).await.status;
    assert_eq!(second, Status::ExploreNumLimit as i32);
}

/// Every item of an area turns up in time, and none of another; then the area's one reward for a
/// perfect investigation, by its difficulty.
#[tokio::test]
async fn everything_found_in_an_area_pays_once() {
    let all = |area: u32| -> Vec<u32> {
        let items = &game_data().investigations.areas[&area].items;
        items.iter().map(|i| i.0).collect()
    };
    let (srv, players) = server_with(&["finder", "easy", "middle", "hard"], |db, p| {
        for p in p {
            give(db, p.player_id, UNLOCK, 1);
        }
        give(db, p[0].player_id, STARSTONES, 10_000);
        for (p, area) in p[1..].iter().zip([EASY, MIDDLE, HARD]) {
            started(db, p.player_id, area, 0, &all(area));
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut found = BTreeSet::new();
    for _ in 0..80 {
        if found.len() == all(LONGER).len() {
            break;
        }
        let r = perfect(&mut c, LONGER).await.status;
        assert_eq!(r, Status::ExploreCollectNotFinish as i32, "{found:?}");
        start(&mut c, LONGER).await;
        hurry(&mut c, LONGER).await;
        let r = collect(&mut c, LONGER).await;
        found.extend(gained(&r.reward_item).iter().map(|i| i.0));
        let kept = r.explore.unwrap().collect_item_id;
        assert_eq!(kept.len(), found.len(), "each item once: {kept:?}");
    }
    assert_eq!(found, all(LONGER).into_iter().collect());

    for (p, (area, stones)) in (players[1..].iter()).zip([(EASY, 50), (MIDDLE, 100), (HARD, 150)]) {
        let (mut c, _) = login(srv.gate, &p.0, &p.1).await;
        let r = perfect(&mut c, area).await;
        assert_eq!((r.status, r.explore_id), (OK, area));
        assert_eq!(gained(&r.reward_item), [(STARSTONES, stones)]);
        assert!(r.explore.unwrap().collect_reward);
        let again = perfect(&mut c, area).await.status;
        assert_eq!(again, Status::AlreadyGotReward as i32);
        assert!(list(&mut c).await[0].collect_reward);
    }
}

/// The gap found goes by the area's difficulty, and no other is found while it is there.
#[tokio::test]
async fn an_investigation_may_uncover_a_gap() {
    let cases = [
        ("easy", EASY, 101),
        ("middle", MIDDLE, 102),
        ("hard", HARD, 103),
    ];
    for (percent, finds) in [(100.0, true), (0.0, false)] {
        let names = cases.map(|c| c.0);
        let db = Db::open_in_memory().unwrap();
        let (srv, players) = server_on_settings(db, &names, finding(percent), |db, p| {
            for (p, (_, area, _)) in p.iter().zip(cases) {
                for item in [UNLOCK, BEHAIM, SAKURABA] {
                    give(db, p.player_id, item, 1);
                }
                give(db, p.player_id, STARSTONES, 5000);
                started(db, p.player_id, area, 36_000, &[]);
            }
        })
        .await;
        for (p, (name, area, gap)) in players.iter().zip(cases) {
            let (mut c, _) = login(srv.gate, &p.0, &p.1).await;
            let r = collect(&mut c, area).await;
            assert_eq!(r.interval_id, if finds { gap } else { 0 }, "{name}");
            start(&mut c, EASY).await;
            hurry(&mut c, EASY).await;
            let r = collect(&mut c, EASY).await;
            assert_eq!((r.status, r.interval_id), (OK, 0), "{name}, the second");
        }
    }
}
