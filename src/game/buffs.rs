//! Timed buffs: what eating a food gives (BuffSystemType LIFE), and the GLOBAL ones the server
//! gives (the luck near an SSR pull, game::gacha_news).
//!
//!   eating (ItemUseReq on a food, game::items) -> one food used, its buff (gamedata::buffs) until
//!     now + its seconds; the player and everyone who sees them told ADD_FOOD_BUFF {foodBuffIds:
//!     [buff]}, the player PlayerBuffNotice {[LIFE: [{buffId, endTime}]]}; EatFood quest goals
//!     move. The same food again while it lasts starts its time over (one buff, end = now +
//!     seconds); different foods stack.
//!   at the end time: REMOVE_FOOD_BUFF {foodBuffIds: [buff]} to the player and those who see
//!     them, nothing else.
//!   main data: player_buffs, LIFE and GLOBAL each listed even when empty; other players
//!     see the food buffs on the card (ScenePlayer foodBuffIds).
//! The buff's notices come before the bag's (sent in the handler, the bag's after it), and the
//! scene notice, which goes out through the world, can come before the reply.
//! A GLOBAL buff given (`give_global`, with its end: the luck buff starts over, a potion adds
//! to what is left) sends ADD_GOLBAL_BUFF {globalBuffIds: [buff]} to the player and those who
//! see them, then PlayerBuffNotice {[GLOBAL: [{buffId, endTime}]]}; it shows on the card as
//! globalBuffIds, and at its end REMOVE_GOLBAL_BUFF goes out. When Soul of Cross-dressing or
//! Roseheart ends, the pieces it allowed come off (game::outfit).
//! Not built: global buffs 1001/1002, and what a buff does on the server side (the client
//! applies the effects it knows).

use super::{Ctx, Game, HandlerResult, crafting, inventory, outfit, quests, refuse, scene};
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, SceneActionType, player_buff::BuffSystemType};
use crate::store::System;

const LIFE: i64 = BuffSystemType::Life as i64;
const GLOBAL: i64 = BuffSystemType::Global as i64;

/// The player's buffs of one kind that have not ended.
fn active(ctx: &Ctx, kind: i64) -> Vec<pb::Buff> {
    let now = unix_now();
    let mut buffs: Vec<pb::Buff> = ctx.player.records(System::Buffs, kind);
    buffs.retain(|b| b.end_time > now);
    buffs.sort_by_key(|b| b.buff_id);
    buffs
}

/// Main data's player_buffs: life and global, each listed even when empty.
pub fn main_data(ctx: &Ctx) -> Vec<pb::PlayerBuff> {
    [BuffSystemType::Life, BuffSystemType::Global]
        .into_iter()
        .map(|t| pb::PlayerBuff {
            system_type: t as i32,
            buff_lst: active(ctx, t as i64),
        })
        .collect()
}

/// The food buffs others see on the player's card.
pub fn food_buff_ids(ctx: &Ctx) -> Vec<u32> {
    active(ctx, LIFE).iter().map(|b| b.buff_id).collect()
}

/// The global buffs others see on the player's card.
pub fn global_buff_ids(ctx: &Ctx) -> Vec<u32> {
    active(ctx, GLOBAL).iter().map(|b| b.buff_id).collect()
}

/// When the player's global buff ends, if they have it now.
pub fn global_end(ctx: &Ctx, buff_id: u32) -> Option<i64> {
    (active(ctx, GLOBAL).iter())
        .find(|b| b.buff_id == buff_id)
        .map(|b| b.end_time)
}

/// Whether the player has this global buff now.
pub fn has_global(ctx: &Ctx, buff_id: u32) -> bool {
    global_end(ctx, buff_id).is_some()
}

