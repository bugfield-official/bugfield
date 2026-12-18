//! Small player actions others see.
//!
//!   SceneInterActionPlayStatusReq -> SceneInterActionPlayStatusNotice (the status, add or
//!                                    remove, whose) to the player and everyone shown them, then
//!                                    OK (sitting on furniture, the recruit animation).
//!                                    Kept statuses are not shown to players arriving later yet.

use super::{Ctx, HandlerResult};
use crate::proto::{MsgId, Status, pb};

/// Tell the player and everyone shown them; the player alone when in no channel (a dungeon).
fn tell_watchers<T: MsgId>(ctx: &mut Ctx, msg: &T) {
    if !ctx.world.tell_watchers(ctx.player.id(), msg) {
        ctx.notify(msg);
    }
}

pub fn interaction_status(ctx: &mut Ctx, req: pb::SceneInterActionPlayStatusReq) -> HandlerResult {
    let notice = pb::SceneInterActionPlayStatusNotice {
        status: Status::Ok as i32,
        action_status: req.action_status,
        push_type: req.push_type,
        player_id: ctx.player.id(),
    };
    tell_watchers(ctx, &notice);
    ctx.reply(&pb::SceneInterActionPlayStatusRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}
