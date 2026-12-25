//! Monster kill drops: a monster killed in a field may drop items on the ground.
//!
//!   MonsterDeadReq{monsterId} in a field -> MonsterDeadRsp{dropItem {index, items}} for a kill
//!     that drops: [battle] kill_drop_percent times in 100, scaled by the kill drop rate
//!     (game::fatigue), for a monster of the Monster table.  Each kind of monster has its drop
//!     list (`pool`, a world-level pool) for the player (game::rolls).  A normal one drops one
//!     draw of a random group of its list: a weapon, an armor piece or materials.  An elite or a
//!     boss drops one of every group: a weapon, two armor pieces, better materials and a Crescent
//!     Stone; three weapons, four armor pieces and a skill manual.  The items are shown whole
//!     (TempStorageArea, not yet in the bag); a drop that draws nothing is no drop.  Each group
//!     drawn from spends a Combat Drop Point, and the drop takes the next index of the player's
//!     drops (kept across sessions).  In a dungeon a kill drops nothing.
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
use crate::proto::pb::EMonsterTag;
use crate::proto::{Status, pb};

/// The world-level reward pool a monster of this kind drops from.
pub fn pool(kind: EMonsterTag) -> u32 {
    match kind {
        EMonsterTag::Elite => 1_011_020,
        EMonsterTag::Boss => 1_011_030,
        _ => 1_011_010,
    }
}

/// Counter: the index of the player's last drop.
const LAST_INDEX: &str = "kill_drop_index";

/// Drops on the ground this session, not yet picked up, by index.
#[derive(Debug, Default)]
pub struct Held(BTreeMap<u32, Vec<pb::ItemDetail>>);

/// A monster killed in a field: what it drops, if anything.
pub fn killed(ctx: &mut Ctx, monster_id: u32) -> Result<Option<pb::DropItem>, Refused> {
    let tag = ctx.data().monsters.tag(monster_id);
    let (0, Some(tag)) = (ctx.session.dungeon_id, tag) else {
        return Ok(None);
    };
    let kind = EMonsterTag::try_from(tag as i32).unwrap_or(EMonsterTag::Normal);
    fatigue::refill(ctx)?;
    let chance = ctx.shared.settings.battle.kill_drop_percent * fatigue::kill_rate(ctx);
    if rand::random_range(0..100 * 100) >= chance {
        return Ok(None);
    }
    let groups = groups(ctx, kind);
    let gains = draw(ctx, &groups);
    if gains.is_empty() {
        return Ok(None);
    }
    let items = chests::show(ctx, gains.clone())?;
    fatigue::kill_dropped(ctx, groups.len() as i64)?;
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
        items = format!("{gains:?}")
    );
    Ok(Some(pb::DropItem { index, items }))
}

/// The groups of its list a monster of this kind drops from: one at random for a normal one, all
/// of them for an elite or a boss.
fn groups(ctx: &Ctx, kind: EMonsterTag) -> Vec<u32> {
    let world = ctx.player.profile.world_level;
    let all = ctx.data().items.pool_groups(pool(kind), world);
    match kind {
        EMonsterTag::Elite | EMonsterTag::Boss => all.to_vec(),
        _ => (all.get(rand::random_range(0..all.len().max(1))).copied())
            .into_iter()
            .collect(),
    }
}

/// One draw of each of these groups, for the player.
fn draw(ctx: &Ctx, groups: &[u32]) -> Vec<(u32, i64)> {
    let (p, data) = (&*ctx.player, ctx.data());
    let allowed = |item| rolls::may_get(p, data, item);
    (groups.iter())
        .filter_map(|&g| data.items.roll_group(g, p.row.level, &allowed))
        .collect()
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
