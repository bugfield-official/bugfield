//! Sign-ins: rewards for the days a player logs in (gamedata::sign_in).
//!
//! Each running sign-in counts the player's login days: the first day the player is in the
//! game during it is day 1 (initTime: then), and every later game day (from 04:00 server time)
//! on which they log in, or are still online, is one more; days away do not count. The
//! always-on ones (no dates) count from the player's first login, a dated one from the first
//! login while it runs. Day N's reward can be taken once loginDay reaches N, any time while the
//! sign-in runs.
//!
//!   at login     ActivitySignInDataNotice{every running sign-in with the player's state}
//!                with the main data's notices (after the action unlocks); then, on the first
//!                login of a game day, the days are counted and it comes again with the new
//!                state (both: day 4, then day 5)
//!                A sign-in the day's counted login did not see, brought by an update or opened by
//!                its dates since, has today as its day 1: at the next login (`owed`), or at the
//!                next request of a player online when it opened (`opened_online`)
//!   new day      online across 04:00: counted at the next request, and the notice again
//!   ActivitySignInReq{activityId, day} -> {day, rewardId, rewards}: the day's items
//!                (ActivitySign) and the claimed days now (rewardId: bit N for day N; days 1-5
//!                give 2, 6, 14, 30, 62).  A day claimed already, or not reached yet, is
//!                REPEAT_GET_REWARD; a day the sign-in lacks, or no running sign-in of that id,
//!                FAIL.
//! A character among the rewards joins the player, or pays as a duplicate does
//! (inventory::give_character).
//! Records: Activities, kind SIGN_IN, id = the activity, data = PlayerActivitySignIn as sent
//! (openTime and closeTime added when sent).

