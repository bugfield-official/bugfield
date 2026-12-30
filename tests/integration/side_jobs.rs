//! Side Jobs (game::side_jobs): five a day with their bonuses, a claim paid as many times over as
//! its bonus says and replaced at once, and the bonuses' day and week.

use std::collections::BTreeSet;

use bugfield::game::periods::Period;
use bugfield::game::quests::doable;
use bugfield::game::side_jobs::next_bonus;
use bugfield::gamedata::side_jobs::Bonus;
use bugfield::proto::{Message, MsgId, Status, pb};
use bugfield::store::{Db, System};

use crate::common::{
    Client, Frame, daily_tasks, game_data, game_day_start, give, login_main, next_named,
    reply_named, server_with, settings,
};

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

/// "Unlock Side Job".
const UNLOCK: u32 = 100_000_030;
/// What every job pays (150 of it for the jobs below, once over).
const PAY: u32 = 109;

// Jobs by what they ask.
const SPEND_GOLD: u32 = 500_102;
const STAMINA: u32 = 500_103;
const EMOTE: u32 = 500_107;
const FLOWERS: u32 = 500_108;
/// "Open 3 chests in the Garden Realm - Daytime" (scene 1).
const CHESTS_GARDEN: u32 = 500_123;
/// The daily wishing task "Complete 1 Part-time".
const WISH_PART_TIME: u32 = 521_008;

const FULL: [u32; 3] = [3, 5, 10];
/// What a bonus may give on a fresh day: its daily claims.
const DAY_FULL: [u32; 3] = [1, 2, 5];

fn is_job(id: u32) -> bool {
    game_data().side_jobs.quests.contains(&id)
}

/// A job as the player has it, with as many of its parts done as asked.
fn job(id: u32, bonus_times: u32, status: i32) -> pb::Quest {
    let cfg = game_data().quests.quest(id).unwrap();
    pb::Quest {
        quest_id: id,
        conditions: (cfg.conditions.iter())
            .map(|&condition_id| pb::Condition {
                condition_id,
                progress: 0,
                status,
            })
            .collect(),
        status,
        bonus_times,
        ..Default::default()
    }
}

/// The player has Side Jobs, with these open, drawn for the game day that began at `day`.
fn has_jobs(db: &Db, player_id: u32, day: i64, jobs: &[pb::Quest]) {
    give(db, player_id, UNLOCK, 1);
    db.put_counter(player_id, "side_jobs_day", day).unwrap();
    for q in jobs {
        let data = q.encode_to_vec();
        db.put_record(player_id, System::Quests, 0, q.quest_id.into(), &data)
            .unwrap();
    }
}

/// The player claimed this many jobs of each bonus in the week that began at `week`.
fn used(db: &Db, player_id: u32, week: i64, claims: [i64; 3]) {
    for (i, n) in (1..).zip(claims) {
        db.put_counter(player_id, &format!("side_job_bonus_{i}"), n)
            .unwrap();
        db.put_counter(player_id, &format!("side_job_bonus_{i}_week"), week)
            .unwrap();
    }
}

/// The player claimed this many jobs of each bonus in the game day that began at `day`.
fn used_today(db: &Db, player_id: u32, day: i64, claims: [i64; 3]) {
    for (i, n) in (1..).zip(claims) {
        db.put_counter(player_id, &format!("side_job_bonus_{i}_today"), n)
            .unwrap();
        db.put_counter(player_id, &format!("side_job_bonus_{i}_day"), day)
            .unwrap();
    }
}

fn this_week() -> i64 {
    Period::Week.start_at(bugfield::log::unix_now(), settings().time_zone.into())
}

fn left(b: pb::DailyQuestBonus) -> [u32; 3] {
    [b.bonus1_left, b.bonus2_left, b.bonus3_left]
}

/// The jobs main data lists as in progress, and what it says is left of the bonuses.
fn shown(main: &pb::PlayerMainDataRsp) -> (Vec<pb::Quest>, [u32; 3]) {
    let detail = main.quest_detail.clone().unwrap();
    assert_eq!(
        detail.daily_quest_bonus_day_left,
        detail.daily_quest_bonus_week_left
    );
    let open = (detail.quests.into_iter())
        .filter(|q| is_job(q.quest_id) && q.status == IN_PROGRESS)
        .collect();
    (open, left(detail.daily_quest_bonus_week_left.unwrap()))
}

