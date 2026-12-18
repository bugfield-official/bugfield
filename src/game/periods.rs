//! The game's days, weeks and months, and counts that start again with each.
//!
//! Every period starts at 04:00 server time (`DAY_START_S`), the hour the client's own next-day
//! time uses (DateTimeUtils.GetNextCrossDayTime: -4 h, the date, +1 day, +4 h): a day starts
//! every day, a week on Monday, a month on its first day.
//!
//! The exception is the calendar day, from 00:00 server time, used by the shop's daily stock
//! (every daily grid's RefreshTime is [24, 0], hour 0, such as the candy Sherry sells ten a day)
//! and the intimacy gift count.

use super::Ctx;
use crate::gamedata::shop::days_from_civil;
use crate::log::{civil, unix_now};

/// When the game's day starts, seconds after midnight server time.
pub const DAY_START_S: i64 = 4 * 3600;
const DAY_S: i64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// The game day, from 04:00.
    Day,
    /// The day from 00:00.
    CalendarDay,
    Week,
    Month,
}

impl Period {
    /// A shop grid's refresh type (EShopRefreshType: 2 day, from 00:00; 3 week; 4 month); others
    /// never refresh.
    pub fn from_refresh(refresh: i32) -> Option<Self> {
        match refresh {
            2 => Some(Self::CalendarDay),
            3 => Some(Self::Week),
            4 => Some(Self::Month),
            _ => None,
        }
    }

    /// Start of the period containing `now` (unix seconds), server time zone `tz` (seconds
    /// east of UTC).
    pub fn start_at(self, now: i64, tz: i64) -> i64 {
        let at = match self {
            Self::CalendarDay => 0,
            _ => DAY_START_S,
        };
        let day = (now + tz - at).div_euclid(DAY_S);
        let first = match self {
            Self::Day | Self::CalendarDay => day,
            Self::Week => day - (day + 3).rem_euclid(7), // 1970-01-01 was a Thursday
            Self::Month => {
                let (y, m, _) = civil(day);
                days_from_civil(y, m, 1)
            }
        };
        first * DAY_S + at - tz
    }

    /// Start of the period the server is in now.
    pub fn start(self, ctx: &Ctx) -> i64 {
        self.start_at(unix_now(), tz(ctx))
    }
}

/// The game day `now` falls in (days since 1970-01-01).
pub fn day_number(now: i64, tz: i64) -> i64 {
    (now + tz - DAY_START_S).div_euclid(DAY_S)
}

/// The game day the server is in now.
pub fn today(ctx: &Ctx) -> i64 {
    day_number(unix_now(), tz(ctx))
}

fn tz(ctx: &Ctx) -> i64 {
    ctx.shared.settings.time_zone.into()
}

/// A player's count that starts again from 0 each period, kept in two counters: the count and
/// the start of the period it counts.
pub struct PeriodCount {
    pub count: &'static str,
    pub since: &'static str,
    pub every: Period,
}

impl PeriodCount {
    /// The count this period (0 if the stored one is an earlier period's).
    pub fn get(&self, ctx: &Ctx) -> i64 {
        if self.current(ctx) {
            ctx.player.counter(self.count)
        } else {
            0
        }
    }

    /// Whether the stored count is this period's.
    pub fn current(&self, ctx: &Ctx) -> bool {
        ctx.player.counter(self.since) == self.every.start(ctx)
    }

    /// Adds `n` to this period's count and returns the new count.
    pub fn add(&self, ctx: &mut Ctx, n: i64) -> i64 {
        let (start, count) = (self.every.start(ctx), self.get(ctx) + n);
        ctx.player.set_counter(self.since, start, &mut ctx.uow);
        ctx.player.set_counter(self.count, count, &mut ctx.uow);
        count
    }
}
