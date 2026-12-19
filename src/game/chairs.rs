//! Sitting on chairs: the scene's own (positive ids, from the client's scene config) and plaza
//! furniture (minus the furniture id), in any channel: fields, public plazas, others' plazas.
//!
//!   SceneSitChairReq{chairId, seatId, isSit} -> SceneSitChairRsp{playerId, chairId, seatId, isSit}
//!     as the reply, and the same message to everyone else shown the player; players arriving
//!     later are told who sits where in SceneData.chairInfoList (world::World::chairs).
//!   Sitting down: CHAIR_LOOP on the seat the player already has, PLAYER_SIT_OTHER_CHAIR while
//!     on another or in a vehicle (game::vehicles), CHAIR_SEAT_TAKEN when another player or a
//!     placed character has it.
//!   Standing up frees the player's seat (OK even when not seated: the client sends it twice);
//!     leaving the channel frees it too (the others see the LEAVE).
//!
//! Not checked: that the chair exists. PLAYER_CHAIR_REMOVED (furniture taken away under a
//! sitter) waits for decorating.

use super::{Ctx, HandlerResult, refuse};
use crate::proto::{Status, pb};

pub fn sit(ctx: &mut Ctx, req: pb::SceneSitChairReq) -> HandlerResult {
    let me = ctx.player.id();
    let seat = (req.chair_id, req.seat_id);
    let Some(key) = ctx.world.location(me) else {
        return refuse(
            Status::PlayerNotInChannel,
            "sitting outside a scene channel",
        );
    };
    let changed = if req.is_sit {
        match ctx.world.seat_of(me) {
            Some(s) if s == seat => {
                return refuse(Status::ChairLoop, format!("already on seat {seat:?}"));
            }
            Some(s) => {
                return refuse(Status::PlayerSitOtherChair, format!("sitting on {s:?}"));
            }
            None => {}
        }
        if let Some(ride) = ctx.world.ride_of(me) {
            return refuse(Status::PlayerSitOtherChair, format!("riding on {ride:?}"));
        }
        if ctx.world.seat_taken(key, seat) {
            return refuse(Status::ChairSeatTaken, format!("seat {seat:?} is taken"));
        }
        ctx.world.sit(me, seat)
    } else {
        ctx.world.stand(me).is_some()
    };
    let rsp = pb::SceneSitChairRsp {
        status: Status::Ok as i32,
        player_id: me,
        chair_id: req.chair_id,
        seat_id: req.seat_id,
        is_sit: req.is_sit,
    };
    if changed {
        ctx.world.tell_others(me, &rsp);
    }
    ctx.reply(&rsp);
    Ok(())
}