fn bonuses(jobs: &[pb::Quest]) -> Vec<u32> {
    let mut times: Vec<u32> = jobs.iter().map(|q| q.bonus_times).collect();
    times.sort_unstable();
    times
}

async fn ask<Q: MsgId, R: MsgId>(c: &mut Client, req: &Q) -> (R, Vec<Frame>) {
    c.send(req).await;
    let reply = reply_named(c, R::NAME).await.msg();
    // Everything queued after the reply comes before the next one.
    c.send(&pb::PlayerVitalityReq {}).await;
    let mut after = Vec::new();
    loop {
        let f = c.recv_one().await;
        if f.name == "PlayerVitalityRsp" {
            return (reply, after);
        }
        after.push(f);
    }
}

async fn claim(c: &mut Client, id: u32) -> (pb::ClaimQuestRewardRsp, Vec<Frame>) {
    let req = pb::ClaimQuestRewardReq {
        quest_id: id,
        quest_type: pb::EQuestType::DailyQuest as i32,
    };
    ask(c, &req).await
}

/// The one job a claim's QuestNotice starts, and what it says is left of the bonuses.
fn replacement(after: &[Frame]) -> (pb::Quest, [u32; 3]) {
    let notices: Vec<pb::QuestNotice> = (after.iter())
        .filter(|f| f.name == "QuestNotice")
        .map(Frame::msg)
        .collect();
    let jobs: Vec<pb::Quest> = (notices.iter().flat_map(|n| n.quests.clone()))
        .filter(|q| is_job(q.quest_id))
        .collect();
    let [job] = &jobs[..] else {
        panic!("one job starts: {jobs:?}");
    };
    let info = notices[0].daily_quest_day_bonus_info.unwrap();
    (job.clone(), left(info))
}

fn paid(r: &pb::ClaimQuestRewardRsp) -> Vec<(u32, i64)> {
    (r.items.iter())
        .filter_map(|d| d.main_item.as_ref())
        .map(|m| match &m.item {
            Some(pb::item_info::Item::BaseItem(b)) => (b.item_id, b.num),
            _ => (m.item_id, 1),
        })
        .collect()
}

#[test]
fn the_tables_jobs_and_bonuses() {
    let jobs = &game_data().side_jobs;
    assert_eq!((jobs.quests.len(), jobs.open), (22, 5));
    let bonus = |times, weekly, daily| Bonus {
        times,
        weekly,
        daily,
    };
    assert_eq!(
        jobs.bonuses,
        [bonus(20, 3, 1), bonus(10, 5, 2), bonus(5, 10, 5)]
    );
    for &id in &jobs.quests {
        assert!(doable(game_data(), id), "{id} can be done");
        let cfg = game_data().quests.quest(id).unwrap();
        assert!(!cfg.immediate && cfg.reward.is_some(), "{id} is claimed");
    }
}

/// The highest bonus that may still give more than it has open (`left`: what is left today, at
/// most what is left of the week).
#[test]
fn a_new_jobs_bonus() {
    let bonuses = game_data().side_jobs.bonuses;
    let cases: [(&str, [u32; 3], &[u32], u32); 13] = [
        ("the first", DAY_FULL, &[], 20),
        ("one x20 a day", DAY_FULL, &[20], 10),
        ("two x10", DAY_FULL, &[20, 10], 10),
        ("then x5", DAY_FULL, &[20, 10, 10], 5),
        ("and x5", DAY_FULL, &[20, 10, 10, 5], 5),
        ("a x20 not taken today", DAY_FULL, &[10, 10, 5, 5], 20),
        ("a x10 not taken today", DAY_FULL, &[5, 20, 5, 10], 10),
        ("the day's x20 claimed", [0, 2, 5], &[10, 10, 5, 5], 5),
        (
            "one of the day's x10 claimed",
            [1, 1, 5],
            &[20, 10, 5, 5],
            5,
        ),
        ("no x20 left this week", [0, 2, 5], &[], 10),
        ("one x10 left, and it is open", [1, 1, 5], &[20, 10], 5),
        ("the last x5 is open", [0, 0, 1], &[5], 1),
        ("none left", [0, 0, 0], &[], 1),
    ];
    for (what, left, open, want) in cases {
        assert_eq!(next_bonus(&bonuses, left, open), want, "{what}");
    }
}

