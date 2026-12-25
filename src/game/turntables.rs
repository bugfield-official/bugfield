//! Gachapons (turntables): costume sets drawn piece by piece (gamedata::turntables).
//!
//!   At login, among the event notices (in any order): ActivityTurntableDataNotice, the
//!     turntables running now with the pieces each has left and whether the first-draw
//!     discount is still there (singleDiscount).
//!   ActivityTurntableDrawReq{activity_id, draw_times} -> {activity, rewardIndexes, rewards}:
//!     each draw wins one piece still left (by weight). Then the turntable's new state
//!     (ActivityTurntableDataNotice). As the rules of each turntable say
//!     (StringActivityTurntable):
//!       - a draw costs a gachapon coin (126; 60 rhombites in the shop); the first single draw
//!         instead TurntableFirstOneNeed (6 rhombites), a 10-draw before it does not use it up
//!       - once every themed piece (IsSpecial) is won, all that is left is given as a bonus and
//!         the turntable is done; a 10-draw stops there, its other coins are not taken
//!     `rewards` has one entry for each draw, in the order of rewardIndexes, then the bonus: the
//!     client shows what follows the last themed piece as the bonus.
//!     Refused, nothing spent: a turntable not running Activity_Close; one that is done, or has
//!     fewer pieces left than the draws asked, TURNTABLE_NO_REWARD_REMAIN ("The Rotary
//!     Plate has no remaining prizes"); without the coins of all the draws ITEM_NOT_ENOUGH.
//!   ActivityTurntableRecordReq{activity_id, page} -> the player's draws there, newest first,
//!     PAGE_SIZE a page from page 1, their time in unix seconds (the client fails to show the
//!     list on milliseconds).
//!
//! Records Turntables: kind 0 the state (PlayerActivityTurntable) by activity; kind 1 the draws
//! (TurntableDrawRecord), id = activity * 1_000_000 + draw number.

use std::collections::BTreeMap;

use super::{Ctx, HandlerResult, PlayerState, inventory, refuse};
use crate::ensure;
use crate::gamedata::turntables::Turntable;
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::System;

const STATE: i64 = 0;
const DRAWS: i64 = 1;
/// The rows the client's record window has room for.
const PAGE_SIZE: usize = 5;
const DRAW_IDS: i64 = 1_000_000;

type Items = BTreeMap<u32, pb::TurntableItem>;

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
fn pick(items: &Items, t: &Turntable) -> Option<u32> {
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

/// Whether every themed piece is won.
fn themed_won(items: &Items) -> bool {
    let mut themed = items.values().filter(|i| i.is_special).peekable();
    themed.peek().is_some() && themed.all(|i| i.remain_count <= 0)
}

/// The bonus of a turntable whose themed pieces are all won: takes everything left out of it.
fn take_bonus(items: &mut Items) -> Vec<(u32, i64)> {
    if !themed_won(items) {
        return vec![];
    }
    (items.values_mut())
        .filter(|i| i.remain_count > 0)
        .map(|i| {
            let copies = std::mem::take(&mut i.remain_count);
            (i.item_id, i64::from(copies) * i64::from(i.item_num))
        })
        .collect()
}

pub fn draw(ctx: &mut Ctx, req: pb::ActivityTurntableDrawReq) -> HandlerResult {
    let t = running(ctx, req.activity_id)?;
    let mut s = state(ctx.player, &t);
    let mut items: Items = s.items.drain().collect();
    let left: i64 = items
        .values()
        .map(|i| i64::from(i.remain_count.max(0)))
        .sum();
    let n = req.draw_times.max(1);
    ensure!(
        left >= i64::from(n) && !themed_won(&items),
        Status::TurntableNoRewardRemain,
        "{n} draws, {left} pieces left on turntable {}",
        t.activity
    );
    let discount = (ctx.data().turntables.first_cost).filter(|_| n == 1 && s.single_discount);
    let (coin, price) = discount.unwrap_or(t.cost);
    let held = ctx.player.count(coin);
    ensure!(
        held >= price * i64::from(n),
        Status::ItemNotEnough,
        "item {coin}: has {held}, needs {price} x{n}"
    );
    // (piece index, item, count) of each draw.
    let mut drawn_now: Vec<(u32, u32, i64)> = vec![];
    while drawn_now.len() < n as usize && !themed_won(&items) {
        let Some(i) = pick(&items, &t).and_then(|index| items.get_mut(&index)) else {
            break;
        };
        i.remain_count -= 1;
        drawn_now.push((i.index, i.item_id, i64::from(i.item_num)));
    }
    let cost = (coin, price * drawn_now.len() as i64);
    inventory::spend(ctx, &[cost])?;
    let mut rewards = vec![];
    for &(_, item, num) in &drawn_now {
        rewards.extend(inventory::grant(ctx, &[(item, num)])?);
    }
    let bonus = take_bonus(&mut items);
    rewards.extend(inventory::grant(ctx, &bonus)?);
    let drawn = draw_ids(ctx.player, t.activity).len() as i64;
    let now = unix_now();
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
    s.single_discount &= discount.is_none();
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
        cost = cost,
        got = drawn_now,
        bonus = bonus
    );
    Ok(())
}

/// A draw's time in seconds; the draws recorded first have milliseconds.
fn seconds(draw_time: i64) -> i64 {
    const MILLISECONDS_FROM: i64 = 100_000_000_000; // As seconds, the year 5138
    if draw_time >= MILLISECONDS_FROM {
        draw_time / 1000
    } else {
        draw_time
    }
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
        .map(|(_, r)| pb::TurntableDrawRecord {
            draw_time: seconds(r.draw_time),
            ..r
        })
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
