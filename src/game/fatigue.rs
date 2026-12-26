//! Exploration fatigue (探索疲労: the chest and kill drop rates the ESC menu shows).
//!
//! Each chest that appears for a player spends one Treasure Chest Spawn Point (item 115): a
//! field chest opened for the first time, a won fight's dropped chest and a finished
//! challenge's chest (a fight that drops none, and opening a dropped chest, take none). A
//! monster kill that drops items spends Combat Drop Points (item 116): one, or one for each
//! group of an elite's or a boss's list (game::kill_drops), as far as they last.
//!
//! A drop rate is its points times the ratio (TreasureDrop_Decay_Ratio, BattleDrop_Decay_Ratio:
//! 0.01, 1% a point), at most 100% and at least the lower limit (TreasureDrop_Decay_LowerLimit,
//! BattleDrop_Decay_LowerLimit: 10%). The kill drop rate scales the chance a kill drops
//! anything. A spend that changes a rate tells the player (PlayerTiredDropNotice, before the
//! reply); main data carries both rates.
//!
//! Once a game day (04:00, game::periods) the points are raised to [fatigue]
//! daily_chest_points and daily_kill_points (config::FatigueSettings); a player above them keeps
//! theirs. It happens at login, with main data (the refilled points in the bag right after
//! it), and before a point is spent for a player online across 04:00.
//!
//! The chest drop rate shrinks what a field chest and a won fight's chest hold (gamedata::chests):
//! the rate as the chest appears, before its own point is taken.

use super::periods::Period;
use super::{Ctx, HandlerResult, Refused, inventory};
use crate::proto::{Status, pb};

/// Treasure Chest Spawn Point.
pub const CHEST_POINTS: u32 = 115;
/// Combat Drop Point.
pub const KILL_POINTS: u32 = 116;
/// Counter: the start of the game day the points were last refilled.
const REFILLED: &str = "fatigue_refilled";

/// The player's drop rates, in percent.
pub fn rates(ctx: &Ctx) -> pb::PlayerDropRateInfo {
    pb::PlayerDropRateInfo {
        kill_drop_rate: kill_rate(ctx),
        treasure_drop_rate: chest_rate(ctx),
    }
}

/// The chest drop rate, in percent.
pub fn chest_rate(ctx: &Ctx) -> u32 {
    rate(ctx, CHEST_POINTS, "TreasureDrop")
}

/// The kill drop rate, in percent.
pub fn kill_rate(ctx: &Ctx) -> u32 {
    rate(ctx, KILL_POINTS, "BattleDrop")
}

fn rate(ctx: &Ctx, points: u32, key: &str) -> u32 {
    let items = &ctx.data().items;
    let per_point = items
        .global_fraction(&format!("{key}_Decay_Ratio"))
        .unwrap_or(0.01);
    let floor = items
        .global_fraction(&format!("{key}_Decay_LowerLimit"))
        .unwrap_or(0.1);
    let rate = (ctx.player.count(points) as f64 * per_point).clamp(floor, 1.0);
    (rate * 100.0).round() as u32
}

/// The day's points, once a game day.
pub fn refill(ctx: &mut Ctx) -> HandlerResult {
    let today = Period::Day.start(ctx);
    if ctx.player.counter(REFILLED) == today {
        return Ok(());
    }
    ctx.player.set_counter(REFILLED, today, &mut ctx.uow);
    let fatigue = &ctx.shared.settings.fatigue;
    let short: Vec<(u32, i64)> = [
        (CHEST_POINTS, fatigue.daily_chest_points),
        (KILL_POINTS, fatigue.daily_kill_points),
    ]
    .into_iter()
    .map(|(item, daily)| (item, daily - ctx.player.count(item)))
    .filter(|&(_, n)| n > 0)
    .collect();
    if !short.is_empty() {
        inventory::grant(ctx, &short)?;
    }
    Ok(())
}

/// The chest drop rate for a chest that appears now, before `chest_appeared` takes its point.
pub fn next_chest_rate(ctx: &mut Ctx) -> Result<u32, Refused> {
    refill(ctx)?;
    Ok(chest_rate(ctx))
}

/// A chest appeared for the player: a chest point spent.
pub fn chest_appeared(ctx: &mut Ctx) -> HandlerResult {
    spend_points(ctx, CHEST_POINTS, 1)
}

/// A kill dropped items: this many kill points spent.
pub fn kill_dropped(ctx: &mut Ctx, points: i64) -> HandlerResult {
    spend_points(ctx, KILL_POINTS, points)
}

/// So many points spent (what is left of them, if fewer), and the new rates told if they changed.
fn spend_points(ctx: &mut Ctx, points: u32, n: i64) -> HandlerResult {
    refill(ctx)?;
    let n = n.min(ctx.player.count(points));
    if n == 0 {
        return Ok(());
    }
    let before = rates(ctx);
    inventory::spend(ctx, &[(points, n)])?;
    if rates(ctx) != before {
        ctx.notify(&pb::PlayerTiredDropNotice {
            status: Status::Ok as i32,
            drop_rate_info: Some(rates(ctx)),
        });
    }
    Ok(())
}
