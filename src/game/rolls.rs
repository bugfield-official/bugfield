//! Random rewards as a player gets them: rolled for their level and world level, among the
//! items they may get.
//!
//! A locked weapon (gamedata::weapon_locks) is left out of every random roll until the player
//! ever had a tier of its family (game::collection::ever_had: its field's hidden chest, a Rota
//! Featured pull, any other way). A draw picks among the items left; a group with none of them
//! gives nothing. A group holding one item alone is no draw and gives it (a hidden chest's own
//! weapon). Banner pulls (game::gacha) roll their own pools and leave nothing out.

use super::{Ctx, PlayerState, collection};
use crate::gamedata::GameData;

/// Whether a random roll may give the player this item.
pub fn may_get(p: &PlayerState, data: &GameData, item: u32) -> bool {
    (data.weapon_locks.family(item))
        .is_none_or(|family| family.iter().any(|&tier| collection::ever_had(p, tier)))
}

/// A reward (RewardID) rolled for the player.
pub fn reward(ctx: &Ctx, reward_id: u32) -> Vec<(u32, i64)> {
    let (p, data) = (&*ctx.player, ctx.data());
    let (level, world) = (p.row.level, p.profile.world_level);
    let allowed = |item| may_get(p, data, item);
    data.items.roll_reward(reward_id, level, world, &allowed)
}
