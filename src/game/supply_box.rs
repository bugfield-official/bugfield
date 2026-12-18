//! The keychain (supply box) on the main screen: a reward that refills over time.
//!
//!   SupplyBoxInfoReq   -> SupplyBoxInfoRsp: when the next reward is ready (unix seconds).
//!   SupplyBoxRewardReq -> SupplyBoxRewardRsp: before that time, OK with the time and no items
//!                         (an early claim); else the items gained and the next time,
//!                         then a PackNotice with the new totals.
//! The next reward comes a random 10-30 minutes after a claim (the game's GlobalConfig
//! SupplyBox_Random_Time). What a claim gives is Bugfield's setting ([keychain] in
//! bugfield.toml): no client table holds it.

use super::{Ctx, HandlerResult, inventory};
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb;

/// Minutes between rewards, from the game's GlobalConfig (10-30 if missing).
fn wait_minutes(ctx: &Ctx) -> (i64, i64) {
    match ctx
        .data()
        .items
        .global_numbers("SupplyBox_Random_Time")
        .as_deref()
    {
        Some(&[lo, hi]) if lo <= hi => (lo, hi),
        _ => (10, 30),
    }
}

/// When the next reward is ready; a player who never claimed has one ready now.
fn next_time(ctx: &Ctx) -> i64 {
    match ctx.player.row.supply_box_next {
        0 => unix_now(),
        t => t,
    }
}

pub fn info(ctx: &mut Ctx, _req: pb::SupplyBoxInfoReq) -> HandlerResult {
    let next_reward_time = next_time(ctx);
    ctx.reply(&pb::SupplyBoxInfoRsp {
        status: Status::Ok as i32,
        next_reward_time,
    });
    Ok(())
}

/// What one claim gives: each configured item by its chance, at least one item.
pub fn roll(rewards: &[crate::config::KeychainReward]) -> Vec<(u32, i64)> {
    let pick =
        |r: &crate::config::KeychainReward| (r.item, rand::random_range(r.min..=r.max.max(r.min)));
    let mut out: Vec<(u32, i64)> = rewards
        .iter()
        .filter(|r| rand::random_bool(r.chance.clamp(0.0, 1.0)))
        .map(pick)
        .collect();
    if out.is_empty() && !rewards.is_empty() {
        out.push(pick(&rewards[rand::random_range(0..rewards.len())]));
    }
    out
}

pub fn reward(ctx: &mut Ctx, _req: pb::SupplyBoxRewardReq) -> HandlerResult {
    let (now, next) = (unix_now(), next_time(ctx));
    if now < next {
        ctx.reply(&pb::SupplyBoxRewardRsp {
            status: Status::Ok as i32,
            next_reward_time: next,
            items: vec![],
        });
        return Ok(());
    }
    let gains = roll(&ctx.shared.settings.keychain.rewards);
    let items = inventory::grant(ctx, &gains)?;
    let (lo, hi) = wait_minutes(ctx);
    let next = now + 60 * rand::random_range(lo..=hi);
    ctx.player.set_supply_box_next(next, &mut ctx.uow);
    ctx.reply(&pb::SupplyBoxRewardRsp {
        status: Status::Ok as i32,
        next_reward_time: next,
        items,
    });
    log!(
        ctx.shared.log,
        "keychain-claim",
        player = ctx.player.id(),
        items = gains,
        next = next
    );
    Ok(())
}
