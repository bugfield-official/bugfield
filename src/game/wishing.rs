//! The wishing tree's fragments and stones (祈愿): Wish Fragments (item 124: moons, fishing,
//! part-time...) turn into Wish Stones (125), which pay for the wishing tree's boxes.
//!
//! When the player's fragments reach the cost of the day's next conversion (DailyTask.json
//! DailyTaskReward: 60 for the day's first four, rising after), the server takes that many and
//! one stone waits to be collected: the pickup's own reply and PackNotice (124 = 60) first, then
//! DailyTaskUpdateNotice {today_converted +1, exchange_times_left +1}, then a PackNotice with the
//! fragments left (0). Several steps at once give one notice (145 fragments carried over a day
//! reset leave 25 after two steps).
//! Here the conversion runs after each request's own notices, once main data was sent.
//!
//! The day's count starts over at the game day (04:00, game::periods); the waiting stones stay.
//! After the 21st step's cost (5000) no more that day.
//!
//!   DailyTaskExchangeReq{exchange_all} -> {rewards: 125 x stones, today_converted,
//!     exchange_times_left left}.  With exchange_all every waiting stone is taken, without it
//!     one.  None waiting: DAILY_WISH_TIMES_NOT_ENOUGH ("Insufficient Fragments").
//!
//! Login: DailyTaskUpdateNotice right after main data, before the bag (seq 2, the bag 3),
//! and main data's daily_task carries the same.
//!
//! The daily wishing tasks (`tasks`: slot 1-4 -> quest, EQuestType RandomEventQuest): four a
//! game day, each slot from its pools (gamedata::wishing::SLOTS; a pool picked at random, then
//! one of its quests), all different. Only quests the server can count are drawn
//! (`drawable`), and those naming a field only for a field the player has been to. They are
//! drawn at the day's first login, before main data (main data and the login's QuestNotice have
//! the new four in progress and yesterday's as Finish), or at the first request of a player
//! online across the day's start (then with a DailyTaskUpdateNotice). They are ordinary quests:
//! progress by QuestNotice, ClaimQuestRewardReq{questType RandomEventQuest} once Completed
//! (Reward 2000600: 2 Wish Stones and 30 Starstones). Yesterday's tasks left unfinished or
//! unclaimed end as Finish, without their reward.

use std::collections::{BTreeMap, HashMap};

use super::periods::Period;
use super::{Ctx, HandlerResult, inventory, quests};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::quests::kind;
use crate::gamedata::wishing::{NEVER_DRAWN, SLOTS};
use crate::proto::{Status, pb};

/// What a waiting stone gives (125 x the stones exchanged).
pub const WISH_STONE: u32 = 125;
/// Counter: the start of the game day `CONVERTED` counts.
const DAY: &str = "wish_day";
/// Counter: conversions on that day.
const CONVERTED: &str = "wish_converted";
/// Counter: stones waiting to be collected.
const WAITING: &str = "wish_waiting";
/// Counter: the start of the game day the daily tasks were drawn for.
const TASKS_DAY: &str = "wish_tasks_day";
/// Counters: each slot's daily task (0: none).
const TASK_SLOTS: [&str; 4] = ["wish_task_1", "wish_task_2", "wish_task_3", "wish_task_4"];
/// Condition kinds whose Param names a field: "in <field>".
const IN_FIELD: &[u32] = &[kind::OPEN_BOX, kind::FINISH_ENCOUNTER, kind::SIDE_QUEST_IN];

/// Conversions today.
pub fn today_converted(ctx: &Ctx) -> u32 {
    if ctx.player.counter(DAY) == Period::Day.start(ctx) {
        ctx.player.counter(CONVERTED) as u32
    } else {
        0
    }
}

/// Stones waiting to be collected.
pub fn waiting(ctx: &Ctx) -> u32 {
    ctx.player.counter(WAITING) as u32
}

/// The daily tasks drawn last: slot -> quest.
pub fn tasks(ctx: &Ctx) -> HashMap<u32, u32> {
    (1..)
        .zip(TASK_SLOTS)
        .map(|(slot, c)| (slot, ctx.player.counter(c) as u32))
        .filter(|(_, q)| *q != 0)
        .collect()
}

/// Draw the day's tasks unless done today (see the module's doc): true if drawn.
pub fn new_day(ctx: &mut Ctx) -> bool {
    let today = Period::Day.start(ctx);
    if ctx.player.counter(TASKS_DAY) == today {
        return false;
    }
    for q in tasks(ctx).into_values() {
        quests::retire(ctx, q);
    }
    let drawn = draw(ctx);
    for (c, q) in TASK_SLOTS.into_iter().zip(drawn) {
        if q != 0 {
            quests::start(ctx, q);
        }
        ctx.player.set_counter(c, q.into(), &mut ctx.uow);
    }
    ctx.player.set_counter(TASKS_DAY, today, &mut ctx.uow);
    true
}