#[tokio::test]
async fn five_a_day_with_their_bonuses() {
    // 12 players who have not been to the Garden (scene 1): no job asks for its chests.
    let names: Vec<String> = (0..12).map(|i| format!("p{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (srv, players) = server_with(&names, |db, rows| {
        for r in rows {
            give(db, r.player_id, UNLOCK, 1);
        }
    })
    .await;
    let mut draws = BTreeSet::new();
    for (row, token) in &players {
        let (mut c, main, _) = login_main(srv.gate, row, token).await;
        let (jobs, left) = shown(&main);
        let ids: BTreeSet<u32> = jobs.iter().map(|q| q.quest_id).collect();
        assert_eq!(ids.len(), 5, "five different: {ids:?}");
        assert!(!ids.contains(&CHESTS_GARDEN));
        assert_eq!(bonuses(&jobs), [5, 5, 10, 10, 20]);
        assert_eq!(left, FULL);
        // The login's QuestNotice starts the same.
        let notice: pb::QuestNotice = next_named(&mut c, "QuestNotice").await.msg();
        let told: BTreeSet<u32> = (notice.quests.iter())
            .filter(|q| is_job(q.quest_id) && q.status == IN_PROGRESS)
            .map(|q| q.quest_id)
            .collect();
        assert_eq!(told, ids);
        // Drawn once a day: the next login keeps them.
        drop(c);
        let (_c, main, _) = login_main(srv.gate, row, token).await;
        assert_eq!(shown(&main).0, jobs);
        draws.insert(ids);
    }
    assert!(draws.len() > 1, "at random");
}

#[tokio::test]
async fn no_jobs_before_their_story() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        db.put_counter(rows[0].player_id, "wish_tasks_day", 0)
            .unwrap();
    })
    .await;
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    assert_eq!(shown(&main), (vec![], FULL));
    let wishes = main.daily_task.unwrap().tasks;
    assert!(
        !wishes.values().any(|q| *q == WISH_PART_TIME),
        "nor the wish for one"
    );
}

/// Each bonus pays the job's 150 that many times over and uses one of its week and of its day;
/// the job that takes the place is a different one, with the highest bonus the day still has.
#[tokio::test]
async fn a_claim_pays_by_its_bonus_and_starts_another_job() {
    for (bonus, pay, left_after, next, drawn) in [
        (20, 3000, [2, 5, 10], 5, [5, 5, 5, 10, 10]),
        (10, 1500, [3, 4, 10], 5, [5, 5, 5, 10, 20]),
        (5, 750, [3, 5, 9], 5, [5, 5, 10, 10, 20]),
    ] {
        let rest: Vec<u32> = match bonus {
            20 => vec![10, 10, 5, 5],
            10 => vec![20, 10, 5, 5],
            _ => vec![20, 10, 10, 5],
        };
        let (srv, players) = server_with(&["a"], move |db, rows| {
            let mut jobs = vec![job(EMOTE, bonus, COMPLETED)];
            let others = [SPEND_GOLD, STAMINA, FLOWERS, 500_109];
            jobs.extend((others.into_iter().zip(rest)).map(|(id, b)| job(id, b, IN_PROGRESS)));
            has_jobs(db, rows[0].player_id, game_day_start(), &jobs);
        })
        .await;
        let (row, token) = &players[0];
        let (mut c, _, _) = login_main(srv.gate, row, token).await;
        let (r, after) = claim(&mut c, EMOTE).await;
        assert_eq!(r.status, Status::Ok as i32);
        assert_eq!(paid(&r), [(PAY, pay)], "x{bonus}");
        let q = r.quest.unwrap();
        assert_eq!((q.status, q.complete_count), (FINISH, 1));
        let (new, left) = replacement(&after);
        assert_eq!(
            (new.status, new.bonus_times),
            (IN_PROGRESS, next),
            "after x{bonus}"
        );
        assert!(
            ![EMOTE, SPEND_GOLD, STAMINA, FLOWERS, 500_109].contains(&new.quest_id),
            "{}",
            new.quest_id
        );
        assert_eq!(left, left_after);
        let (r, after) = claim(&mut c, EMOTE).await;
        assert_eq!(r.status, Status::QuestNotFinish as i32, "once");
        assert_eq!(after.len(), 0, "and no other job");
        drop(c);
        let (_c, main, _) = login_main(srv.gate, row, token).await;
        let (jobs, left) = shown(&main);
        assert_eq!((jobs.len(), left), (5, left_after));
        assert_eq!(bonuses(&jobs), drawn);
    }
}

