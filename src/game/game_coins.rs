//! Game Coins (item 117, gamedata::game_hall::Coins): what starting a Game Hall game costs its
//! leader (game::game_hall).
//!
//! A player first looked at gets GameCoinIni (6). Below GameCoinMax (6) they get one back at
//! every GameCoinTimeRecover (3 h) mark of a fixed server-time clock (00:00, 03:00, ... 21:00),
//! none while full. Coins come back when looked at, with no notice of their own: at login, a
//! call-in, a start, a purchase.
//!
//!   BuyGameCoinReq{buy_count} -> {item_details: the coins bought}: each costs GameCoinBuy
//!     ([Starstone, 5, 1]: 5 Starstones, Rhombites making up what Starstones lack); up to the
//!     cap, BAD_REQ past it.
//!
//! Counter: game_coin_at (when coins were last looked at, unix s).

use super::{Ctx, HandlerResult, inventory, refuse};
use crate::log::unix_now;
use crate::proto::{Status, pb};
use crate::{ensure, log};

const LOOKED_AT: &str = "game_coin_at";

/// The coins the player is owed since they were last looked at (the first look: the starting
/// coins), added to their bag.
pub fn refill(ctx: &mut Ctx) {
    let Some(c) = ctx.data().game_hall.coins.clone() else {
        return;
    };
    let now = unix_now();
    let have = ctx.player.count(c.item);
    let at = ctx.player.counter(LOOKED_AT);
    ctx.player.set_counter(LOOKED_AT, now, &mut ctx.uow);
    let owed = if at == 0 {
        c.start - have
    } else {
        let tz = i64::from(ctx.shared.settings.time_zone);
        let marks = |t: i64| (t + tz).div_euclid(c.every_s.max(1));
        (marks(now) - marks(at)).min(c.max - have)
    };
    if owed > 0
        && let Err(r) = inventory::grant(ctx, &[(c.item, owed)])
    {
        log!(
            ctx.shared.log,
            "game-coins-error",
            player = ctx.player.id(),
            why = r.why
        );
    }
}

pub fn buy(ctx: &mut Ctx, req: pb::BuyGameCoinReq) -> HandlerResult {
    let Some(c) = ctx.data().game_hall.coins.clone() else {
        return refuse(Status::ModuleClose, "no Game Coins in the tables");
    };
    let Some((currency, price)) = c.price else {
        return refuse(Status::ModuleClose, "no GameCoinBuy price");
    };
    let n = i64::from(req.buy_count);
    ensure!(n > 0, Status::BadReq, "buy {n}");
    refill(ctx);
    let have = ctx.player.count(c.item);
    ensure!(
        have + n <= c.max,
        Status::BadReq,
        "{have} + {n} coins, at most {}",
        c.max
    );
    let cost = inventory::payment(ctx, currency, price * n);
    inventory::spend(ctx, &cost)?;
    let item_details = inventory::grant(ctx, &[(c.item, n)])?;
    ctx.reply(&pb::BuyGameCoinRsp {
        status: Status::Ok as i32,
        item_details,
    });
    Ok(())
}
