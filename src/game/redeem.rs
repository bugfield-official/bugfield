//! Redeem codes ("Redeem Code" in the settings): an operator makes a code, each player can use it
//! once, and what it gives goes into the bag (store::redeem).
//!
//!   UseRedemptionCodeReq{code} -> {code, rewards: what was given}, then the bag's PackNotice.
//!     Capitals count, spaces around the code do not.  When the player is gone by then, or the
//!     items cannot be given (REDEMPTION_CODE_FAIL), the code is theirs to use again.
//!   Refused, with the code as it was sent: no such code, or one switched off, not started or
//!     ended REDEMPTION_CODE_NOT_EXIST; one the player used before REDEMPTION_CODE_USED; one that
//!     as many players had as it is for REDEMPTION_CODE_NUM_IS_MAX; any code after WRONG_TRIES
//!     codes that do not exist within TRIES_WITHIN, until the first of them is that old,
//!     REDEMPTION_CODE_FAIL.

use std::time::{Duration, Instant};

use super::{Ctx, Game, HandlerResult, Refused, inventory, mail};
use crate::auth::rules::Limiter;
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb;
use crate::store::{Redeemed, StoreError};

/// A player can be wrong this many times ...
pub const WRONG_TRIES: usize = 10;
/// ... within this time.
pub const TRIES_WITHIN: Duration = Duration::from_secs(3600);

/// What counts the players' wrong codes.
pub fn limiter() -> Limiter {
    Limiter::new(WRONG_TRIES, TRIES_WITHIN)
}

pub fn redeem(ctx: &mut Ctx, req: pb::UseRedemptionCodeReq) -> HandlerResult {
    let (player, at) = (ctx.player.id(), Instant::now());
    // Counted before the answer is known, so that codes sent together are counted too.
    if !ctx.shared.redeem_try(player, at) {
        refuse(
            ctx,
            req.code,
            Refused::new(Status::RedemptionCodeFail, "too many wrong codes"),
        );
        return Ok(());
    }
    let (store, sid, pkt) = (ctx.shared.store.clone(), ctx.session.id, ctx.pkt);
    let (code, undo) = (req.code.trim().to_string(), store.clone());
    let used = code.clone();
    ctx.defer(
        async move {
            store
                .call(move |db| db.transaction(|db| db.redeem(&code, player, unix_now())))
                .await
        },
        move |game: &mut Game, result| {
            if !matches!(result, Ok(Redeemed::Invalid(_))) {
                game.shared.redeem_try_was_right(player, at);
            }
            let noted = matches!(result, Ok(Redeemed::Given { .. }));
            let given = game.with_ctx(sid, pkt, |ctx| answer(ctx, req.code, result));
            if noted && given != Some(true) {
                game.defer(
                    async move { undo.call(move |db| db.unredeem(&used, player)).await },
                    move |game, undone| {
                        if let Err(e) = undone {
                            log!(
                                game.shared.log,
                                "store-error",
                                player = player,
                                why = e.to_string()
                            );
                        }
                    },
                );
            }
        },
    );
    Ok(())
}

/// Gives what the code holds and answers; true when the player has it.
fn answer(ctx: &mut Ctx, code: String, result: Result<Redeemed, StoreError>) -> bool {
    ctx.request = "UseRedemptionCodeReq";
    let why = match result {
        Ok(Redeemed::Given { items }) => {
            let items: Vec<(u32, i64)> = mail::items_of(&items).collect();
            match inventory::grant(ctx, &items) {
                Ok(rewards) => {
                    log!(
                        ctx.shared.log,
                        "code-redeemed",
                        player = ctx.player.id(),
                        code = code
                    );
                    ctx.reply(&pb::UseRedemptionCodeRsp {
                        status: Status::Ok as i32,
                        code,
                        rewards,
                    });
                    return true;
                }
                Err(e) => Refused::new(Status::RedemptionCodeFail, e.why),
            }
        }
        Ok(Redeemed::Invalid(why)) => Refused::new(Status::RedemptionCodeNotExist, why),
        Ok(Redeemed::Used) => Refused::new(Status::RedemptionCodeUsed, "used before"),
        Ok(Redeemed::UsedUp) => Refused::new(Status::RedemptionCodeNumIsMax, "used up"),
        Err(e) => Refused::new(Status::RedemptionCodeFail, e.to_string()),
    };
    refuse(ctx, code, why);
    false
}

fn refuse(ctx: &mut Ctx, code: String, why: Refused) {
    ctx.refused("UseRedemptionCodeReq", why, |status| {
        pb::UseRedemptionCodeRsp {
            status,
            code,
            rewards: vec![],
        }
    });
}
