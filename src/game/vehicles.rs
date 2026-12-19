//! Riding in another player's vehicle. A vehicle is the gathering tool in the team leader's hand
//! (ScenePlayer.vehicleItemId), named by its owner's player id.
//!
//!   SceneSitVehicleReq{chairId: the owner, seatId, isSit}
//!     -> SceneSitVehicleRsp{playerId, chairId, seatId, isSit} as the reply, and the same message
//!     to everyone else shown the player; players arriving later are told who rides where in
//!     SceneData.vehicleInfoList (world::World::vehicles).
//!   Getting on: BAD_REQ without an owner or for a seat no vehicle has, PLAYER_CHAIR_REMOVED when
//!     the owner has no vehicle out here, CHAIR_LOOP on the seat the player already has and for a
//!     vehicle the player's own one carries (theirs, a passenger's), PLAYER_SIT_OTHER_CHAIR while
//!     in another seat or on a chair, CHAIR_SEAT_TAKEN when someone else has the seat.
//!   Getting off frees the player's seat, whichever seat is named: the client always says 0. It
//!     is OK without a seat too.
//!
//! The passengers get off when the owner puts the vehicle away, takes another or leaves the
//! channel (world::World::update, leave); a passenger who leaves frees the seat.

use super::world::Ride;
use super::{Ctx, HandlerResult, refuse};
use crate::ensure;
use crate::gamedata::GameData;
use crate::proto::{Status, pb};

/// The most passenger seats a vehicle has (its model's chair points).
const SEATS: i32 = 3;

/// The vehicle the leader of a team holds (0: none).
pub fn in_hand(data: &GameData, team: &pb::SceneTeam) -> u32 {
    (team.char1.as_ref())
        .map(|leader| leader.gather_weapon)
        .filter(|tool| data.equipment.weapon_type(*tool) == Some(pb::EWeaponType::Vehicle))
        .unwrap_or_default()
}

pub fn sit(ctx: &mut Ctx, req: pb::SceneSitVehicleReq) -> HandlerResult {
    let me = ctx.player.id();
    ensure!(
        ctx.world.location(me).is_some(),
        Status::PlayerNotInChannel,
        "riding outside a scene channel"
    );
    ensure!(req.chair_id != 0, Status::BadReq, "no vehicle named");
    let asked = (req.chair_id, req.seat_id);
    let (ride, changed) = if req.is_sit {
        get_on(ctx, me, asked)?;
        (asked, true)
    } else {
        let had = ctx.world.get_off(me);
        (had.unwrap_or(asked), had.is_some())
    };
    let rsp = pb::SceneSitVehicleRsp {
        status: Status::Ok as i32,
        player_id: me,
        chair_id: ride.0,
        seat_id: ride.1,
        is_sit: req.is_sit,
    };
    if changed {
        ctx.world.tell_others(me, &rsp);
    }
    ctx.reply(&rsp);
    Ok(())
}

fn get_on(ctx: &mut Ctx, me: u32, ride: Ride) -> HandlerResult {
    let (owner, seat) = ride;
    ensure!(
        (0..SEATS).contains(&seat),
        Status::BadReq,
        "no vehicle has a seat {seat}"
    );
    ensure!(
        ctx.world.vehicle_near(me, owner),
        Status::PlayerChairRemoved,
        "player {owner} has no vehicle out here"
    );
    match ctx.world.ride_of(me) {
        Some(had) if had == ride => {
            return refuse(Status::ChairLoop, format!("already on {ride:?}"));
        }
        Some(had) => return refuse(Status::PlayerSitOtherChair, format!("riding on {had:?}")),
        None => {}
    }
    if let Some(chair) = ctx.world.seat_of(me) {
        return refuse(Status::PlayerSitOtherChair, format!("sitting on {chair:?}"));
    }
    ensure!(
        !ctx.world.carries(me, owner),
        Status::ChairLoop,
        "the player's own vehicle carries {owner}"
    );
    ensure!(
        !ctx.world.ride_taken(me, ride),
        Status::ChairSeatTaken,
        "{ride:?} is taken"
    );
    ctx.world.ride(me, ride);
    Ok(())
}