/// The day's claims of a bonus: today's draw has no more of it; yesterday's do not count.
#[tokio::test]
async fn the_bonuses_day() {
    let yesterday = game_day_start() - 86_400;
    let (srv, players) = server_with(&["today", "yesterday", "week"], move |db, rows| {
        for (r, day) in rows
            .iter()
            .zip([game_day_start(), yesterday, game_day_start()])
        {
            give(db, r.player_id, UNLOCK, 1);
            used_today(db, r.player_id, day, [1, 1, 0]);
        }
        used(db, rows[2].player_id, this_week(), [3, 4, 0]);
    })
    .await;
    let cases = [
        ("the day's x20 and one x10 claimed", [5, 5, 5, 5, 10]),
        ("yesterday's claims", [5, 5, 10, 10, 20]),
        ("the week's x20 used up, one x10 left", [5, 5, 5, 5, 10]),
    ];
    for ((row, token), (what, want)) in players.iter().zip(cases) {
        let (_c, main, _) = login_main(srv.gate, row, token).await;
        assert_eq!(bonuses(&shown(&main).0), want, "{what}");
    }
}

/// A claim after the day's x20: the job taking its place has none, the next game day it is back.
#[tokio::test]
async fn the_days_x20_once_a_day() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let others = [SPEND_GOLD, STAMINA, FLOWERS, 500_109];
        let mut jobs = vec![job(EMOTE, 20, COMPLETED)];
        jobs.extend(
            others
                .into_iter()
                .zip([10, 10, 5, 5])
                .map(|(id, b)| job(id, b, IN_PROGRESS)),
        );
        has_jobs(db, rows[0].player_id, game_day_start(), &jobs);
    })
    .await;
    let (row, token) = &players[0];
    let (mut c, _, _) = login_main(srv.gate, row, token).await;
    let (r, after) = claim(&mut c, EMOTE).await;
    assert_eq!(paid(&r), [(PAY, 3000)]);
    assert_eq!(replacement(&after).0.bonus_times, 5, "no second x20 today");
    drop(c);
    drop(srv);

    // The next game day, with that claim yesterday: one x20 again, two left of the week.
    let (srv, players) = server_with(&["a"], |db, rows| {
        let yesterday = game_day_start() - 86_400;
        give(db, rows[0].player_id, UNLOCK, 1);
        db.put_counter(rows[0].player_id, "side_jobs_day", yesterday)
            .unwrap();
        used(db, rows[0].player_id, this_week(), [1, 0, 0]);
        used_today(db, rows[0].player_id, yesterday, [1, 0, 0]);
    })
    .await;
    let (_c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let (jobs, left) = shown(&main);
    assert_eq!((bonuses(&jobs), left), (vec![5, 5, 10, 10, 20], [2, 5, 10]));
}

