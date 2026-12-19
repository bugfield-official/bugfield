//! Campfires (gamedata::campfires): lit with the Campfire emote's three grades in any scene
//! channel, burning for their grade's time.
//!
//!   PlaceCampFireReq{pos, rot, actionId} -> OK, then PlaceCampFireNotice{campFires: pos, rot,
//!     id, playerId, placeTime, actionId} to everyone in the channel, the player too: the client
//!     draws a fire from the notice alone. Players arriving later see them in
//!     SceneData.campFires. One of the grade's items is used up, and the player's earlier fire
//!     goes out (one each).
//!   RemoveCampFireReq{campFireId} -> {}: the player's own fire put out.
//!   A fire goes out (RemoveCampFireNotice{campFireId} to the channel) when its time is up
//!   (BonfireTime), its player lights another or leaves the channel.
//!   Cooking near one: CookingFoodReq{has_camp_fire} with a fire within Life_Cooking_Fire_Radius
//!   of where the player stands adds the cooking skills' near-a-fire chance (game::crafting).
//!
//! Refused: an action that lights no fire, no position, or not in a channel BAD_REQ; none of the
//! grade's item ITEM_NOT_ENOUGH; another player's fire within CampsiteDetectionRadius
//! CAMP_FIRE_TOO_CLOSE; putting out a fire not the player's BAD_REQ.

use super::{Ctx, HandlerResult, inventory, refuse};
use crate::ensure;
use crate::log::unix_now;
use crate::proto::{Status, pb};

pub fn place(ctx: &mut Ctx, req: pb::PlaceCampFireReq) -> HandlerResult {
    let me = ctx.player.id();
    let data = ctx.shared.data.clone();
    let Some(burn_s) = data.campfires.burn_s(req.action_id) else {
        return refuse(
            Status::BadReq,
            format!("action {} lights no fire", req.action_id),
        );
    };
    let Some(pos) = req.pos else {
        return refuse(Status::BadReq, "no position");
    };
    let Some(channel) = ctx.world.location(me) else {
        return refuse(Status::BadReq, "not in a scene channel");
    };
    let wood = (data.actions.rule(req.action_id)).and_then(|r| r.need_item);
    if let Some((item, n)) = wood {
        ensure!(
            ctx.player.count(item) >= n,
            Status::ItemNotEnough,
            "no campfire {item}"
        );
    }
    ensure!(
        !ctx.world
            .fire_near(me, (pos.x, pos.y, pos.z), data.campfires.spacing, false),
        Status::CampFireTooClose,
        "another fire within {} cm",
        data.campfires.spacing
    );
    if let Some((item, n)) = wood {
        inventory::spend(ctx, &[(item, n)])?;
    }
    let now = unix_now();
    let lit = pb::CampFire {
        pos: Some(pos),
        rot: req.rot,
        place_time: now,
        action_id: req.action_id,
        ..Default::default()
    };
    let Some(fire) = ctx.world.light(me, lit, now + burn_s) else {
        return refuse(Status::BadReq, "not in a scene channel");
    };
    ctx.reply(&pb::PlaceCampFireRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    ctx.world.tell_channel(
        channel,
        &pb::PlaceCampFireNotice {
            status: Status::Ok as i32,
            camp_fires: vec![fire],
        },
    );
    Ok(())
}

pub fn remove(ctx: &mut Ctx, req: pb::RemoveCampFireReq) -> HandlerResult {
    let me = ctx.player.id();
    ensure!(
        ctx.world.douse(me, req.camp_fire_id),
        Status::BadReq,
        "no fire {} of the player's",
        req.camp_fire_id
    );
    ctx.reply(&pb::RemoveCampFireRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

/// Whether a campfire burns near enough to cook by.
pub fn near(ctx: &Ctx) -> bool {
    let reach = ctx.data().campfires.cooking_reach;
    (ctx.session.pos).is_some_and(|pos| ctx.world.fire_near(ctx.player.id(), pos, reach, true))
}
