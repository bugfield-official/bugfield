//! The snowmen of the Snow Dome Gingerbread House (gamedata::dungeons): a broken one drops gold, a
//! Santa hat or a Snowball, which the client picks and counts.
//!
//!   GamePlayRewardReq{rewardId: the kind of drop, num: how many were collected} -> {items}. The
//!     client asks once the dungeon was finished: at its DungeonOpenFinalBoxNotice, and when
//!     leaving for those collected since. So a run's drops stay to be asked for until the next
//!     dungeon is entered, all kinds together as many as there are snowmen.
//!   Refused, nothing given: a run not won DUNGEON_CANT_REWARD, more than there are snowmen left
//!     GamePlayRewardLimit, none asked for BAD_REQ.

use super::{Ctx, HandlerResult, inventory, refuse, rolls};
use crate::ensure;
use crate::gamedata::dungeons::{GINGERBREAD_HOUSE, SNOWMEN};
use crate::log;
use crate::proto::{Status, pb};

/// The run in this dungeon was won: its snowmen's drops can be asked for.
pub fn won(ctx: &mut Ctx, dungeon_id: u32) {
    if dungeon_id == GINGERBREAD_HOUSE {
        ctx.session.snowmen = Some(SNOWMEN);
    }
}

/// `n` drops that each pay `pool`.
pub fn collect(ctx: &mut Ctx, pool: u32, n: u32) -> HandlerResult {
    ensure!(n > 0, Status::BadReq, "no drops asked for");
    let Some(left) = ctx.session.snowmen else {
        return refuse(Status::DungeonCantReward, "no won run with snowmen");
    };
    ensure!(
        n <= left,
        Status::GamePlayRewardLimit,
        "{n} snowmen's drops, {left} are left"
    );
    let gains: Vec<(u32, i64)> = (rolls::reward(ctx, pool).into_iter())
        .map(|(item, count)| (item, count * i64::from(n)))
        .collect();
    let items = inventory::grant(ctx, &gains)?;
    ctx.session.snowmen = Some(left - n);
    log!(
        ctx.shared.log,
        "snowmen",
        player = ctx.player.id(),
        pool = pool,
        drops = n
    );
    ctx.reply(&pb::GamePlayRewardRsp {
        status: Status::Ok as i32,
        dynamic_treasure_box_info: None,
        items,
    });
    Ok(())
}
