//! The Laplace tree's abilities (gamedata::abilities): each is opened by its item and raised
//! with Stein Crystals, which come from crystals picked up in the fields. Each level raises the
//! player's stats on the client (attack, HP, crit, ultimate energy at battle start, ...).
//!
//!   PlayerAbilityListReq -> every ability whose item the player holds, with its level (0 until
//!     raised).
//!   PlayerAbilityLevelUpReq{abilityId} -> {the ability at its new level, items: the level's
//!     item}, the level's cost spent. Refused: an ability not open (or none named)
//!     ABILITY_NOT_UNLOCK, at its last level ABILITY_LEVEL_LIMIT, too few Stein Crystals
//!     ITEM_NOT_ENOUGH.
//!   PlayerAbilityUnlockNotice{abilityId} when an item gained opens an ability (`opened`).
//!
//! Stein Crystals: one for every crystal picked up (game::collection). At login a player gets
//! those still owed for crystals found before that rule (`pay_crystals`), so that the crystals
//! found equal the Stein Crystals held plus those the abilities' levels cost.

use super::{Ctx, HandlerResult, PlayerState, inventory, quests, refuse};
use crate::gamedata::abilities::{Ability, STEIN_CRYSTAL};
use crate::log;
use crate::proto::{Status, pb};
use crate::store::System;

const LEVELS: i64 = 0;

/// The level the player raised an ability to (0 if never).
fn level(p: &PlayerState, id: u32) -> u32 {
    p.record::<pb::PlayerAbility>(System::Abilities, LEVELS, id.into())
        .map_or(0, |a| a.level)
}

/// The ability, if the player holds the item that opens it.
fn open<'a>(ctx: &'a Ctx, id: u32) -> Option<&'a Ability> {
    (ctx.data().abilities.get(id)).filter(|a| ctx.player.count(a.opener) > 0)
}

pub fn list(ctx: &mut Ctx, _req: pb::PlayerAbilityListReq) -> HandlerResult {
    let mut ability_list: Vec<pb::PlayerAbility> = (ctx.data().abilities.all())
        .filter(|a| ctx.player.count(a.opener) > 0)
        .map(|a| pb::PlayerAbility {
            ability_id: a.id,
            level: level(ctx.player, a.id),
        })
        .collect();
    ability_list.sort_by_key(|a| a.ability_id);
    ctx.reply(&pb::PlayerAbilityListRsp {
        status: Status::Ok as i32,
        ability_list,
    });
    Ok(())
}

pub fn level_up(ctx: &mut Ctx, req: pb::PlayerAbilityLevelUpReq) -> HandlerResult {
    let id = req.ability_id;
    let Some(ability) = open(ctx, id).cloned() else {
        return refuse(
            Status::AbilityNotUnlock,
            format!("ability {id} is not open"),
        );
    };
    let now = level(ctx.player, id);
    let Some(next) = ability.levels.get(now as usize) else {
        return refuse(
            Status::AbilityLevelLimit,
            format!("ability {id} is at its last level, {now}"),
        );
    };
    inventory::spend(ctx, &[next.cost])?;
    let items = inventory::grant(ctx, &[(next.gives, 1)])?;
    let raised = pb::PlayerAbility {
        ability_id: id,
        level: now + 1,
    };
    ctx.player
        .put_record(System::Abilities, LEVELS, id.into(), &raised, &mut ctx.uow);
    ctx.reply(&pb::PlayerAbilityLevelUpRsp {
        status: Status::Ok as i32,
        ability: Some(raised),
        items,
    });
    quests::on(ctx, quests::Event::AbilityUp);
    Ok(())
}

/// Items just gained: tell the client of each ability one of them opened (its item's first).
pub fn opened(ctx: &mut Ctx, gains: &[(u32, i64)]) {
    let ids: Vec<u32> = (gains.iter())
        .filter(|&&(item, n)| ctx.player.count(item) == n)
        .filter_map(|&(item, _)| ctx.data().abilities.opened_by(item))
        .map(|a| a.id)
        .collect();
    for ability_id in ids {
        ctx.notify(&pb::PlayerAbilityUnlockNotice {
            status: Status::Ok as i32,
            ability_id,
        });
    }
}

/// At login: the Stein Crystals a player is owed for crystals found before pickups paid them
/// (crystals found less those held and those the abilities' levels cost).
pub fn pay_crystals(ctx: &mut Ctx) -> HandlerResult {
    let found = ctx.player.crystals_found() as i64;
    let spent: i64 = (ctx.data().abilities.all())
        .map(|a| a.spent(level(ctx.player, a.id), STEIN_CRYSTAL))
        .sum();
    let owed = found - ctx.player.count(STEIN_CRYSTAL) - spent;
    if owed > 0 {
        inventory::grant(ctx, &[(STEIN_CRYSTAL, owed)])?;
        log!(
            ctx.shared.log,
            "crystals-paid",
            player = ctx.player.id(),
            found = found,
            paid = owed
        );
    }
    Ok(())
}
