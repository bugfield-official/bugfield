//! Event quests: an event's tasks (gamedata::activity_quests; 1001: the new player's seven
//! days). Each is a quest with one condition, an achievement, counted as any quest's is
//! (game::quests). Claiming one gives its items, among them the event's points (an item:
//! 6001), and the points held open the progress rewards.
//!
//!   at login     the running events' quests the player lacks are made, in progress, all of
//!                them, before the main data, whose
//!                quest list carries them: questId 0, the event's activityId, the condition;
//!                then ActivityQuestDataNotice{each running event: openTime, closeTime,
//!                openDay, progressReward, rewardAchieve} among the event notices.
//!   openDay      the game days since the event opened, counting the first: the same for every
//!                player, whatever their login days or account age. So a task shows once
//!                openDay reaches its day: all of them, a week on.
//!   new day      online across 04:00: the notice again with the new openDay.
//!   ActivityQuestRewardReq{activityId, param: a day} -> {param, rewards}: the client claims
//!                a quest by its day (the table row's Days), after checking that quest is
//!                completed, so every completed quest of that day is claimed together: their
//!                items; each quest Finished (its QuestNotice), its achievement added to
//!                rewardAchieve. Every quest of the day claimed already REPEAT_GET_REWARD (as
//!                the sign-ins); none completed, or the day not come, Quest_Not_Finish; a day
//!                the event lacks CFG_NOT_FOUND.
//!   ActivityQuestRewardReq{activityId, param: Index, isProgress} -> {param, rewardId: the
//!                claimed steps as bits (bit Index), isProgress, rewards}: the step's items,
//!                once the player holds its points (they are not spent). The steps are
//!                Index 1 to 7; any other (0, 10, ..., 110) CFG_NOT_FOUND; claimed already
//!                REPEAT_GET_REWARD; too few points ITEM_NOT_ENOUGH.
//!   Either, for an event not running (activityId 0, say): FAIL.
//! After a claim the notice comes again with the new state. A day's claim reply carries
//! rewardId 0.
//! Kinds the server can't count yet stay in progress (their requests are not built): world
//! puzzles (118), dismantling (148, 150), ascending and enhancing equipment (149, 151, 123),
//! posters' stars and collection rewards (160, 161), the Ecosystem Simulation and Phantom Moon
//! trials (166). "Take photos" (126 [1041]) counts SendActionReq{1041}.
//! Records: Activities, kind SEVEN_DAY_QUEST, id = the event, data = PlayerActivityQuest
//! (progressReward, rewardAchieve; the times and openDay added when sent).

