//! The handbook's places (gamedata::handbook): a field's dungeon entrances, found by walking
//! into them, then paid for once and teleported to from the handbook.
//!
//!   ManualListReq -> every place found: ManualFlag{flagId, status NotReward until its reward is
//!     paid, then Reward, dungeonTaskFinishNum: how many of its Aberrant Field's objectives are
//!     complete (game::aberrant), 0 for a resource field}.
//!   ManualFlagUnlockReq{flagId} -> the place is found: {flag, NotReward}.  The client sends it
//!     on walking into an entrance's trigger (ManualSystem.CheckFlag), which it builds from the
//!     scene's flagIds (game::quests::show_flags). Refused: no handbook place, the player not in
//!     its field, or its entrance not shown yet (game::gates), BAD_REQ; found before
//!     MANUAL_ALREADY_UNLOCK.
//!   ManualFlagRewardReq{flagId} -> the reward for finding it (its reward pool) paid:
//!     {flag, now Reward, items}.  From anywhere.  Refused: no handbook place BAD_REQ; not found
//!     MANUAL_NOT_UNLOCK; paid before MANUAL_REWARDED.

use super::{Ctx, HandlerResult, aberrant, gates, inventory, refuse, rolls};
use crate::ensure;
use crate::gamedata::handbook::Place;
use crate::log;
use crate::proto::pb::RewardStatus;
use crate::proto::{Status, pb};
use crate::store::System;

/// Records ManualFlags of this kind: the places found (id = the entrance flag).
const FOUND: i64 = 0;

pub fn list(ctx: &mut Ctx, _req: pb::ManualListReq) -> HandlerResult {
    let flags = ctx
        .player
        .records::<pb::ManualFlag>(System::ManualFlags, FOUND)
        .into_iter()
        .map(|f| shown(ctx, f))
        .collect();
    ctx.reply(&pb::ManualListRsp {
        status: Status::Ok as i32,
        flags,
    });
    Ok(())
}

pub fn unlock(ctx: &mut Ctx, req: pb::ManualFlagUnlockReq) -> HandlerResult {
    let id = req.flag_id;
    let place = place(ctx, id)?;
    let here = ctx.player.row.scene_id;
    ensure!(
        place.scene == here,
        Status::BadReq,
        "handbook place {id} is in scene {}, the player in {here}",
        place.scene
    );
    ensure!(
        gates::entrance_open(ctx.player, ctx.data(), id),
        Status::BadReq,
        "handbook place {id} is not shown yet"
    );
    ensure!(
        found(ctx, id).is_none(),
        Status::ManualAlreadyUnlock,
        "handbook place {id} was found before"
    );
    let flag = pb::ManualFlag {
        flag_id: id,
        status: RewardStatus::NotReward as i32,
        dungeon_task_finish_num: None,
    };
    save(ctx, &flag);
    log!(
        ctx.shared.log,
        "handbook-found",
        player = ctx.player.id(),
        flag = id
    );
    let flag = shown(ctx, flag);
    ctx.reply(&pb::ManualFlagUnlockRsp {
        status: Status::Ok as i32,
        flag: Some(flag),
    });
    Ok(())
}

pub fn reward(ctx: &mut Ctx, req: pb::ManualFlagRewardReq) -> HandlerResult {
    let id = req.flag_id;
    let place = place(ctx, id)?;
    let Some(mut flag) = found(ctx, id) else {
        return refuse(
            Status::ManualNotUnlock,
            format!("handbook place {id} was not found"),
        );
    };
    ensure!(
        flag.status != RewardStatus::Reward as i32,
        Status::ManualRewarded,
        "handbook place {id}: reward paid before"
    );
    let gains = rolls::reward(ctx, place.reward_pool);
    let items = inventory::grant(ctx, &gains)?;
    flag.status = RewardStatus::Reward as i32;
    save(ctx, &flag);
    let flag = shown(ctx, flag);
    ctx.reply(&pb::ManualFlagRewardRsp {
        status: Status::Ok as i32,
        flag: Some(flag),
        items,
    });
    Ok(())
}

fn place(ctx: &Ctx, id: u32) -> Result<Place, super::Refused> {
    match ctx.data().handbook.place(id) {
        Some(&p) => Ok(p),
        None => refuse(Status::BadReq, format!("no handbook place {id}")),
    }
}

fn found(ctx: &Ctx, id: u32) -> Option<pb::ManualFlag> {
    ctx.player.record(System::ManualFlags, FOUND, id.into())
}

fn save(ctx: &mut Ctx, flag: &pb::ManualFlag) {
    let id = flag.flag_id.into();
    ctx.player
        .put_record(System::ManualFlags, FOUND, id, flag, &mut ctx.uow);
}

/// A place found as the handbook shows it: its Aberrant Field's objectives counted now.
fn shown(ctx: &Ctx, mut flag: pb::ManualFlag) -> pb::ManualFlag {
    let field = ctx
        .data()
        .handbook
        .place(flag.flag_id)
        .and_then(|p| p.aberrant);
    let done = field
        .and_then(|d| ctx.data().dungeons.get(&d))
        .map_or(0, |d| aberrant::objectives_done(ctx, d));
    flag.dungeon_task_finish_num = Some(u32::try_from(done).unwrap_or(u32::MAX));
    flag
}
