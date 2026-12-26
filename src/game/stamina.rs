//! Vitality (item 10, spent on quick obtaining) and energy (item 11): recovery and buying.
//!
//! Both are capped by the player's level (Level.json PlayerLevel: stamina 120-150, energy
//! 600-800), not by GlobalConfig's Player_{Vitality,Energy}_Max_Count (100 / 600). Potions and
//! buying may take either above its cap, and a player above it keeps what they have.
//!
//! A new player has their level's cap of vitality (the first login, vitality_at still 0). Below
//! the cap 1 recovers every Player_Recover_Vitality_Second (600 s): what came while away is in
//! the bag at login, and online each one is told in the second it comes, as two PackNotices, the
//! one recovered and then the new total (`recover_due`). The clock starts when vitality is spent.
//! Energy fully recovers once a game day (the game's text: "Each craft consumes Energy (Energy
//! fully recovers daily at 20:00 UTC)", and the same for fishing): raised to its cap the first
//! time it is looked at or spent that day (main data, PlayerEnergyInfoReq, a fishing cast, any
//! spending of it). Above its cap it stays as it is.
//!
//! Buying: the day's n-th buy costs and gives as Player_{Vitality,Energy}_Buy_Times[n]
//! ("item:cost:gain"), days starting at 04:00 server time (game::periods).
//!
//!   PlayerVitalityReq    -> {vitalityBuyNum: today's buys, items: what recovered}
//!   PlayerVitalityBuyReq -> {vitalityBuyNum, items}; VITALITY_FULL at or above the cap,
//!                           VITALITY_BUY_NUM_LIMIT after the day's last price
//!   PlayerEnergyInfoReq  -> {energyBuyNum, energyItem: the energy held}
//!   PlayerEnergyBuyReq   -> {energyBuyNum, items}; EnergyBuyTimesLimit likewise
//!
//! Counters: vitality_at (last recovery tick, unix s; 0: never logged in), vitality_day /
//! vitality_buys,
//! energy_day / energy_buys, energy_refilled (the start of the day energy was last refilled).

use super::periods::{Period, PeriodCount};
use super::{Ctx, Game, HandlerResult, inventory, quests, refuse};
use crate::ensure;
use crate::log::unix_now;
use crate::proto::{Status, pb};

pub const VITALITY: u32 = 10;
pub const ENERGY: u32 = 11;
/// Counter: the last recovery tick of vitality.
const RECOVERED_AT: &str = "vitality_at";
/// Counter: the start of the game day energy was last refilled.
const ENERGY_REFILLED: &str = "energy_refilled";
/// Today's buys of each.
const VITALITY_BUYS: PeriodCount = PeriodCount {
    count: "vitality_buys",
    since: "vitality_day",
    every: Period::Day,
};
const ENERGY_BUYS: PeriodCount = PeriodCount {
    count: "energy_buys",
    since: "energy_day",
    every: Period::Day,
};

/// The player's (stamina, energy) caps at their level.
fn caps(ctx: &Ctx) -> (i64, i64) {
    ctx.data().items.level_caps(ctx.player.row.level)
}

fn global(ctx: &Ctx, key: &str, or: i64) -> i64 {
    ctx.data().items.global_number(key).unwrap_or(or)
}

/// Add the vitality recovered since the last tick, for a new player all of it. Returns what was
/// added, for a reply.
pub fn recover(ctx: &mut Ctx) -> Vec<pb::ItemDetail> {
    let now = unix_now();
    let every = global(ctx, "Player_Recover_Vitality_Second", 600).max(1);
    let short = caps(ctx).0 - ctx.player.count(VITALITY);
    let last = ctx.player.counter(RECOVERED_AT);
    let ticks = if last == 0 {
        short
    } else {
        (now - last) / every
    };
    let gain = ticks.min(short).max(0);
    let at = if gain >= short {
        now // At the cap: the clock starts when some is spent.
    } else {
        last + ticks.max(0) * every
    };
    if at != last {
        ctx.player.set_counter(RECOVERED_AT, at, &mut ctx.uow);
    }
    ctx.session.vitality_due = Some(at + every);
    if gain == 0 {
        return vec![];
    }
    inventory::grant(ctx, &[(VITALITY, gain)]).unwrap_or_default()
}

/// Each round: the players online whose next vitality has come, told as the game tells it.
pub fn recover_due(game: &mut Game) {
    let now = unix_now();
    let due: Vec<_> = (game.sessions.iter())
        .filter(|(_, s)| s.vitality_due.is_some_and(|at| at <= now))
        .map(|(id, _)| *id)
        .collect();
    for sid in due {
        game.with_ctx(sid, None, |ctx| {
            ctx.request = "VitalityRecovery";
            let items = recover(ctx);
            if !items.is_empty() {
                ctx.notify(&pb::PackNotice {
                    status: Status::Ok as i32,
                    items,
                    ..Default::default()
                });
            }
        });
    }
}