use super::periods::{self, Period};
use super::{Ctx, HandlerResult, PlayerState, inventory, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::gamedata::sign_in::SignIn;
use crate::log;
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::store::System;

/// Activities record kind of sign-ins (Activity NewActivityType SevenDaySign).
const SIGN_IN: i64 = 1;
/// Counter: the game day (periods::today) whose login was counted last.
const COUNTED_DAY: &str = "sign_in_day";

/// The player's state in sign-in `s`, as the client is shown it.
fn state(p: &PlayerState, s: &SignIn) -> pb::PlayerActivitySignIn {
    let stored: Option<pb::PlayerActivitySignIn> =
        p.record(System::Activities, SIGN_IN, s.activity.into());
    pb::PlayerActivitySignIn {
        activity_id: s.activity,
        open_time: s.opens.map_or(0, |t| t * 1000),
        close_time: s.closes.map_or(0, |t| t * 1000),
        ..stored.unwrap_or_default()
    }
}

/// Every running sign-in with the player's state.
pub fn data_notice(ctx: &Ctx) -> pb::ActivitySignInDataNotice {
    let now = unix_now();
    pb::ActivitySignInDataNotice {
        status: Status::Ok as i32,
        info: (ctx.data().sign_ins.open_at(now))
            .map(|s| state(ctx.player, s))
            .collect(),
    }
}

/// Whether the player has claimed every day of sign-in `activity` (the client then closes
/// it); false for a sign-in the table lacks.
pub fn all_claimed(data: &GameData, p: &PlayerState, activity: u32) -> bool {
    (data.sign_ins.list.iter())
        .find(|s| s.activity == activity)
        .is_some_and(|s| {
            let claimed = state(p, s).reward_id;
            (s.days.keys()).all(|&d| d < 32 && claimed & (1 << d) != 0)
        })
}

/// A login day for every running sign-in, once a game day; returns whether one was counted.
pub fn new_day(ctx: &mut Ctx) -> bool {
    let today = periods::today(ctx);
    if ctx.player.counter(COUNTED_DAY) == today {
        return false;
    }
    let now = unix_now();
    let running: Vec<SignIn> = ctx.data().sign_ins.open_at(now).cloned().collect();
    for s in &running {
        count_day(ctx, s, now);
    }
    ctx.player.set_counter(COUNTED_DAY, today, &mut ctx.uow);
    log!(
        ctx.shared.log,
        "sign-in-day",
        player = ctx.player.id(),
        sign_ins = running.iter().map(|s| s.activity).collect::<Vec<_>>()
    );
    true
}

/// Day 1 of the running sign-ins the player has not begun, once today's login was counted: one
/// an update brought after that login, or one whose dates opened since. Returns whether one
/// began.
pub fn owed(ctx: &mut Ctx) -> bool {
    begin(ctx, |_| true)
}

/// `owed` for the sign-ins that opened during today's game day, the only ones that can begin
/// while the player is online (an update restarts the server). It reads records only on a day
/// one opened, so it runs after every request.
pub fn opened_online(ctx: &mut Ctx) -> bool {
    let day_start = Period::Day.start(ctx);
    begin(ctx, |s| s.opens.is_some_and(|t| t > day_start))
}

/// Day 1 of the running sign-ins `which` picks that the player has not begun, once today's login
/// was counted.
fn begin(ctx: &mut Ctx, which: impl Fn(&SignIn) -> bool) -> bool {
    let (shared, now) = (ctx.shared, unix_now());
    let mut picked = (shared.data.sign_ins.open_at(now))
        .filter(|s| which(s))
        .peekable();
    if picked.peek().is_none() || ctx.player.counter(COUNTED_DAY) != periods::today(ctx) {
        return false; // Today's login, when it is counted, counts every one of them
    }
    let new: Vec<&SignIn> = picked
        .filter(|s| state(ctx.player, s).init_time == 0)
        .collect();
    for s in &new {
        count_day(ctx, s, now);
    }
    if !new.is_empty() {
        log!(
            shared.log,
            "sign-in-begun",
            player = ctx.player.id(),
            sign_ins = new.iter().map(|s| s.activity).collect::<Vec<_>>()
        );
    }
    !new.is_empty()
}

fn count_day(ctx: &mut Ctx, s: &SignIn, now: i64) {
    let mut st = state(ctx.player, s);
    if st.init_time == 0 {
        st.init_time = now;
    }
    st.login_day += 1;
    save(ctx, &st);
}

fn save(ctx: &mut Ctx, st: &pb::PlayerActivitySignIn) {
    // The times come from the table each time.
    let kept = pb::PlayerActivitySignIn {
        open_time: 0,
        close_time: 0,
        ..*st
    };
    (ctx.player).put_record(
        System::Activities,
        SIGN_IN,
        st.activity_id.into(),
        &kept,
        &mut ctx.uow,
    );
}

pub fn sign_in(ctx: &mut Ctx, req: pb::ActivitySignInReq) -> HandlerResult {
    // One that opened since the last request begins before the claim is judged, and the client
    // is told whatever the answer.
    let begun = opened_online(ctx);
    let claimed = claim(ctx, req);
    if begun {
        let notice = data_notice(ctx);
        ctx.notify(&notice);
    }
    claimed
}

fn claim(ctx: &mut Ctx, req: pb::ActivitySignInReq) -> HandlerResult {
    let (id, day) = (req.activity_id, req.day);
    let Some(s) = (ctx.data().sign_ins.get(id))
        .filter(|s| s.open_at(unix_now()))
        .cloned()
    else {
        return refuse(Status::Fail, format!("no sign-in {id} running"));
    };
    let Some(items) = s.days.get(&day) else {
        return refuse(Status::Fail, format!("sign-in {id} has no day {day}"));
    };
    let mut st = state(ctx.player, &s);
    let bit = 1u32 << day; // A day of the table: 1 to 14
    ensure!(
        st.reward_id & bit == 0,
        Status::RepeatGetReward,
        "day {day} of sign-in {id} was claimed"
    );
    ensure!(
        day <= st.login_day,
        Status::RepeatGetReward,
        "day {day} of sign-in {id} not reached (login day {})",
        st.login_day
    );
    let rewards = inventory::grant(ctx, items)?;
    st.reward_id |= bit;
    save(ctx, &st);
    ctx.reply(&pb::ActivitySignInRsp {
        status: Status::Ok as i32,
        day,
        reward_id: st.reward_id,
        rewards,
    });
    Ok(())
}
