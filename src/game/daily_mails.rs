//! Mails a new calendar day brings (00:00 server time), put into the mailbox at the player's
//! first login of the day, or at their first request when they are online across midnight. Days
//! they were away are made up for, up to a year of them.
//!
//!   - A character's birthday: the mail of the character's own id, with one of their Promotion
//!     Certificates, for the players who have them.
//!   - The player's birthday: template 16 with GlobalConfig Birthday_Email_Item, kept 60 days.
//!     One born on February 29 has it on the 28th in other years.
//!   - Abyss goals met and not claimed when their season ended: template 19 with their rewards,
//!     one mail a season (game::abyss::left_unclaimed).

use super::{Ctx, abyss, mail};
use crate::gamedata::shop::days_from_civil;
use crate::log::{civil, unix_now};

const BIRTHDAY_MAIL: u32 = 16;
const SEASON_REWARDS_MAIL: u32 = 19;
/// Counter: the last day looked at (days since 1970-01-01).
const LAST_DAY: &str = "daily_mails_day";
const MOST_DAYS: i64 = 365;
const DAY_S: i64 = 86_400;

/// Sends the mails of every day since the last look.
pub fn settle(ctx: &mut Ctx) {
    let tz = i64::from(ctx.shared.settings.time_zone);
    let today = (unix_now() + tz).div_euclid(DAY_S);
    let last = ctx.player.counter(LAST_DAY);
    if last >= today {
        return;
    }
    ctx.player.set_counter(LAST_DAY, today, &mut ctx.uow);
    let first = if last == 0 { today } else { last + 1 };
    for day in first.max(today - MOST_DAYS + 1)..=today {
        birthdays(ctx, day, day * DAY_S - tz);
    }
    if last > 0 {
        for (ended, rewards) in abyss::left_unclaimed(ctx, last * DAY_S - tz) {
            mail::send_template(ctx, SEASON_REWARDS_MAIL, &rewards, ended);
        }
    }
}

/// The birthday mails of a day, sent at its start.
fn birthdays(ctx: &mut Ctx, day: i64, start: i64) {
    let (year, month, day_of_month) = civil(day);
    let data = ctx.shared.data.clone();
    for &character in data.mails.born_on(month, day_of_month) {
        let certificate = data.characters.get(&character).map(|c| c.repeat_item);
        if let Some(certificate) = certificate
            && ctx.player.character(character).is_some()
        {
            mail::send_template(ctx, character, &[(certificate, 1)], start);
        }
    }
    if celebrated(&ctx.player.profile.birthday, year) == Some((month, day_of_month)) {
        mail::send_template(ctx, BIRTHDAY_MAIL, &data.mails.birthday_gift, start);
    }
}

/// The month and day a birthday (YYYY-MM-DD) is celebrated in `year`.
pub fn celebrated(birthday: &str, year: i64) -> Option<(u32, u32)> {
    let mut parts = birthday.splitn(3, '-').skip(1);
    let (month, day) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let exists = civil(days_from_civil(year, month, day)) == (year, month, day);
    Some((month, if exists { day } else { day - 1 }))
}
