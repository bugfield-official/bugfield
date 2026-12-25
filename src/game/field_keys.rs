//! The keys of the Resource Fields (gamedata::field_keys): dungeons full of things to gather.
//!
//!   ItemUseReq{key} -> ItemUseRsp{dungeonId}: the field it leads to; the client then lets the
//!     player choose who goes. The field the key needs still shut: SCENE_NOT_UNLOCK; no key held:
//!     ITEM_NOT_ENOUGH.
//!   DungeonEnterReq{dungeon_id, cost_item_id: the key} -> in, one key spent, with what is left
//!     to gather there today (DungeonEnterRsp.gatherLimits). A key that does not lead there, or
//!     none: DUNGEON_UNLOCK.
//!
//! What is gathered inside waits in the exploration bag, which takes any number of slots there
//! (Scene.json InfiniteTempBackpack; game::temp_pack).

use super::{Ctx, HandlerResult, gates, inventory, refuse};
use crate::ensure;
use crate::gamedata::dungeons::Dungeon;
use crate::proto::{Status, pb};

/// The dungeon a key leads this player to: none while the field it needs is shut.
fn leads_to(ctx: &Ctx, key: u32) -> Option<u32> {
    let place = ctx.data().field_keys.place(key)?;
    gates::field_open(ctx.player, ctx.data(), place.needs).then_some(place.dungeon)
}

/// The level of the Resource Field the player is in, if any.
pub fn level(ctx: &Ctx) -> Option<u32> {
    let d = ctx.data().dungeons.get(&ctx.session.dungeon_id)?;
    d.is_key_field().then_some(d.scene_id)
}

pub fn use_key(ctx: &mut Ctx, key: u32) -> HandlerResult {
    let have = inventory::count(ctx, key);
    ensure!(have >= 1, Status::ItemNotEnough, "key {key}: has none");
    let Some(dungeon_id) = leads_to(ctx, key) else {
        return refuse(
            Status::SceneNotUnlock,
            format!("key {key}: the field it needs is shut"),
        );
    };
    ctx.reply(&pb::ItemUseRsp {
        status: Status::Ok as i32,
        dungeon_id,
        ..Default::default()
    });
    Ok(())
}

/// A Resource Field is entered for one of its keys; other dungeons ask for none.
pub fn pay(ctx: &mut Ctx, d: &Dungeon, key: u32) -> HandlerResult {
    if !d.is_key_field() {
        return Ok(());
    }
    ensure!(
        leads_to(ctx, key) == Some(d.id),
        Status::DungeonUnlock,
        "item {key} does not open Resource Field {}",
        d.id
    );
    inventory::spend(ctx, &[(key, 1)])
}
