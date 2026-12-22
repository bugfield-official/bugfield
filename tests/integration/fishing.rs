//! Fishing with the client's FishingReq body (Lv.1 bait 5021001, Fishing Pole 1006001, pond
//! 1001): the cast decided at once, paid and delivered by the server's own FishingResultNotice;
//! IS_FISHING for a second cast; a cancel costs nothing.

use bugfield::game::life::{BASE, SKILLS};
use bugfield::game::periods::Period;
use bugfield::game::scene::{is_day, tod_time};
use bugfield::gamedata::fishing::{EVENT_CHANCES, WAIT_S, wait_s};
use bugfield::log::unix_now;
use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, Frame, game_data, give, give_weapon, login, next_named, reply_named,
    server_on_settings, server_with, settings,
};

const BAIT: u32 = 5_021_001;
const BAIT_2: u32 = 5_021_002;
const ROD: u32 = 1_006_001;
const POND: u32 = 1_001;
const COIN: u32 = 11;

fn cast(bait: u32) -> pb::FishingReq {
    pb::FishingReq {
        is_cancel: false,
        fishing_box_id: bait,
        fishing_rod_id: ROD,
        fishing_pond_id: POND,
    }
}

fn angler(db: &Db, pid: u32, fishing_level: u32) {
    let base = pb::LifeBaseInfo {
        life_type: LifeType::Fishing as i32,
        level: fishing_level,
        proficiency_value: 0,
    };
    db.put_record(
        pid,
        System::Life,
        BASE,
        LifeType::Fishing as i64,
        &base.encode_to_vec(),
    )
    .unwrap();
    give(db, pid, BAIT, 5);
    give(db, pid, BAIT_2, 5);
    give(db, pid, COIN, 5);
    give_weapon(db, pid, ROD, 22, 1000);
    // The day's energy refill done: a cast's cost shows on what was given.
    let today = Period::Day.start_at(unix_now(), settings().time_zone.into());
    db.put_counter(pid, "energy_refilled", today).unwrap();
}

/// A fishing level 10 angler with these fishing skills (id, level) and stock for 100 casts.
fn skilled_angler(db: &Db, pid: u32, skills: &[(u32, u32)]) {
    angler(db, pid, 10);
    give(db, pid, BAIT, 100);
    give(db, pid, COIN, 100);
    let skills = pb::LifeSkill {
        life_type: LifeType::Fishing as i32,
        life_skill_info: skills
            .iter()
            .map(|&(skill_id, lv)| pb::SingleLifeSkillInfo {
                skill_id,
                lv,
                start_study_time: -1,
            })
            .collect(),
    };
    db.put_record(
        pid,
        System::Life,
        SKILLS,
        LifeType::Fishing as i64,
        &skills.encode_to_vec(),
    )
    .unwrap();
}

async fn fish(c: &mut Client, req: &pb::FishingReq) -> pb::FishingRsp {
    c.send(req).await;
    reply_named(c, "FishingRsp").await.msg()
}

/// `n` casts of Lv.1 bait, each waited out: what each cast was told.
async fn casts(c: &mut Client, n: usize) -> Vec<pb::FishingEventResult> {
    let mut told = Vec::new();
    for _ in 0..n {
        let r = fish(c, &cast(BAIT)).await;
        assert_eq!(r.status, Status::Ok as i32);
        told.push(r.fishing_event_result.expect("the cast"));
        next_named(c, "FishingResultNotice").await;
    }
    told
}

fn amounts(items: &[pb::ItemDetail]) -> Vec<(u32, i64)> {
    items
        .iter()
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect()
}

#[tokio::test]
async fn a_cast_is_decided_at_once_and_paid_when_its_result_comes() {
    let (srv, players) = server_with(&["a"], |db, rows| angler(db, rows[0].player_id, 2)).await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let r = fish(&mut c, &cast(BAIT)).await;
    assert_eq!(r.status, Status::Ok as i32);
    let result = r.fishing_event_result.expect("the cast");
    assert!(WAIT_S.contains(&result.cost_time), "{}", result.cost_time);
    let known: Vec<u32> = EVENT_CHANCES.iter().map(|e| e.0).collect();
    assert!(
        result
            .fishing_event_list
            .iter()
            .all(|e| known.contains(&e.id))
    );
    let data = &game_data().fishing;
    let mut wear = 0;
    for f in &result.fish_infos {
        let row = data
            .fish
            .iter()
            .find(|x| x.id == f.id)
            .expect("a FishingInfo catch");
        assert!(row.need_level <= 2, "fishing level 2 can't catch {}", f.id);
        assert!((row.min as f32..=row.max as f32).contains(&f.length));
        wear += row.wear();
    }
    let wear_events = result
        .fishing_event_list
        .iter()
        .filter(|e| (e.id, e.index) == (100, 1) || (e.id, e.index) == (300, 1))
        .count() as u32;
    assert_eq!(
        result.cost_endurance,
        wear + 5 * wear_events,
        "the wear rule"
    );

    // The server pushes the result itself (tests: at once): bait and coin totals, the catch.
    let notice = next_named(&mut c, "FishingResultNotice")
        .await
        .msg::<pb::FishingResultNotice>();
    let got = amounts(&notice.items);
    assert_eq!(&got[..2], &[(BAIT, 4), (COIN, 4)], "paid now: new totals");
    let caught: Vec<u32> = got[2..].iter().map(|g| g.0).collect();
    let told: Vec<u32> = result.fish_infos.iter().map(|f| f.id).collect();
    assert_eq!(caught, told, "what the cast said");
    let next: Frame = c.recv_one().await;
    assert_eq!(next.name, "PackNotice", "the bag follows");
}

