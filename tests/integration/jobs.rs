//! Part-time jobs (delegation quests, 401xxx).
//!
//! Each job names an item made, caught or gathered, and moves when the player makes, catches or
//! gathers that item (job 401401 [fish 5022001] moves on that fish's catch only). Every job of
//! the kinds tested is put in progress at once. After each action exactly the jobs naming its
//! item (and, for gathering, its tool) move, by what was made or gained, up to their count, and
//! no other job moves.

use std::collections::HashMap;

use bugfield::proto::pb::LifeType;
use bugfield::proto::{Message, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    CHAR, Client, Frame, GATHER_TOOL_INSTANCE, game_data, give, give_weapon, login, server_with,
};

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const COIN: u32 = 11;

/// Condition kinds (EAchieveCondition) of the jobs.
const COOK: u32 = 20;
const FISH: u32 = 28;
const SEW: u32 = 57;
const GLOVES: u32 = 67;
const NET: u32 = 70;
const PICK: u32 = 72;

#[derive(Clone, Copy, Debug)]
struct Job {
    quest: u32,
    condition: u32,
    item: u32,
    count: u32,
}

/// The jobs (delegation quests) whose one condition is of `kind`.
fn jobs(kind: u32) -> Vec<Job> {
    let q = &game_data().quests;
    let mut out = Vec::new();
    for quest in 401_001..401_700 {
        let Some(cfg) = q.quest(quest) else { continue };
        let Some(&condition) = cfg.conditions.first() else {
            continue;
        };
        let c = &q.conditions[&condition];
        if c.kind == kind {
            out.push(Job {
                quest,
                condition,
                item: c.params[0],
                count: c.count,
            });
        }
    }
    assert!(!out.is_empty(), "no jobs of kind {kind}");
    out
}

fn take_jobs(db: &Db, pid: u32, jobs: &[Job]) {
    for j in jobs {
        let q = pb::Quest {
            quest_id: j.quest,
            conditions: vec![pb::Condition {
                condition_id: j.condition,
                status: IN_PROGRESS,
                ..Default::default()
            }],
            status: IN_PROGRESS,
            bonus_times: 1,
            ..Default::default()
        };
        db.put_record(pid, System::Quests, 0, j.quest.into(), &q.encode_to_vec())
            .unwrap();
    }
}

