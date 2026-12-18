//! Achievement lists the menus show: the achievement book (groups) and the treasure book (the
//! Astral Atlas's ability badges are game::atlas, world-level goals game::world_level). Each is
//! the player's progress (Achieve: id and count), the finished ones and the ones whose reward
//! was claimed. Claiming is not built yet.
//!
//!   GetAchieveGroupListReq      -> the groups whose group reward was claimed
//!   GetAchieveOneGroupReq       -> one group's progress (a group never touched is empty)
//!   TreasureIllustrationInfoReq -> treasure book goals and the claimed rewards per book part

use super::{Ctx, HandlerResult};
use crate::proto::{Status, pb};
use crate::store::System;

fn ids(ctx: &Ctx, system: System, kind: i64) -> Vec<u32> {
    ctx.player
        .record_ids(system, kind)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

pub fn group_list(ctx: &mut Ctx, _req: pb::GetAchieveGroupListReq) -> HandlerResult {
    let rewarded_group_id_lst = ids(ctx, System::AchieveGroups, 1);
    ctx.reply(&pb::GetAchieveGroupListRsp {
        status: Status::Ok as i32,
        rewarded_group_id_lst,
    });
    Ok(())
}

pub fn one_group(ctx: &mut Ctx, req: pb::GetAchieveOneGroupReq) -> HandlerResult {
    let group = ctx
        .player
        .record::<pb::OneGroupAchieveInfo>(System::AchieveGroups, 0, req.group_id.into())
        .unwrap_or(pb::OneGroupAchieveInfo {
            group_id: req.group_id,
            ..Default::default()
        });
    let is_reward = ctx
        .player
        .record_ids(System::AchieveGroups, 1)
        .contains(&req.group_id.into());
    ctx.reply(&pb::GetAchieveOneGroupRsp {
        status: Status::Ok as i32,
        current_group_achieve_info: Some(group),
        is_reward,
    });
    Ok(())
}

pub fn treasure_book(ctx: &mut Ctx, _req: pb::TreasureIllustrationInfoReq) -> HandlerResult {
    let rsp = pb::TreasureIllustrationInfoRsp {
        status: Status::Ok as i32,
        achieves: ctx.player.records(System::TreasureBook, 0),
        utensil_reward: ids(ctx, System::TreasureBook, 1),
        book_reward: ids(ctx, System::TreasureBook, 2),
        treasure_reward: ids(ctx, System::TreasureBook, 3),
        shovel_reward: ids(ctx, System::TreasureBook, 4),
    };
    ctx.reply(&rsp);
    Ok(())
}