/// Energy back to full, once a game day (a player above the cap keeps theirs).
pub fn refill_energy(ctx: &mut Ctx) -> HandlerResult {
    let today = Period::Day.start(ctx);
    if ctx.player.counter(ENERGY_REFILLED) == today {
        return Ok(());
    }
    ctx.player.set_counter(ENERGY_REFILLED, today, &mut ctx.uow);
    let short = caps(ctx).1 - ctx.player.count(ENERGY);
    if short > 0 {
        inventory::grant(ctx, &[(ENERGY, short)])?;
    }
    Ok(())
}

/// Energy given back by a life skill: no more than there is room for below the cap.
pub fn restore_energy(ctx: &mut Ctx, n: i64) -> HandlerResult {
    let gain = n.min(caps(ctx).1 - ctx.player.count(ENERGY));
    if gain > 0 {
        inventory::grant(ctx, &[(ENERGY, gain)])?;
    }
    Ok(())
}

/// The n-th buy's price from a GlobalConfig list of "item:cost:gain".
fn price(ctx: &Ctx, key: &str, n: i64) -> Option<(u32, i64, i64)> {
    let list = ctx.data().items.globals.get(key)?;
    let mut parts = list.get(usize::try_from(n).ok()?)?.split(':');
    let mut num = || parts.next()?.trim().parse::<i64>().ok();
    Some((u32::try_from(num()?).ok()?, num()?, num()?))
}

/// Buy once: the price spent, the gain given; returns (buys today, what was given).
fn buy(
    ctx: &mut Ctx,
    key: &str,
    item: u32,
    buys: &PeriodCount,
    no_more: Status,
) -> Result<(u32, Vec<pb::ItemDetail>), super::Refused> {
    let n = buys.get(ctx);
    let Some((currency, cost, gain)) = price(ctx, key, n) else {
        return refuse(no_more, format!("{key}: {n} buys today"));
    };
    inventory::spend(ctx, &[(currency, cost)])?;
    let items = inventory::grant(ctx, &[(item, gain)])?;
    quests::on(ctx, quests::Event::Restored(item));
    Ok((buys.add(ctx, 1) as u32, items))
}

pub fn vitality(ctx: &mut Ctx, _req: pb::PlayerVitalityReq) -> HandlerResult {
    let items = recover(ctx);
    let n = VITALITY_BUYS.get(ctx);
    ctx.reply(&pb::PlayerVitalityRsp {
        status: Status::Ok as i32,
        vitality_buy_num: n as u32,
        items,
    });
    Ok(())
}

pub fn buy_vitality(ctx: &mut Ctx, _req: pb::PlayerVitalityBuyReq) -> HandlerResult {
    recover(ctx);
    let max = caps(ctx).0;
    ensure!(
        ctx.player.count(VITALITY) < max,
        Status::VitalityFull,
        "vitality is full"
    );
    let (key, limit) = ("Player_Vitality_Buy_Times", Status::VitalityBuyNumLimit);
    let (n, items) = buy(ctx, key, VITALITY, &VITALITY_BUYS, limit)?;
    ctx.reply(&pb::PlayerVitalityBuyRsp {
        status: Status::Ok as i32,
        vitality_buy_num: n,
        items,
    });
    Ok(())
}

pub fn energy_info(ctx: &mut Ctx, _req: pb::PlayerEnergyInfoReq) -> HandlerResult {
    refill_energy(ctx)?;
    let n = ENERGY_BUYS.get(ctx);
    let held = ctx.player.count(ENERGY);
    let tag = ctx.data().items.tag(ENERGY).unwrap_or_default();
    ctx.reply(&pb::PlayerEnergyInfoRsp {
        status: Status::Ok as i32,
        energy_buy_num: n as u32,
        energy_item: Some(inventory::detail(inventory::stack_info(ENERGY, tag, held))),
    });
    Ok(())
}

pub fn buy_energy(ctx: &mut Ctx, _req: pb::PlayerEnergyBuyReq) -> HandlerResult {
    let (key, limit) = ("Player_Energy_Buy_Times", Status::EnergyBuyTimesLimit);
    let (n, items) = buy(ctx, key, ENERGY, &ENERGY_BUYS, limit)?;
    ctx.reply(&pb::PlayerEnergyBuyRsp {
        status: Status::Ok as i32,
        energy_buy_num: n,
        items,
    });
    Ok(())
}