fn level(db: &Db, pid: u32, t: LifeType, level: u32) {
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

/// The quests that moved since the last call, as (quest, progress, status): a request is
/// answered after everything queued before it, so the QuestNotices among the frames up to its
/// reply are all of them.
async fn moved(c: &mut Client) -> Vec<(u32, u32, i32)> {
    c.send(&pb::PlayerVitalityReq {}).await;
    let mut v: Vec<_> = until(c, "PlayerVitalityRsp")
        .await
        .iter()
        .filter(|f| f.name == "QuestNotice")
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .filter(|q| q.quest_id != 0) // Not the life skills' level quests, which life.rs tests
        .map(|q| (q.quest_id, q.conditions[0].progress, q.status))
        .collect();
    v.sort();
    v
}

/// What each job has counted so far.
#[derive(Default)]
struct Ledger(HashMap<u32, u32>);

impl Ledger {
    /// Counts `n` more of `item`: the jobs naming it that are not done move, up to their count.
    /// Returns what the server should report as moved.
    fn add(&mut self, jobs: &[Job], item: u32, n: u32) -> Vec<(u32, u32, i32)> {
        let mut v = Vec::new();
        for j in jobs.iter().filter(|j| j.item == item) {
            let had = self.0.entry(j.quest).or_default();
            if *had >= j.count || n == 0 {
                continue;
            }
            *had = (*had + n).min(j.count);
            let status = if *had == j.count {
                COMPLETED
            } else {
                IN_PROGRESS
            };
            v.push((j.quest, *had, status));
        }
        v.sort();
        v
    }
}

/// Make `item` with `t` until every job naming it is done and one more was made: each success
/// moves them by one up to their count, a failure or a success past the count moves nothing,
/// and no job naming another item moves.
async fn craft_until_done(c: &mut Client, t: LifeType, item: u32, all: &[Job], tries: u32) {
    let most = (all.iter().filter(|j| j.item == item))
        .map(|j| j.count)
        .max()
        .expect("a job names the item");
    let mut ledger = Ledger::default();
    let (mut made, mut failed) = (0, 0);
    for _ in 0..tries {
        let result = match t {
            LifeType::Cooking => {
                c.send(&pb::CookingFoodReq {
                    food_id: item,
                    ..Default::default()
                })
                .await;
                let r: pb::CookingFoodRsp = until(c, "CookingFoodRsp").await.pop().unwrap().msg();
                assert_eq!(r.status, Status::Ok as i32);
                r.life_common_result
            }
            LifeType::Sewing => {
                c.send(&pb::SewingReq { sewing_id: item }).await;
                let r: pb::SewingRsp = until(c, "SewingRsp").await.pop().unwrap().msg();
                assert_eq!(r.status, Status::Ok as i32);
                r.life_common_result
            }
            _ => unreachable!("{t:?}"),
        };
        let ok = result.unwrap().is_success;
        let want = ledger.add(all, item, u32::from(ok));
        assert_eq!(moved(c).await, want, "success {ok} after {made} made");
        made += u32::from(ok);
        failed += u32::from(!ok);
        if made > most {
            return;
        }
    }
    panic!(
        "{tries} tries: {made} made, {failed} failed; wanted {}",
        most + 1
    );
}

#[tokio::test]
async fn a_cooking_job_counts_its_dish_to_completion_and_no_further() {
    // 401601: cook 5012001 (a processed ingredient) three times.
    let cook = jobs(COOK);
    let given = cook.clone();
    let r = &game_data().life.skill(LifeType::Cooking).unwrap().recipes[&5_012_001];
    let (srv, players) = server_with(&["a"], move |db, rows| {
        let pid = rows[0].player_id;
        level(db, pid, LifeType::Cooking, 30);
        take_jobs(db, pid, &given);
        give(db, pid, COIN, 10_000);
        for &(item, n) in r.cost.iter().chain(r.ingredients.iter()) {
            give(db, pid, item, n * 60);
        }
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    craft_until_done(&mut c, LifeType::Cooking, 5_012_001, &cook, 60).await;
}

#[tokio::test]
async fn a_sewing_job_counts_its_piece_to_completion_and_no_further() {
    // 401501: sew 5032001 six times (Spin.json: level 1, 1 energy, 5031001 x3, chance 0.9).
    let sew = jobs(SEW);
    let given = sew.clone();
    let (srv, players) = server_with(&["a"], move |db, rows| {
        let pid = rows[0].player_id;
        level(db, pid, LifeType::Sewing, 1);
        take_jobs(db, pid, &given);
        give(db, pid, COIN, 100);
        give(db, pid, 5_031_001, 3 * 40);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    craft_until_done(&mut c, LifeType::Sewing, 5_032_001, &sew, 40).await;
}

#[tokio::test]
async fn a_fishing_job_counts_its_fish_only() {
    let fishing = jobs(FISH);
    let given = fishing.clone();
    let (srv, players) = server_with(&["a"], move |db, rows| {
        let pid = rows[0].player_id;
        level(db, pid, LifeType::Fishing, 10);
        take_jobs(db, pid, &given);
        give(db, pid, 5_021_001, 100);
        give(db, pid, COIN, 100);
        give_weapon(db, pid, 1_006_001, 22, 1000);
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    let mut ledger = Ledger::default();
    let (mut named, mut unnamed, mut empty) = (0, 0, 0);
    for _ in 0..80 {
        c.send(&pb::FishingReq {
            is_cancel: false,
            fishing_box_id: 5_021_001,
            fishing_rod_id: 1_006_001,
            fishing_pond_id: 1_001,
        })
        .await;
        let r: pb::FishingRsp = until(&mut c, "FishingRsp").await.pop().unwrap().msg();
        assert_eq!(r.status, Status::Ok as i32);
        let fish: Vec<u32> = (r.fishing_event_result.unwrap().fish_infos.iter())
            .map(|f| f.id)
            .collect();
        // The result comes by the server's own notice; then whatever moved.
        while c.recv_one().await.name != "FishingResultNotice" {}
        let mut each: HashMap<u32, u32> = HashMap::new();
        for &f in &fish {
            *each.entry(f).or_default() += 1;
        }
        let mut want = Vec::new();
        for (&f, &n) in &each {
            want.extend(ledger.add(&fishing, f, n));
        }
        want.sort();
        match (fish.is_empty(), want.is_empty()) {
            (true, _) => empty += 1,
            (false, true) => unnamed += 1,
            (false, false) => named += 1,
        }
        assert_eq!(moved(&mut c).await, want, "caught {fish:?}");
        if named >= 2 && unnamed >= 1 {
            return;
        }
    }
    panic!("80 casts: {named} named catches, {unnamed} unnamed, {empty} empty");
}

async fn gather(c: &mut Client, index: u32, reward: i32, is_lucky: bool) -> (u32, u32) {
    c.send(&pb::GatherReq {
        gather_item: Some(pb::GatherItem {
            index,
            reward,
            is_lucky,
        }),
    })
    .await;
    let r: pb::GatherRsp = until(c, "GatherRsp").await.pop().unwrap().msg();
    assert_eq!(r.status, Status::Ok as i32);
    let m = r.items[0].main_item.as_ref().unwrap();
    let n = match &m.item {
        Some(pb::item_info::Item::BaseItem(b)) => b.num as u32,
        _ => 1,
    };
    (m.item_id, n)
}

#[tokio::test]
async fn a_gathering_job_counts_what_its_own_tool_gained() {
    // Gloves (67), insect net (70) and pick (72) jobs all in progress.
    let gloves = jobs(GLOVES);
    let mut all = gloves.clone();
    all.extend(jobs(NET));
    all.extend(jobs(PICK));
    let given = all.clone();
    let (srv, players) = server_with(&["a"], move |db, rows| {
        take_jobs(db, rows[0].player_id, &given)
    })
    .await;
    let (mut c, _) = login(srv.gate, &players[0].0, &players[0].1).await;
    c.send(&pb::CharacterGatherWeaponUpdateReq {
        character_id: CHAR,
        weapon_id: GATHER_TOOL_INSTANCE,
    })
    .await;
    let r: pb::CharacterGatherWeaponUpdateRsp = until(&mut c, "CharacterGatherWeaponUpdateRsp")
        .await
        .pop()
        .unwrap()
        .msg();
    assert_eq!(r.status, Status::Ok as i32);
    let mut ledger = Ledger::default();

    // {Index 881586995, Reward 100100021} in the plaza -> flower 20100021 x1, type 0
    // (gloves); its lucky entry (Gather.json) gives x3, counted as 3.
    assert!(
        gloves.iter().any(|j| j.item == 20_100_021),
        "a gloves job names flower 20100021"
    );
    for (index, lucky, n) in [(881_586_995, false, 1), (881_586_996, true, 3)] {
        let (item, got) = gather(&mut c, index, 100_100_021, lucky).await;
        assert_eq!((item, got), (20_100_021, n));
        assert_eq!(
            moved(&mut c).await,
            ledger.add(&all, item, got),
            "lucky {lucky}"
        );
    }

    // {Index 711783484, Reward 300000101} -> stone 20300001/2, type 2 (hammer): no job
    // of these tools names it, so nothing moves.
    let (stone, _) = gather(&mut c, 711_783_484, 300_000_101, false).await;
    assert!(all.iter().all(|j| j.item != stone));
    assert_eq!(moved(&mut c).await, [], "a hammer gather");
}