#[tokio::test]
async fn windfall_alone_gives_a_second_catch_without_the_event() {
    const LUCK: u32 = 30_100;
    const WINDFALL: u32 = 30_200;
    let (srv, players) = server_with(&["windfall", "none"], |db, rows| {
        skilled_angler(db, rows[0].player_id, &[(LUCK, 10), (WINDFALL, 10)]);
        skilled_angler(db, rows[1].player_id, &[]);
    })
    .await;
    // Event 300 variant 2 is the other way to a second catch.
    let windfalls = |told: &[pb::FishingEventResult]| {
        told.iter()
            .filter(|r| r.fish_infos.len() > 1)
            .filter(|r| {
                !r.fishing_event_list
                    .iter()
                    .any(|e| (e.id, e.index) == (300, 2))
            })
            .count()
    };
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // Windfall Lv.10 (0.14) with Luck Lv.10: none in 100 casts would be 3 in a million.
    assert!(windfalls(&casts(&mut c, 100).await) > 0);
    let (mut c, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    assert_eq!(
        windfalls(&casts(&mut c, 40).await),
        0,
        "no skill, no windfall"
    );
}

#[tokio::test]
async fn a_learnt_skill_shows_its_event_and_no_other_skill_does() {
    const SMALL_FISH_MASTERY: u32 = 30_400;
    let (srv, players) = server_with(&["a"], |db, rows| {
        skilled_angler(db, rows[0].player_id, &[(SMALL_FISH_MASTERY, 2)])
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let shown: Vec<u32> = casts(&mut c, 40)
        .await
        .iter()
        .flat_map(|r| r.fishing_event_list.iter().map(|e| e.id))
        .filter(|id| [210, 220, 230].contains(id))
        .collect();
    // About 0.29 a cast, so none in 40 would be about 1 in a million.
    assert!(shown.contains(&210), "Small Fish Mastery's event");
    assert!(shown.iter().all(|&id| id == 210), "{shown:?}");
}

#[test]
fn mastery_shortens_the_wait() {
    // No Mastery: the base itself.
    assert_eq!(wait_s(6, 0.0), 6);
    assert_eq!(wait_s(24, 0.0), 24);
    // Mastery Lv.4 (0.16): 5-20, with 5, 10 and 15 from two bases each.
    let waits: Vec<u32> = WAIT_S.map(|b| wait_s(b, 0.16)).collect();
    assert_eq!((waits[0], *waits.last().unwrap()), (5, 20));
    for twice in [5, 10, 15] {
        assert_eq!(waits.iter().filter(|&&w| w == twice).count(), 2, "{twice}");
    }
    assert!((5..=20).all(|w| waits.contains(&w)), "every second of 5-20");
}

#[tokio::test]
async fn one_cast_at_a_time_and_a_cancel_costs_nothing() {
    // Real waits (6-24 s), so the first cast is still waiting for the next requests.
    let mut slow = settings();
    slow.world.fishing_ms_per_s = 1000;
    let (srv, players) =
        server_on_settings(Db::open_in_memory().unwrap(), &["a"], slow, |db, rows| {
            angler(db, rows[0].player_id, 2)
        })
        .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // A second cast while one waits gets IS_FISHING; {is_cancel} is answered {isCancel}.
    assert_eq!(fish(&mut c, &cast(BAIT)).await.status, Status::Ok as i32);
    assert_eq!(
        fish(&mut c, &cast(BAIT)).await.status,
        Status::IsFishing as i32
    );
    let r = fish(
        &mut c,
        &pb::FishingReq {
            is_cancel: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!((r.status, r.is_cancel), (Status::Ok as i32, true));
    // Dropped: no result comes (nothing paid), and a new cast may start.
    assert!(c.silent(1500).await, "a cancelled cast sends nothing");
    assert_eq!(fish(&mut c, &cast(BAIT)).await.status, Status::Ok as i32);
}

#[tokio::test]
async fn casts_are_refused_without_a_pond_bait_rod_or_level() {
    let (srv, players) = server_with(&["a", "no rod"], |db, rows| {
        angler(db, rows[0].player_id, 2);
        give(db, rows[1].player_id, BAIT, 1);
        give(db, rows[1].player_id, COIN, 1);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    // An empty FishingReq gets CFG_NOT_FOUND.
    let r = fish(&mut c, &pb::FishingReq::default()).await;
    assert_eq!(r.status, Status::CfgNotFound as i32);
    // Lv.2 bait needs fishing level 3 (its text).
    let r = fish(&mut c, &cast(BAIT_2)).await;
    assert_eq!(r.status, Status::LifeLvNotEnough as i32);
    // Bait not owned.
    let r = fish(&mut c, &cast(5_021_003)).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32);
    let (mut other, _) = login(srv.gate, &players[1].0, &players[1].1).await;
    let r = fish(&mut other, &cast(BAIT)).await;
    assert_eq!(r.status, Status::ItemNotEnough as i32, "no rod");
}

/// What `casts` were told, as the goals count it: one goal's kind and parameter -> how often.
fn counted(told: &[pb::FishingEventResult], kind: u32, param: Option<u32>) -> usize {
    let size = |id: u32| {
        let fish = game_data().fishing.fish.iter().find(|f| f.id == id);
        fish.expect("a FishingInfo catch").size
    };
    let caught: Vec<u32> = (told.iter().flat_map(|r| &r.fish_infos))
        .map(|f| f.id)
        .collect();
    match kind {
        26 => caught.len(),
        27 => told.iter().filter(|r| r.fish_infos.is_empty()).count(),
        28 => caught.iter().filter(|&&id| Some(id) == param).count(),
        // The goal of the large fish names no size.
        31 => (caught.iter())
            .filter(|&&id| size(id) == param.unwrap_or(3))
            .count(),
        _ => 0,
    }
}

/// On every level the goals count what was cast and caught, and pay their proficiency up to
/// their limits. Casts by day and by night count with a catch and without.
#[tokio::test]
async fn casts_do_the_levels_goals() {
    const CASTS: usize = 60;
    let levels: Vec<u32> = (1..=9).collect();
    let names: Vec<String> = levels.iter().map(|l| format!("l{l}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for (row, &level) in rows.iter().zip(&levels) {
            angler(db, row.player_id, level);
            give(db, row.player_id, BAIT, CASTS as i64);
            give(db, row.player_id, COIN, CASTS as i64 * 10);
        }
    })
    .await;
    // All at once: each cast waits for the server's next round.
    let mut playing = tokio::task::JoinSet::new();
    for ((row, token), level) in players.into_iter().zip(levels) {
        let gate = srv.gate;
        playing.spawn(async move {
            let (mut c, _) = login(gate, &row, &token).await;
            let (mut told, mut by_day, mut unsure) = (vec![], 0, 0);
            for _ in 0..CASTS {
                let before = is_day(tod_time());
                told.extend(casts(&mut c, 1).await);
                let after = is_day(tod_time());
                by_day += usize::from(before && after);
                unsure += usize::from(before != after);
            }
            c.send(&pb::GetLifeInfoReq {
                life_type: LifeType::Fishing as i32,
            })
            .await;
            let info: pb::GetLifeInfoRsp = reply_named(&mut c, "GetLifeInfoRsp").await.msg();
            (level, told, by_day, unsure, info)
        });
    }
    let life = &game_data().life;
    while let Some(done) = playing.join_next().await {
        let (level, told, by_day, unsure, info) = done.unwrap();
        let counts = info.life_achieve.unwrap().life_achieve;
        let count = |id: u32| {
            let found = counts.iter().find(|a| a.achieve_id == id);
            found.map_or(0, |a| a.count as usize)
        };
        let goals = &life
            .skill(LifeType::Fishing)
            .unwrap()
            .level(level)
            .unwrap()
            .quests;
        assert!(!goals.is_empty(), "level {level}");
        let mut pay = 0;
        for goal in goals {
            let is = &life.conditions[&goal.condition];
            let got = count(goal.condition);
            match (is.kind, is.param) {
                (30, Some(1)) => assert!((by_day..=by_day + unsure).contains(&got), "by day"),
                (30, Some(2)) => {
                    let by_night = CASTS - by_day;
                    assert!((by_night - unsure..=by_night).contains(&got), "by night");
                }
                (kind, param) => {
                    let want = counted(&told, kind, param);
                    assert_eq!(got, want, "level {level}: goal {}", goal.condition);
                }
            }
            pay += (got / is.count as usize).min(goal.limit as usize) * goal.proficiency as usize;
        }
        let proficiency = info.life_base_info.unwrap().proficiency_value as usize;
        assert_eq!(proficiency, pay, "level {level}");
    }
}