/// With every bonus used this week a job pays once, and those drawn have none.
#[tokio::test]
async fn jobs_go_on_without_a_bonus() {
    let (srv, players) = server_with(&["claims", "draws"], |db, rows| {
        for r in rows {
            used(db, r.player_id, this_week(), [3, 5, 10]);
        }
        let jobs = [job(EMOTE, 1, COMPLETED)];
        has_jobs(db, rows[0].player_id, game_day_start(), &jobs);
        give(db, rows[1].player_id, UNLOCK, 1);
    })
    .await;
    let (mut c, _, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let (r, _) = claim(&mut c, EMOTE).await;
    assert_eq!(paid(&r), [(PAY, 150)]);
    let (_c, main, _) = login_main(srv.gate, &players[1].0, &players[1].1).await;
    let (jobs, left) = shown(&main);
    assert_eq!((bonuses(&jobs), left), (vec![1; 5], [0; 3]));
}

/// No more jobs of a bonus are open than it has left; on Monday all are back.
#[tokio::test]
async fn the_bonuses_week() {
    let (srv, players) = server_with(&["this", "last"], |db, rows| {
        for (r, week) in rows.iter().zip([this_week(), this_week() - 7 * 86_400]) {
            give(db, r.player_id, UNLOCK, 1);
            used(db, r.player_id, week, [2, 4, 3]);
        }
    })
    .await;
    for (i, (want, left_want)) in [([5, 5, 5, 10, 20], [1, 1, 7]), ([5, 5, 10, 10, 20], FULL)]
        .into_iter()
        .enumerate()
    {
        let (_c, main, _) = login_main(srv.gate, &players[i].0, &players[i].1).await;
        let (jobs, left) = shown(&main);
        assert_eq!((bonuses(&jobs), left), (want.to_vec(), left_want));
    }
}

/// Yesterday's jobs end, the one done but not claimed too, and five new ones start.
#[tokio::test]
async fn a_new_day_ends_yesterdays_jobs() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let jobs = [
            job(EMOTE, 20, COMPLETED),
            job(SPEND_GOLD, 10, IN_PROGRESS),
            job(STAMINA, 5, IN_PROGRESS),
        ];
        has_jobs(db, rows[0].player_id, game_day_start() - 86_400, &jobs);
    })
    .await;
    let (mut c, main, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let (jobs, left) = shown(&main);
    assert_eq!(bonuses(&jobs), [5, 5, 10, 10, 20]);
    assert_eq!(left, FULL, "an unclaimed job uses no bonus");
    let today: BTreeSet<u32> = jobs.iter().map(|q| q.quest_id).collect();
    let all = main.quest_detail.unwrap().quests;
    for id in [EMOTE, SPEND_GOLD, STAMINA] {
        let q = all.iter().find(|q| q.quest_id == id).unwrap();
        let want = if today.contains(&id) {
            IN_PROGRESS
        } else {
            FINISH
        };
        assert_eq!((q.status, q.complete_count), (want, 0), "{id}");
    }
    let (r, _) = claim(&mut c, EMOTE).await;
    assert_eq!(r.status, Status::QuestNotFinish as i32);
}

#[tokio::test]
async fn a_claim_counts_for_the_wish_for_one() {
    let (srv, players) = server_with(&["a"], |db, rows| {
        let pid = rows[0].player_id;
        has_jobs(db, pid, game_day_start(), &[job(EMOTE, 5, COMPLETED)]);
        daily_tasks(db, pid, &[WISH_PART_TIME]);
    })
    .await;
    let (mut c, _, _) = login_main(srv.gate, &players[0].0, &players[0].1).await;
    let (_, after) = claim(&mut c, EMOTE).await;
    let wish = (after.iter().filter(|f| f.name == "QuestNotice"))
        .flat_map(|f| f.msg::<pb::QuestNotice>().quests)
        .find(|q| q.quest_id == WISH_PART_TIME)
        .expect("it moves");
    assert_eq!(wish.status, COMPLETED);
}

#[tokio::test]
async fn a_job_is_drawn_and_never_asked_for() {
    let (srv, players) = server_with(&["with", "without"], |db, rows| {
        has_jobs(db, rows[0].player_id, game_day_start(), &[]);
    })
    .await;
    for (row, token) in &players {
        let (mut c, _, _) = login_main(srv.gate, row, token).await;
        let req = pb::AcceptQuestReq {
            quest_id: EMOTE,
            quest_type: pb::EQuestType::DailyQuest as i32,
        };
        let (r, after): (pb::AcceptQuestRsp, _) = ask(&mut c, &req).await;
        assert_eq!(r.status, Status::BadReq as i32);
        assert!(!after.iter().any(|f| f.name == "QuestNotice"));
    }
}