/// A global buff until `end_time` (one the player has is moved to it).
pub fn give_global(ctx: &mut Ctx, buff_id: u32, end_time: i64) {
    let buff = pb::Buff { buff_id, end_time };
    ctx.player
        .put_record(System::Buffs, GLOBAL, buff_id.into(), &buff, &mut ctx.uow);
    schedule(ctx);
    let changed = pb::ScenePlayer {
        global_buff_ids: vec![buff_id],
        ..Default::default()
    };
    scene::announce_change(ctx, SceneActionType::AddGolbalBuff, changed);
    ctx.notify(&pb::PlayerBuffNotice {
        status: Status::Ok as i32,
        player_buffs: vec![pb::PlayerBuff {
            system_type: BuffSystemType::Global as i32,
            buff_lst: vec![buff],
        }],
    });
}

/// Eat one of a food: its buff from now (refused CFG_NOT_FOUND if it is no food).
pub fn eat(ctx: &mut Ctx, food: u32) -> HandlerResult {
    let Some(f) = ctx.data().foods.buff(food) else {
        return refuse(Status::CfgNotFound, format!("{food} is no food"));
    };
    inventory::spend(ctx, &[(food, 1)])?;
    let buff = pb::Buff {
        buff_id: f.buff_id,
        end_time: unix_now() + crafting::food_time(ctx, f.seconds),
    };
    ctx.player
        .put_record(System::Buffs, LIFE, f.buff_id.into(), &buff, &mut ctx.uow);
    schedule(ctx);
    quests::on(ctx, quests::Event::EatFood(food));
    announce_food(ctx, SceneActionType::AddFoodBuff, vec![f.buff_id]);
    ctx.notify(&pb::PlayerBuffNotice {
        status: Status::Ok as i32,
        player_buffs: vec![pb::PlayerBuff {
            system_type: BuffSystemType::Life as i32,
            buff_lst: vec![buff],
        }],
    });
    Ok(())
}

fn announce_food(ctx: &mut Ctx, t: SceneActionType, food_buff_ids: Vec<u32>) {
    let changed = pb::ScenePlayer {
        food_buff_ids,
        ..Default::default()
    };
    scene::announce_change(ctx, t, changed);
}

/// When the player's next buff ends (for `end_due`).
fn schedule(ctx: &mut Ctx) {
    let ends = [LIFE, GLOBAL]
        .into_iter()
        .flat_map(|kind| ctx.player.records::<pb::Buff>(System::Buffs, kind));
    ctx.session.buff_due = ends.map(|b| b.end_time).min();
}

/// Removes the player's buffs of one kind that have ended; returns their ids.
fn take_ended(ctx: &mut Ctx, kind: i64) -> Vec<u32> {
    let now = unix_now();
    let ended: Vec<u32> = (ctx.player.records::<pb::Buff>(System::Buffs, kind).iter())
        .filter(|b| b.end_time <= now)
        .map(|b| b.buff_id)
        .collect();
    for &id in &ended {
        ctx.player
            .delete_record(System::Buffs, kind, id.into(), &mut ctx.uow);
    }
    ended
}

/// Ended buffs gone: at login quietly, while online told as REMOVE_FOOD_BUFF /
/// REMOVE_GOLBAL_BUFF; the outfit pieces an ended buff allowed come off.
pub fn end(ctx: &mut Ctx, tell: bool) {
    let foods = take_ended(ctx, LIFE);
    let globals = take_ended(ctx, GLOBAL);
    let pieces_closed = globals.iter().any(|&b| outfit::opens_pieces(b));
    schedule(ctx);
    if tell && !foods.is_empty() {
        announce_food(ctx, SceneActionType::RemoveFoodBuff, foods);
    }
    if tell && !globals.is_empty() {
        let changed = pb::ScenePlayer {
            global_buff_ids: globals,
            ..Default::default()
        };
        scene::announce_change(ctx, SceneActionType::RemoveGolbalBuff, changed);
    }
    if pieces_closed {
        outfit::take_off_closed(ctx, tell);
    }
}

/// Each round: the players whose buff time is up.
pub fn end_due(game: &mut Game) {
    let now = unix_now();
    let due: Vec<_> = (game.sessions.iter())
        .filter(|(_, s)| s.buff_due.is_some_and(|end| end <= now))
        .map(|(id, _)| *id)
        .collect();
    for sid in due {
        game.with_ctx(sid, None, |ctx| {
            ctx.request = "BuffEnd";
            end(ctx, true);
        });
    }
}
