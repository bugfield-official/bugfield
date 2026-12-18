//! Regular events (gamedata::regular_events), such as Daily Dessert: a prize for logging in,
//! once every game day (from 04:00 server time) on which the player logs in (4008's prize
//! 80400801: items 170 x6, 180 x6, 191 x2).
//!
//! Each daily prize is an event quest (game::quests): questId 0, the event's activityId, one
//! condition, the prize's achievement. The client offers the prize while that quest is
//! Completed and shows it claimed once it is Finished.
//!
//!   at login   the main data's quest list carries the prizes' quests; ActivityRegularDataNotice
//!              {every running event with its daily prizes, claimed ones isReward} with the
//!              other event notices; then, on the first login of a game day (with the sign-ins'
//!              login day, game::sign_in), the notice again with the prizes unclaimed, and each
//!              prize's quest Completed in the day's QuestNotice
//!   new day    online across 04:00: the same at the next request
//!   ActivityRegularRewardReq{activityId, param: the prize's achievement, poolType 1 (daily)}
//!              -> {param, poolType, rewards}: the prize's items; its quest Finished (no notice
//!              after).
//!              Refused: no such event running Activity_Close (as turntables); another pool,
//!              or no such prize, FAIL; claimed today REPEAT_GET_REWARD (as sign-ins); not
//!              offered yet (no login day counted since the event opened) Quest_Not_Finish.

use super::{Ctx, HandlerResult, PlayerState, inventory, quests, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::regular_events::RegularEvent;
use crate::log::unix_now;
use crate::proto::{Status, pb};

/// ActivityRegularRewardReq.poolType of the daily prizes.
pub const DAILY_POOL: u32 = 1;

const COMPLETED: i32 = pb::QuestStatus::Completed as i32;
const FINISH: i32 = pb::QuestStatus::Finish as i32;

/// The quest of event `activity`'s prize `achieve` in this status: Completed (offered) or
/// Finished (claimed).
fn prize_quest(activity: u32, achieve: u32, status: i32) -> pb::Quest {
    pb::Quest {
        conditions: vec![pb::Condition {
            condition_id: achieve,
            progress: 1,
            status,
        }],
        status,
        complete_count: u32::from(status == FINISH),
        bonus_times: 1, // Always 1
        activity_id: activity,
        ..Default::default()
    }
}

fn prize_status(p: &PlayerState, achieve: u32) -> Option<i32> {
    quests::event_quest(p, achieve).map(|q| q.status)
}

/// The player's state in event `e`, as the client is shown it: every daily prize, whether it
/// was claimed.
fn state(p: &PlayerState, e: &RegularEvent) -> pb::PlayerActivityRegular {
    pb::PlayerActivityRegular {
        activity_id: e.activity,
        open_time: e.opens.map_or(0, |t| t * 1000),
        close_time: e.closes.map_or(0, |t| t * 1000),
        daily_achieve: (e.daily.iter())
            .map(|prize| pb::ActivityRegularAchieve {
                achieve_id: prize.achieve,
                is_reward: prize_status(p, prize.achieve) == Some(FINISH),
            })
            .collect(),
        ..Default::default()
    }
}

/// Every running event with the player's state.
pub fn data_notice(ctx: &Ctx) -> pb::ActivityRegularDataNotice {
    pb::ActivityRegularDataNotice {
        status: Status::Ok as i32,
        info: (ctx.data().regular_events.open_at(unix_now()))
            .map(|e| state(ctx.player, e))
            .collect(),
    }
}

/// Whether the player has claimed every prize of event `activity` (the client then closes it
/// until new prizes are offered); false for an event the table lacks.
pub fn all_claimed(data: &GameData, p: &PlayerState, activity: u32) -> bool {
    (data.regular_events.list.iter())
        .find(|e| e.activity == activity)
        .is_some_and(|e| {
            (e.daily.iter()).all(|prize| prize_status(p, prize.achieve) == Some(FINISH))
        })
}

/// A login day: every running event's daily prizes offered again, their quests Completed.
pub fn new_day(ctx: &mut Ctx) {
    let offered: Vec<pb::Quest> = (ctx.data().regular_events.open_at(unix_now()))
        .flat_map(|e| (e.daily.iter()).map(|p| prize_quest(e.activity, p.achieve, COMPLETED)))
        .collect();
    for q in &offered {
        quests::put(ctx, q);
    }
}

pub fn claim(ctx: &mut Ctx, req: pb::ActivityRegularRewardReq) -> HandlerResult {
    let (id, achieve) = (req.activity_id, req.param);
    let Some(e) = (ctx.data().regular_events.get(id))
        .filter(|e| e.open_at(unix_now()))
        .cloned()
    else {
        return refuse(
            Status::ActivityClose,
            format!("no regular event {id} running"),
        );
    };
    ensure!(
        req.pool_type == DAILY_POOL,
        Status::Fail,
        "event {id}: pool type {} (only daily prizes are built)",
        req.pool_type
    );
    let Some(prize) = e.daily_prize(achieve) else {
        return refuse(
            Status::Fail,
            format!("event {id} has no daily prize {achieve}"),
        );
    };
    let status = prize_status(ctx.player, achieve);
    ensure!(
        status != Some(FINISH),
        Status::RepeatGetReward,
        "event {id}: prize {achieve} was claimed today"
    );
    ensure!(
        status == Some(COMPLETED),
        Status::QuestNotFinish,
        "event {id}: prize {achieve} is not offered yet"
    );
    let rewards = inventory::grant(ctx, &prize.items)?;
    quests::put_quietly(ctx, &prize_quest(id, achieve, FINISH));
    ctx.reply(&pb::ActivityRegularRewardRsp {
        status: Status::Ok as i32,
        param: achieve,
        pool_type: req.pool_type,
        rewards,
    });
    Ok(())
}
