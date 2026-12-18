//! Monster kill drops: a monster killed in a field may drop items on the ground.
//!
//!   MonsterDeadReq{monsterId} in a field -> MonsterDeadRsp{dropItem {index, items}} for a kill
//!     that drops: [battle] kill_drop_percent times in 100, scaled by the kill drop rate
//!     (game::fatigue), for a monster of the Monster table.  The items are one draw of a random
//!     group of the kill drop pool (KILL_DROP_POOL, a world-level pool: a weapon, an armor
//!     piece or materials) for the player (game::rolls), shown whole (TempStorageArea, not yet
//!     in the bag); a drop that draws nothing is no drop.  Each drop spends a Combat Drop Point
//!     and takes the next index of the player's drops (kept across sessions).  In a dungeon a
//!     kill drops nothing.
//!   PickupReq{dropItemIndex, pickIndex} -> PickupRsp{items}: the drop's items (pickIndex -1: all,
//!     else that one) picked up as a chest's are (currency into the bag, the rest into the
//!     exploration bag: TEMP_PACK_IS_FULL without room); what is left stays on the ground.  A
//!     drop that isn't there, or an item it doesn't hold, BAD_REQ.
//!
//! Drops not picked up are mailed, one mail each, once the player is back home or leaves the
//! game (game::temp_pack).

use std::collections::BTreeMap;

use super::{Ctx, HandlerResult, Refused, chests, fatigue, rolls};
use crate::ensure;
use crate::log;
use crate::proto::{Status, pb};

/// The world-level reward pool kills drop from.
pub const KILL_DROP_POOL: u32 = 1_011_010;
/// Counter: the index of the player's last drop.
const LAST_INDEX: &str = "kill_drop_index";

/// Drops on the ground this session, not yet picked up, by index.
#[derive(Debug, Default)]
pub struct Held(BTreeMap<u32, Vec<pb::ItemDetail>>);

/// A monster killed in a field: what it drops, if anything.
pub fn killed(ctx: &mut Ctx, monster_id: u32) -> Result<Option<pb::DropItem>, Refused> {
    if ctx.session.dungeon_id != 0 || ctx.data().monsters.tag(monster_id).is_none() {
        return Ok(None);
    }
    fatigue::refill(ctx)?;
    let chance = ctx.shared.settings.battle.kill_drop_percent * fatigue::kill_rate(ctx);
    if rand::random_range(0..100 * 100) >= chance {
        return Ok(None);
    }
    let Some(gain) = draw(ctx) else {
        return Ok(None);
    };
    let items = chests::show(ctx, vec![gain])?;
    fatigue::kill_dropped(ctx)?;
    let index = u32::try_from(ctx.player.counter(LAST_INDEX) + 1).unwrap_or(1);
    ctx.player
        .set_counter(LAST_INDEX, i64::from(index), &mut ctx.uow);
    ctx.session.kill_drops.0.insert(index, items.clone());
    log!(
        ctx.shared.log,
        "kill-drop",
        player = ctx.player.id(),
        monster = monster_id,
        index = index,
        item = gain
    );
    Ok(Some(pb::DropItem { index, items }))
}

/// One draw of a random group of the kill drop pool, for the player.
fn draw(ctx: &Ctx) -> Option<(u32, i64)> {
    let (p, data) = (&*ctx.player, ctx.data());
    let groups = data
        .items
        .pool_groups(KILL_DROP_POOL, p.profile.world_level);
    let group = *groups.get(rand::random_range(0..groups.len().max(1)))?;
    let allowed = |item| rolls::may_get(p, data, item);
    data.items.roll_group(group, p.row.level, &allowed)
}

pub fn pickup(ctx: &mut Ctx, req: pb::PickupReq) -> HandlerResult {
    let index = req.drop_item_index;
    let Some(mut left) = ctx.session.kill_drops.0.get(&index).cloned() else {
        return super::refuse(Status::BadReq, format!("no drop {index}"));
    };
    let taken = match usize::try_from(req.pick_index) {
        Ok(i) => {
            ensure!(
                i < left.len(),
                Status::BadReq,
                "drop {index} has no item {i}"
            );
            vec![left.remove(i)]
        }
        Err(_) => std::mem::take(&mut left), // -1: all
    };
    let taken = taken.into_iter().filter_map(|d| d.main_item).collect();
    let items = chests::hand_over(ctx, taken, ctx.session.dungeon_id == 0)?;
    if left.is_empty() {
        ctx.session.kill_drops.0.remove(&index);
    } else {
        ctx.session.kill_drops.0.insert(index, left);
    }
    ctx.reply(&pb::PickupRsp {
        status: Status::Ok as i32,
        items,
    });
    Ok(())
}

/// What the drops on the ground hold, taken off it: one list per drop, in the order they
/// dropped (game::temp_pack mails each).
pub fn take_left(ctx: &mut Ctx) -> Vec<Vec<pb::ItemDetail>> {
    std::mem::take(&mut ctx.session.kill_drops.0)
        .into_values()
        .collect()
}
