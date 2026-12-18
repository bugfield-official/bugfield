//! Moons in the fields: each picked up once a day.
//!
//!   GetCollectMoonInfoReq{sceneId} -> the moons picked up today (the client places them)
//!   CollectMoonReq{moonId}         -> {moonId, rewards}: 5 of currency 124; BadReq if picked
//!                                     up today already
//! The moonstones (item 301 and on) come from the moon goals (MoonStone StoneRewardQuestData:
//! achievements on moons picked up), not from a pickup; those goals are not built. Emotion
//! moons are not built.
//!
//! Records CollectedItems, kind DAY_KIND + the day number (days since 1970, server time), id =
//! the moon.

use super::{Ctx, HandlerResult, inventory, periods};
use crate::ensure;
use crate::proto::{Status, pb};
use crate::store::System;

const DAY_KIND: i64 = 100_000;
/// What picking up a moon gives.
const PICKUP: (u32, i64) = (124, 5);

fn today_kind(ctx: &Ctx) -> i64 {
    DAY_KIND + periods::today(ctx)
}

pub fn info(ctx: &mut Ctx, req: pb::GetCollectMoonInfoReq) -> HandlerResult {
    let kind = today_kind(ctx);
    let collected_moon_ids = ctx
        .player
        .record_ids(System::CollectedItems, kind)
        .into_iter()
        .filter_map(|id| u32::try_from(id).ok())
        .collect();
    ctx.reply(&pb::GetCollectMoonInfoRsp {
        status: Status::Ok as i32,
        scene_id: req.scene_id,
        collected_moon_ids,
        emotion_moons: vec![],
    });
    Ok(())
}

pub fn collect(ctx: &mut Ctx, req: pb::CollectMoonReq) -> HandlerResult {
    let moon = req.moon_id;
    let kind = today_kind(ctx);
    ensure!(
        ctx.player
            .record::<()>(System::CollectedItems, kind, moon.into())
            .is_none(),
        Status::BadReq,
        "moon {moon} was picked up today"
    );
    let rewards = inventory::grant(ctx, &[PICKUP])?;
    ctx.player
        .put_record(System::CollectedItems, kind, moon.into(), &(), &mut ctx.uow);
    ctx.reply(&pb::CollectMoonRsp {
        status: Status::Ok as i32,
        moon_id: moon,
        rewards,
    });
    Ok(())
}