use super::{Ctx, HandlerResult, PlayerState, inventory, periods, quests, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::activity_quests::{EventQuest, EventQuests};
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::System;

/// Activities record kind of event quests (Activity NewActivityType SevenDayQuest).
const SEVEN_DAY_QUEST: i64 = 0;

const IN_PROGRESS: i32 = pb::QuestStatus::InProgress as i32;
const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

fn stored(p: &PlayerState, activity: u32) -> pb::PlayerActivityQuest {
    p.record(System::Activities, SEVEN_DAY_QUEST, activity.into())
        .unwrap_or_default()
}

fn save(ctx: &mut Ctx, activity: u32, st: &pb::PlayerActivityQuest) {
    // The times and openDay come from the table and the clock each time.
    let kept = pb::PlayerActivityQuest {
        activity_id: activity,
        progress_reward: st.progress_reward,
        reward_achieve: st.reward_achieve.clone(),
        ..Default::default()
    };
    (ctx.player).put_record(
        System::Activities,
        SEVEN_DAY_QUEST,
        activity.into(),
        &kept,
        &mut ctx.uow,
    );
}

/// The game days since `e` opened, counting the first (1 on its first day).
fn open_day(ctx: &Ctx, e: &EventQuests) -> u32 {
    let tz = i64::from(ctx.shared.settings.time_zone);
    let opened = e.opens.map_or(0, |t| periods::day_number(t, tz));
    u32::try_from(periods::today(ctx) - opened + 1).unwrap_or(0)
}

fn state(ctx: &Ctx, e: &EventQuests) -> pb::PlayerActivityQuest {
    pb::PlayerActivityQuest {
        activity_id: e.activity,
        open_time: e.opens.map_or(0, |t| t * 1000),
        close_time: e.closes.map_or(0, |t| t * 1000),
        open_day: open_day(ctx, e),
        ..stored(ctx.player, e.activity)
    }
}

/// Every running event with the player's state.
pub fn data_notice(ctx: &Ctx) -> pb::ActivityQuestDataNotice {
    pb::ActivityQuestDataNotice {
        status: Status::Ok as i32,
        info: (ctx.data().activity_quests.open_at(unix_now()))
            .map(|e| state(ctx, e))
            .collect(),
    }
}

/// Whether the player has claimed every quest and every progress step of event `activity`
/// (the client then closes it); false for an event the table lacks.
pub fn all_rewarded(data: &GameData, p: &PlayerState, activity: u32) -> bool {
    (data.activity_quests.list.iter())
        .find(|e| e.activity == activity)
        .is_some_and(|e| {
            let st = stored(p, activity);
            (e.quests.keys()).all(|a| st.reward_achieve.contains(a))
                && (e.steps.keys()).all(|&i| i < 32 && st.progress_reward & (1 << i) != 0)
        })
}

/// At login, before the main data: the running events' quests the player lacks, in progress.
pub fn start_running(ctx: &mut Ctx) {
    let data = ctx.shared.data.clone();
    for e in data.activity_quests.open_at(unix_now()) {
        let lacking: Vec<u32> = (e.quests.keys().copied())
            .filter(|&a| quests::event_quest(ctx.player, a).is_none())
            .collect();
        for &achieve in &lacking {
            let q = pb::Quest {
                conditions: vec![pb::Condition {
                    condition_id: achieve,
                    progress: 0,
                    status: IN_PROGRESS,
                }],
                status: IN_PROGRESS,
                bonus_times: 1, // Always 1
                activity_id: e.activity,
                ..Default::default()
            };
            quests::put(ctx, &q);
        }
        if !lacking.is_empty() {
            log!(
                ctx.shared.log,
                "event-quests-start",
                player = ctx.player.id(),
                activity = e.activity,
                quests = lacking.len()
            );
        }
    }
}

pub fn claim(ctx: &mut Ctx, req: pb::ActivityQuestRewardReq) -> HandlerResult {
    let (param, is_progress) = (req.param, req.is_progress);
    match claimed(ctx, &req) {
        Ok((rewards, reward_id)) => {
            ctx.reply(&pb::ActivityQuestRewardRsp {
                status: Status::Ok as i32,
                param,
                reward_id,
                is_progress,
                rewards,
            });
            let notice = data_notice(ctx);
            ctx.notify(&notice);
        }
        // The refusal echoes what was asked: {CFG_NOT_FOUND, param 10, isProgress}
        Err(r) => ctx.refused("ActivityQuestRewardReq", r, |status| {
            pb::ActivityQuestRewardRsp {
                status,
                param,
                is_progress,
                ..Default::default()
            }
        }),
    }
    Ok(())
}

/// A claim's items and its rewardId.
fn claimed(
    ctx: &mut Ctx,
    req: &pb::ActivityQuestRewardReq,
) -> Result<(Vec<pb::ItemDetail>, u32), super::Refused> {
    let id = req.activity_id;
    let Some(e) = (ctx.data().activity_quests.get(id))
        .filter(|e| e.open_at(unix_now()))
        .cloned()
    else {
        return refuse(Status::Fail, format!("no event quests {id} running"));
    };
    let mut st = stored(ctx.player, id);
    let claimed = if req.is_progress {
        claim_step(ctx, &e, &mut st, req.param)?
    } else {
        (claim_day(ctx, &e, &mut st, req.param)?, 0)
    };
    save(ctx, id, &st);
    Ok(claimed)
}

/// The day's completed quests claimed: their items; each quest Finished.
fn claim_day(
    ctx: &mut Ctx,
    e: &EventQuests,
    st: &mut pb::PlayerActivityQuest,
    day: u32,
) -> Result<Vec<pb::ItemDetail>, super::Refused> {
    let of_day: Vec<(u32, &EventQuest)> = (e.quests.iter())
        .filter(|(_, q)| q.day == day)
        .map(|(&a, q)| (a, q))
        .collect();
    ensure!(
        !of_day.is_empty(),
        Status::CfgNotFound,
        "event {} has no day {day}",
        e.activity
    );
    let today = open_day(ctx, e);
    ensure!(
        day <= today,
        Status::QuestNotFinish,
        "day {day} of event {} not come (day {today})",
        e.activity
    );
    let claimed = |q: &Option<pb::Quest>, achieve| {
        q.as_ref().is_some_and(|q| q.status == FINISH) || st.reward_achieve.contains(&achieve)
    };
    let mut open = Vec::new();
    let mut all_claimed = true;
    for &(achieve, cfg) in &of_day {
        let q = quests::event_quest(ctx.player, achieve);
        if claimed(&q, achieve) {
            continue;
        }
        all_claimed = false;
        if let Some(q) = q.filter(|q| q.status == COMPLETED) {
            open.push((achieve, cfg, q));
        }
    }
    ensure!(
        !all_claimed,
        Status::RepeatGetReward,
        "day {day} of event {} claimed",
        e.activity
    );
    ensure!(
        !open.is_empty(),
        Status::QuestNotFinish,
        "no quest of day {day} of event {} completed",
        e.activity
    );
    let items: Vec<(u32, i64)> = (open.iter())
        .flat_map(|(_, cfg, _)| cfg.items.iter().copied())
        .collect();
    let rewards = inventory::grant(ctx, &items)?;
    for (achieve, _, mut q) in open {
        q.status = FINISH;
        q.complete_count += 1;
        for c in &mut q.conditions {
            c.status = FINISH;
        }
        quests::put(ctx, &q);
        st.reward_achieve.push(achieve);
    }
    Ok(rewards)
}

/// A progress step's items; returns them and the claimed steps as bits.
fn claim_step(
    ctx: &mut Ctx,
    e: &EventQuests,
    st: &mut pb::PlayerActivityQuest,
    index: u32,
) -> Result<(Vec<pb::ItemDetail>, u32), super::Refused> {
    let Some(step) = e.steps.get(&index).cloned() else {
        return refuse(
            Status::CfgNotFound,
            format!("event {} has no progress reward {index}", e.activity),
        );
    };
    let bit = 1u32 << index; // An Index of the table: 1 to 7
    ensure!(
        st.progress_reward & bit == 0,
        Status::RepeatGetReward,
        "progress reward {index} of event {} claimed",
        e.activity
    );
    let held = ctx.player.count(step.item);
    ensure!(
        held >= step.need,
        Status::ItemNotEnough,
        "progress reward {index} needs {} of {} (held {held})",
        step.need,
        step.item
    );
    let rewards = inventory::grant(ctx, &[step.reward])?;
    st.progress_reward |= bit;
    Ok((rewards, st.progress_reward))
}
