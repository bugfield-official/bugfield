//! Dice, thrown with the dice emote (action THROW). The client rolls; a player has one die lying
//! at a time.
//!
//!   ThrowDiceReq{diceId, position, pips} -> OK: one of the emote's items is used up and the die
//!     lies where it was thrown. When others' dice lie within DiceDetectionRadius of it, the
//!     players whose dice these are get ThrowDiceResultNotice{zoneResultLst: these dice}: the
//!     most pips win, the same most pips draw, fewer lose.
//!   ThrowDiceReq{diceId, position} (no pips) -> OK: the die is taken away.
//!
//! A die goes with its player when they leave the channel (world::World::leave).
//!
//! Refused: more pips than a die has or no position BAD_REQ; outside a scene channel
//! PLAYER_NOT_IN_CHANNEL; none of the item ITEM_NOT_ENOUGH.

use super::world::Die;
use super::{Ctx, HandlerResult, inventory, refuse};
use crate::ensure;
use crate::proto::pb::throw_dice_result::DiceWonResult;
use crate::proto::{Status, pb};

/// The dice emote's action.
const THROW: u32 = 1004;
/// The most pips a die shows.
const MOST_PIPS: u32 = 6;
/// Centimetres (the protocol's positions) to a metre (the tables' radii).
const CM: i64 = 100;

pub fn throw(ctx: &mut Ctx, req: pb::ThrowDiceReq) -> HandlerResult {
    let me = ctx.player.id();
    if req.pips == 0 {
        ctx.world.take_die(me, req.dice_id);
        reply_ok(ctx);
        return Ok(());
    }
    ensure!(
        req.pips <= MOST_PIPS,
        Status::BadReq,
        "a die with {} pips",
        req.pips
    );
    let Some(pos) = req.position else {
        return refuse(Status::BadReq, "no position");
    };
    let Some(channel) = ctx.world.location(me) else {
        return refuse(Status::PlayerNotInChannel, "dice outside a scene channel");
    };
    if let Some(cost) = (ctx.data().actions.rule(THROW)).and_then(|r| r.need_item) {
        inventory::spend(ctx, &[cost])?;
    }
    let die = Die {
        id: req.dice_id,
        pos: (pos.x, pos.y, pos.z),
        pips: req.pips,
    };
    ctx.world.lay_die(me, die);
    reply_ok(ctx);

    let metres = (ctx.data().items.global_number("DiceDetectionRadius")).unwrap_or(10);
    let mut together = ctx.world.dice_near(me, metres * CM);
    if together.len() > 1 {
        judge(&mut together);
        let players: Vec<u32> = together.iter().map(|d| d.player_id).collect();
        let notice = pb::ThrowDiceResultNotice {
            status: Status::Ok as i32,
            zone_result_lst: vec![pb::ThrowDiceResultListByZone {
                result_lst: together,
            }],
        };
        ctx.world.tell_some(channel, &players, &notice);
    }
    Ok(())
}

fn reply_ok(ctx: &mut Ctx) {
    ctx.reply(&pb::ThrowDiceRsp {
        status: Status::Ok as i32,
    });
}

/// Who won among these dice.
fn judge(dice: &mut [pb::ThrowDiceResult]) {
    let most = dice.iter().map(|d| d.pips).max().unwrap_or_default();
    let alone = dice.iter().filter(|d| d.pips == most).count() == 1;
    for die in dice {
        let result = match die.pips == most {
            true if alone => DiceWonResult::Win,
            true => DiceWonResult::Draw,
            false => DiceWonResult::Loss,
        };
        die.won_result = result as i32;
    }
}
