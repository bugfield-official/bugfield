//! Gachapons (turntables): costume sets drawn piece by piece (gamedata::turntables).
//!
//!   At login, among the event notices (in any order): ActivityTurntableDataNotice, the
//!     turntables running now with the pieces each has left and whether the first-draw
//!     discount is still there (singleDiscount).
//!   ActivityTurntableDrawReq{activity_id, draw_times} -> {activity, rewardIndexes, rewards}:
//!     each draw wins one piece still left (by weight), until every piece is won.  The first
//!     draw of a turntable costs TurntableFirstOneNeed (6 rhombites), every other one a
//!     gachapon coin (126; 60 rhombites in the shop), as the task says.  Then the turntable's
//!     new state (ActivityTurntableDataNotice).  A turntable not running is Activity_Close; one
//!     with fewer pieces left than the draws asked (none, or 3 left for a 10-draw) is
//!     TURNTABLE_NO_REWARD_REMAIN ("The Rotary Plate has no remaining prizes"), nothing spent.
//!   ActivityTurntableRecordReq{activity_id, page} -> the player's draws there, newest first,
//!     PAGE_SIZE a page from page 1.
//!
//! Records Turntables: kind 0 the state (PlayerActivityTurntable) by activity; kind 1 the draws
//! (TurntableDrawRecord), id = activity * 1_000_000 + draw number.

use std::collections::BTreeMap;

use super::{Ctx, HandlerResult, PlayerState, inventory, refuse};
use crate::ensure;
use crate::gamedata::turntables::Turntable;
use crate::log;
use crate::log::{unix_ms, unix_now};
use crate::proto::{Status, pb};
use crate::store::System;

const STATE: i64 = 0;
const DRAWS: i64 = 1;
const PAGE_SIZE: usize = 10;
const DRAW_IDS: i64 = 1_000_000;

/// The player's state of a turntable (fresh: every piece left, the discount there).
fn state(p: &PlayerState, t: &Turntable) -> pb::PlayerActivityTurntable {
    let mut s = p
        .record::<pb::PlayerActivityTurntable>(System::Turntables, STATE, t.activity.into())
        .unwrap_or_else(|| pb::PlayerActivityTurntable {
            activity_id: t.activity,
            single_discount: true,
            items: t
                .pieces
                .iter()
                .map(|piece| {
                    let item = pb::TurntableItem {
                        index: piece.index,
                        item_id: piece.item_id,
                        item_num: piece.item_num,
                        remain_count: piece.limit_num as i32,
                        is_special: piece.is_special,
                    };
                    (piece.index, item)
                })
                .collect(),
            ..Default::default()
        });
    (s.open_time, s.close_time) = (t.opens * 1000, t.closes * 1000);
    s
}

/// The turntables running now, as the player sees them.
pub fn data_notice(
    p: &PlayerState,
    ctx_data: &crate::gamedata::GameData,
) -> pb::ActivityTurntableDataNotice {
    let mut activities: Vec<_> = ctx_data
        .turntables
        .open(unix_now())
        .map(|t| state(p, t))
        .collect();
    activities.sort_by_key(|a| a.activity_id);
    pb::ActivityTurntableDataNotice {
        status: Status::Ok as i32,
        activities,
    }
}

fn running(ctx: &Ctx, activity: u32) -> Result<Turntable, super::Refused> {
    let now = unix_now();
    match ctx.data().turntables.by_activity.get(&activity) {
        Some(t) if (t.opens..=t.closes).contains(&now) => Ok(t.clone()),
        _ => refuse(
            Status::ActivityClose,
            format!("turntable {activity} is not running"),
        ),
    }
}

/// One piece among those left, by weight.
fn pick(items: &BTreeMap<u32, pb::TurntableItem>, t: &Turntable) -> Option<u32> {
    let left: Vec<(u32, u32)> = t
        .pieces
        .iter()
        .filter(|p| items.get(&p.index).is_some_and(|i| i.remain_count > 0))
        .map(|p| (p.index, p.weight.max(1)))
        .collect();
    let total: u32 = left.iter().map(|(_, w)| w).sum();
    let mut roll = rand::random_range(0..total.max(1));
    left.into_iter().find_map(|(index, w)| {
        if roll < w {
            Some(index)
        } else {
            roll -= w;
            None
        }
    })
}