/// Four quests, one per slot (0 where a slot has none to offer), at random.
fn draw(ctx: &Ctx) -> [u32; 4] {
    draw_slots(
        &ctx.data().wishing.pools,
        |q| offered(ctx, q),
        |n| rand::random_range(0..n),
    )
}

/// The day's four by the slots (SLOTS): per slot, one of its pools that still has a quest to
/// give (offered, not drawn for an earlier slot), then one of that pool's quests; `pick(n)`
/// chooses an index below n. A slot with no such pool stays empty (0).
pub fn draw_slots(
    pools: &BTreeMap<u32, Vec<u32>>,
    offered: impl Fn(u32) -> bool,
    mut pick: impl FnMut(usize) -> usize,
) -> [u32; 4] {
    let mut drawn = [0; 4];
    for (i, slot_pools) in SLOTS.iter().enumerate() {
        let open: Vec<Vec<u32>> = (slot_pools.iter())
            .map(|pool| {
                (pools.get(pool).into_iter().flatten().copied())
                    .filter(|q| !drawn.contains(q) && offered(*q))
                    .collect::<Vec<_>>()
            })
            .filter(|qs| !qs.is_empty())
            .collect();
        if open.is_empty() {
            continue;
        }
        let pool = &open[pick(open.len())];
        drawn[i] = pool[pick(pool.len())];
    }
    drawn
}

/// Whether a quest can be a daily task at all: the server counts its conditions, and it is none
/// of NEVER_DRAWN.
pub fn drawable(data: &GameData, quest: u32) -> bool {
    quests::doable(data, quest) && !NEVER_DRAWN.contains(&quest)
}

/// Whether a quest can be a daily task for this player: any field its conditions name is one the
/// player has been to.
fn offered(ctx: &Ctx, quest: u32) -> bool {
    let data = ctx.data();
    if !drawable(data, quest) {
        return false;
    }
    let conditions = (data.quests.quest(quest).into_iter())
        .flat_map(|q| &q.conditions)
        .filter_map(|c| data.quests.conditions.get(c));
    conditions
        .filter(|c| IN_FIELD.contains(&c.kind))
        .filter_map(|c| c.params.first())
        .all(|&scene| ctx.player.scene(scene).is_some())
}

/// Main data's daily_task.
pub fn main_data(ctx: &Ctx) -> pb::PlayerDailyTask {
    pb::PlayerDailyTask {
        tasks: tasks(ctx),
        today_converted: today_converted(ctx),
        exchange_times_left: waiting(ctx),
    }
}

pub fn update_notice(ctx: &Ctx) -> pb::DailyTaskUpdateNotice {
    pb::DailyTaskUpdateNotice {
        status: Status::Ok as i32,
        tasks: tasks(ctx),
        today_converted: today_converted(ctx),
        exchange_times_left: waiting(ctx),
        progress: 0,
    }
}

/// After a request's notices: convert the fragments the player has enough of, then tell them
/// (DailyTaskUpdateNotice, then the bag).
pub fn settle(ctx: &mut Ctx) -> HandlerResult {
    if !ctx.session.main_data_sent {
        return Ok(());
    }
    let wishing = &ctx.shared.data.wishing;
    let fragment = wishing.fragment;
    let mut done = today_converted(ctx);
    let mut cost_total = 0;
    while let Some(cost) = wishing.next_cost(done) {
        if ctx.player.count(fragment) < cost_total + cost {
            break;
        }
        cost_total += cost;
        done += 1;
    }
    let steps = done - today_converted(ctx);
    if steps == 0 {
        return Ok(());
    }
    inventory::spend(ctx, &[(fragment, cost_total)])?;
    let today = Period::Day.start(ctx);
    let waiting = waiting(ctx) + steps;
    ctx.player.set_counter(DAY, today, &mut ctx.uow);
    ctx.player.set_counter(CONVERTED, done.into(), &mut ctx.uow);
    ctx.player
        .set_counter(WAITING, waiting.into(), &mut ctx.uow);
    ctx.notify(&update_notice(ctx));
    inventory::flush(ctx);
    Ok(())
}

pub fn exchange(ctx: &mut Ctx, req: pb::DailyTaskExchangeReq) -> HandlerResult {
    let waiting = waiting(ctx);
    ensure!(
        waiting > 0,
        Status::DailyWishTimesNotEnough,
        "no wish stone waiting"
    );
    let n = if req.exchange_all { waiting } else { 1 };
    let rewards = inventory::grant(ctx, &[(WISH_STONE, n.into())])?;
    ctx.player
        .set_counter(WAITING, (waiting - n).into(), &mut ctx.uow);
    ctx.reply(&pb::DailyTaskExchangeRsp {
        status: Status::Ok as i32,
        rewards,
        today_converted: today_converted(ctx),
        exchange_times_left: waiting - n,
    });
    Ok(())
}
