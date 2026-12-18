//! The Monthly Pass (gamedata::month_card, the client's MoonCard): while it runs, the player
//! gets MoonCard_Rveryday_Currency (90 Starstones) once every game day.
//!
//!   Its days come from items: "Monthly Pass (1 day)" (118, bag tag MoonCard) as soon as it is
//!   received, its RelateID in days, never kept in the bag; "Monthly Pass Activation Card" (127,
//!   bag tag MonthlyCard) when used (ItemUseReq), 30 days each.
//!   A pass runs to the end (23:59:59 server time) of the last of its calendar days, today
//!   being the first; days added to a running pass come after its own. A pass may have at most
//!   MoonCard_MaxRemainingDay (180) days left: an activation card that would go past that is
//!   refused MOON_CARD_DAYS_LIMIT with nothing used, and a 1-day pass received then adds only
//!   what fits.
//!   The day's pay: at the first request after main data on a game day (from 04:00: the
//!   login, or online across it) while the pass runs; MonthCardNotice{overDueTime,
//!   isRewardToday false} (the client shows the pay), then the bag. Days added on a day
//!   already paid: MonthCardNotice{overDueTime, isRewardToday true}, nothing shown.
//!   Main data: monthCardOverDueTime (unix seconds, 0 if never had), monthCardRewardDays (the
//!   days paid); an imported account's own (its main data) count too.
//!   MonthCardRewardReq: the client never sends it; it is not answered.
//! Counters: `month_card_until` (the end, unix seconds), `month_card_paid` (the game day last
//! paid), `month_card_days` (the days paid).

use super::periods::{self, Period};
use super::{Ctx, HandlerResult, inventory};
use crate::ensure;
use crate::gamedata::month_card::ACTIVATION_DAYS;
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};

const UNTIL: &str = "month_card_until";
const PAID: &str = "month_card_paid";
const DAYS: &str = "month_card_days";
const DAY_S: i64 = 86_400;

/// The pass's end, unix seconds (0: never had one).
pub fn until(ctx: &Ctx) -> i64 {
    (ctx.player.counter(UNTIL)).max(ctx.player.profile.month_card_over_due_time)
}

/// The days paid, ever.
pub fn days_paid(ctx: &Ctx) -> u32 {
    let here = u32::try_from(ctx.player.counter(DAYS)).unwrap_or(0);
    ctx.player.profile.month_card_reward_days + here
}

/// The last second of yesterday, server time: where a pass not running starts its days.
fn end_of_yesterday(ctx: &Ctx) -> i64 {
    Period::CalendarDay.start(ctx) - 1
}

/// The days left, today included (0: not running).
fn days_left(ctx: &Ctx) -> i64 {
    (until(ctx) - end_of_yesterday(ctx)).max(0) / DAY_S
}

/// Adds `days` after what is left. Without `capped`, refused past the most days a pass may have
/// left; with it, only what fits is added. Sends the notice for days added on a day already
/// paid (otherwise the day's pay sends it).
fn add_days(ctx: &mut Ctx, days: i64, capped: bool) -> HandlerResult {
    let (left, max) = (days_left(ctx), ctx.data().month_card.max_days);
    ensure!(
        capped || left + days <= max,
        Status::MoonCardDaysLimit,
        "{left} days left and {days} more, at most {max}"
    );
    let days = days.min(max - left);
    if days <= 0 {
        return Ok(());
    }
    let base = until(ctx).max(end_of_yesterday(ctx));
    let end = base + days * DAY_S;
    ctx.player.set_counter(UNTIL, end, &mut ctx.uow);
    log!(
        ctx.shared.log,
        "month-card-days",
        player = ctx.player.id(),
        days = days,
        until = end
    );
    if paid_today(ctx) {
        ctx.notify(&notice(ctx, true));
    }
    Ok(())
}

/// A 1-day pass got (bag tag MoonCard): `days` more, what fits.
pub fn got(ctx: &mut Ctx, days: i64) {
    let _ = add_days(ctx, days, true);
}

/// Activation cards used (bag tag MonthlyCard): 30 days each, all or none.
pub fn activate(ctx: &mut Ctx, item_id: u32, num: i64) -> HandlerResult {
    let have = inventory::count(ctx, item_id);
    ensure!(have >= num, Status::ItemNotEnough, "{have} of {item_id}");
    add_days(ctx, ACTIVATION_DAYS * num, false)?;
    inventory::spend(ctx, &[(item_id, num)])?;
    ctx.reply(&pb::ItemUseRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}

fn paid_today(ctx: &Ctx) -> bool {
    ctx.player.counter(PAID) == periods::today(ctx)
}

fn notice(ctx: &Ctx, is_reward_today: bool) -> pb::MonthCardNotice {
    pb::MonthCardNotice {
        status: Status::Ok as i32,
        over_due_time: until(ctx),
        is_reward_today,
    }
}

/// The day's pay, once a game day while the pass runs; its notice.
pub fn pay_today(ctx: &mut Ctx) {
    if paid_today(ctx) || until(ctx) < unix_now() {
        return;
    }
    let today = periods::today(ctx);
    let daily = ctx.data().month_card.daily;
    if let Err(r) = inventory::grant(ctx, &[daily]) {
        log!(
            ctx.shared.log,
            "month-card-pay-failed",
            player = ctx.player.id(),
            why = r.why
        );
        return;
    }
    let days = ctx.player.counter(DAYS) + 1;
    ctx.player.set_counter(PAID, today, &mut ctx.uow);
    ctx.player.set_counter(DAYS, days, &mut ctx.uow);
    ctx.notify(&notice(ctx, false));
}