pub fn draw(ctx: &mut Ctx, req: pb::ActivityTurntableDrawReq) -> HandlerResult {
    let t = running(ctx, req.activity_id)?;
    let mut s = state(ctx.player, &t);
    let mut items: BTreeMap<u32, pb::TurntableItem> = s.items.drain().collect();
    let left: i64 = items
        .values()
        .map(|i| i64::from(i.remain_count.max(0)))
        .sum();
    let n = req.draw_times.max(1);
    ensure!(
        left >= i64::from(n),
        Status::TurntableNoRewardRemain,
        "{n} draws, {left} pieces left on turntable {}",
        t.activity
    );
    let mut costs = vec![];
    let mut paid_draws = i64::from(n);
    if s.single_discount
        && let Some(first) = ctx.data().turntables.first_cost
    {
        costs.push(first);
        paid_draws -= 1;
    }
    if paid_draws > 0 {
        costs.push((t.cost.0, t.cost.1 * paid_draws));
    }
    inventory::spend(ctx, &costs)?;
    // (piece index, item, count) of each draw.
    let mut drawn_now: Vec<(u32, u32, i64)> = vec![];
    for _ in 0..n {
        let Some(index) = pick(&items, &t) else { break };
        let Some(i) = items.get_mut(&index) else {
            break;
        };
        i.remain_count -= 1;
        drawn_now.push((index, i.item_id, i64::from(i.item_num)));
    }
    let gains: Vec<(u32, i64)> = drawn_now.iter().map(|&(_, id, n)| (id, n)).collect();
    let rewards = inventory::grant(ctx, &gains)?;
    let drawn = draw_ids(ctx.player, t.activity).len() as i64;
    let now = unix_ms();
    for (k, &(index, item_id, num)) in drawn_now.iter().enumerate() {
        let record = pb::TurntableDrawRecord {
            index,
            item_id,
            item_num: num as u32,
            draw_time: now,
        };
        let id = i64::from(t.activity) * DRAW_IDS + drawn + k as i64 + 1;
        ctx.player
            .put_record(System::Turntables, DRAWS, id, &record, &mut ctx.uow);
    }
    s.single_discount = false;
    s.items = items.into_iter().collect();
    ctx.player.put_record(
        System::Turntables,
        STATE,
        t.activity.into(),
        &s,
        &mut ctx.uow,
    );
    ctx.reply(&pb::ActivityTurntableDrawRsp {
        status: Status::Ok as i32,
        activity_id: t.activity,
        reward_indexes: drawn_now.iter().map(|&(index, _, _)| index).collect(),
        rewards,
    });
    ctx.notify(&pb::ActivityTurntableDataNotice {
        status: Status::Ok as i32,
        activities: vec![s],
    });
    log!(
        ctx.shared.log,
        "turntable-draw",
        player = ctx.player.id(),
        activity = t.activity,
        n = n,
        cost = costs,
        got = gains
    );
    Ok(())
}

/// The record ids of a player's draws on one turntable (activity * DRAW_IDS + draw number).
fn draw_ids(p: &PlayerState, activity: u32) -> Vec<i64> {
    let lo = i64::from(activity) * DRAW_IDS;
    p.record_ids(System::Turntables, DRAWS)
        .into_iter()
        .filter(|id| (lo..lo + DRAW_IDS).contains(id))
        .collect()
}

pub fn records(ctx: &mut Ctx, req: pb::ActivityTurntableRecordReq) -> HandlerResult {
    let t = running(ctx, req.activity_id)?;
    let mut mine: Vec<(i64, pb::TurntableDrawRecord)> = draw_ids(ctx.player, t.activity)
        .into_iter()
        .filter_map(|id| Some((id, ctx.player.record(System::Turntables, DRAWS, id)?)))
        .collect();
    mine.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
    let total_page = mine.len().div_ceil(PAGE_SIZE).max(1) as u32;
    let page = req.page.max(1);
    let records = mine
        .into_iter()
        .skip((page as usize - 1) * PAGE_SIZE)
        .take(PAGE_SIZE)
        .map(|(_, r)| r)
        .collect();
    ctx.reply(&pb::ActivityTurntableRecordRsp {
        status: Status::Ok as i32,
        activity_id: t.activity,
        page,
        total_page,
        records,
    });
    Ok(())
}
