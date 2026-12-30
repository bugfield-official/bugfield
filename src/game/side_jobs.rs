//! Side Jobs ("Part-Time Job" in the quest menu; gamedata::side_jobs): small quests, five open at
//! a time, once their feature is unlocked (EUnlockFunctionType DailyQuest, a story quest's
//! reward).
//!
//!   new day   at the day's first login before main data, or at the first request of a player
//!             online across the day's start: yesterday's end as Finish, without the reward of
//!             one done but not claimed, and five others are drawn, all different.
//!   claim     ClaimQuestRewardReq{questType DailyQuest}: the job's reward, as many times over
//!             as its bonus says (Quest.bonusTimes). One other job takes its place at once, in
//!             the QuestNotice after the items; there is no end to them.
//!
//! Of the five, one pays 20 times over, two 10 times and two 5 times. A claim takes one from the
//! bonus's week, which starts on Monday, and one from its day: a day has at most 1 x20, 2 x10 and
//! 5 x5 claims, a week 3, 5 and 10. No more jobs of a bonus are open than it has left of both:
//! the next lower one fills the place, and once all are used up a job pays its reward once.
//! TODO: Confirm that last rule: what a job pays without a bonus.
//!
//! QuestNotice.dailyQuestDayBonusInfo and main data's dailyQuestBonusDayLeft / WeekLeft all carry
//! what is left of the week, as the official server sent them.
//! Counters: the game day the jobs were drawn for, and each bonus's claims this week and today.

use super::periods::{Period, PeriodCount};
use super::{Ctx, quests};
use crate::gamedata::side_jobs::Bonus;
use crate::proto::pb;

/// Counter: the start of the game day the jobs were drawn for.
const DAY: &str = "side_jobs_day";
/// Claims of each bonus this week, the highest first.
const USED: [PeriodCount; 3] = [
    PeriodCount {
        count: "side_job_bonus_1",
        since: "side_job_bonus_1_week",
        every: Period::Week,
    },
    PeriodCount {
        count: "side_job_bonus_2",
        since: "side_job_bonus_2_week",
        every: Period::Week,
    },
    PeriodCount {
        count: "side_job_bonus_3",
        since: "side_job_bonus_3_week",
        every: Period::Week,
    },
];

/// Claims of each bonus this game day, the highest first.
const USED_TODAY: [PeriodCount; 3] = [
    PeriodCount {
        count: "side_job_bonus_1_today",
        since: "side_job_bonus_1_day",
        every: Period::Day,
    },
    PeriodCount {
        count: "side_job_bonus_2_today",
        since: "side_job_bonus_2_day",
        every: Period::Day,
    },
    PeriodCount {
        count: "side_job_bonus_3_today",
        since: "side_job_bonus_3_day",
        every: Period::Day,
    },
];

const FINISH: i32 = pb::QuestStatus::Finish as i32;

pub fn unlocked(ctx: &Ctx) -> bool {
    (ctx.data().items)
        .unlock_item(pb::EUnlockFunctionType::DailyQuest)
        .is_some_and(|item| ctx.player.count(item) > 0)
}

/// What is left of each bonus this week.
fn left_of_each(ctx: &Ctx) -> [u32; 3] {
    let bonuses = &ctx.data().side_jobs.bonuses;
    std::array::from_fn(|i| {
        let used = u32::try_from(USED[i].get(ctx)).unwrap_or(u32::MAX);
        bonuses[i].weekly.saturating_sub(used)
    })
}

/// What each bonus may still give: what is left of it today, at most what is left this week.
fn left_today(ctx: &Ctx) -> [u32; 3] {
    let bonuses = &ctx.data().side_jobs.bonuses;
    let week = left_of_each(ctx);
    std::array::from_fn(|i| {
        let used = u32::try_from(USED_TODAY[i].get(ctx)).unwrap_or(u32::MAX);
        bonuses[i].daily.saturating_sub(used).min(week[i])
    })
}

pub fn bonus_left(ctx: &Ctx) -> pb::DailyQuestBonus {
    let [bonus1_left, bonus2_left, bonus3_left] = left_of_each(ctx);
    pb::DailyQuestBonus {
        bonus1_left,
        bonus2_left,
        bonus3_left,
    }
}

/// The bonus of a new job beside those `open` (each one's bonusTimes), given what each bonus may
/// still give (`left_today`): the highest with more left than jobs open, else none (1).
pub fn next_bonus(bonuses: &[Bonus; 3], left: [u32; 3], open: &[u32]) -> u32 {
    (bonuses.iter().zip(left))
        .find(|(bonus, left)| {
            let taken = open.iter().filter(|&&times| times == bonus.times).count() as u32;
            taken < *left
        })
        .map_or(1, |(bonus, _)| bonus.times)
}

/// The jobs not finished yet, done ones too.
fn open(ctx: &Ctx) -> Vec<pb::Quest> {
    (ctx.data().side_jobs.quests.iter())
        .filter_map(|&id| quests::quest(ctx.player, id))
        .filter(|q| q.status != FINISH)
        .collect()
}

/// Fills the places free with jobs at random, all different and none of `not`.
fn fill(ctx: &mut Ctx, not: &[u32]) {
    loop {
        let open = open(ctx);
        let jobs = &ctx.data().side_jobs;
        if open.len() >= jobs.open {
            return;
        }
        let free: Vec<u32> = (jobs.quests.iter().copied())
            .filter(|id| !not.contains(id) && open.iter().all(|q| q.quest_id != *id))
            .filter(|&id| quests::doable(ctx.data(), id) && quests::in_reach(ctx, id))
            .collect();
        if free.is_empty() {
            return;
        }
        let times: Vec<u32> = open.iter().map(|q| q.bonus_times).collect();
        let bonus = next_bonus(&jobs.bonuses, left_today(ctx), &times);
        let id = free[rand::random_range(0..free.len())];
        quests::start_paying(ctx, id, bonus);
    }
}

/// The day's jobs, unless drawn today or not unlocked yet.
pub fn new_day(ctx: &mut Ctx) {
    let today = Period::Day.start(ctx);
    if ctx.player.counter(DAY) == today || !unlocked(ctx) {
        return;
    }
    let yesterdays: Vec<u32> = open(ctx).iter().map(|q| q.quest_id).collect();
    for &id in &yesterdays {
        quests::retire(ctx, id);
    }
    fill(ctx, &[]);
    ctx.player.set_counter(DAY, today, &mut ctx.uow);
}

/// A job claimed: its bonus is used, and another job takes its place.
pub fn claimed(ctx: &mut Ctx, job: &pb::Quest) {
    let of = (ctx.data().side_jobs.bonuses.iter()).position(|b| b.times == job.bonus_times);
    if let Some(i) = of {
        USED[i].add(ctx, 1);
        USED_TODAY[i].add(ctx, 1);
    }
    fill(ctx, &[job.quest_id]);
}
