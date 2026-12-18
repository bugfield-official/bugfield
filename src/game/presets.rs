//! Plaza presets: two slots (keys 0 and 1, gamedata::plaza::PRESETS; open once decorating is)
//! each keeping a layout of the player's plaza and a name.
//!
//!   GardenFurnitureSchemeReq -> {schemes: slot -> name} (both slots, unnamed "").
//!   GardenFurnitureSaveReq{scheme_id} -> {scheme_id}: the plaza's furniture as it is now.
//!   GardenFurnitureApplySchemeReq{scheme_id} -> GardenFurnitureBatchUpdateNotice{player_id,
//!     furniturePointNum, new_furniture_list} to the plaza (and the player), then {}: the plaza
//!     laid out as kept; an empty slot BAD_REQ.
//!   GardenFurnitureRemoveAllReq -> GardenFurnitureBatchUpdateNotice{player_id}, then {}: every
//!     piece back in the bag.
//!   GardenFurnitureSchemeSetNameReq{scheme_id, name} -> {scheme_id, name}; no name, or one
//!     longer than NAME_MAX characters, ILLEGAL_LEN.
//!   GardenSchemeFurnitureListReq{scheme_id} -> {scheme_id, furnitureItemId: each piece's item}
//!     (any slot: 2-10 OK, empty).
//! Refused: a slot that is none of the two BAD_REQ.
//!
//! Records: Gardens kind `PRESET`, id = the slot (SceneFurnitureScheme: pieces, name, how many
//! of each item). When applied, a preset keeps only as many of an item's pieces as the bag
//! holds, and must fit the plaza's points as if put down piece by piece (furniture::layout_fits,
//! else FurnitureNumLimit).

use std::collections::HashMap;

use super::{Ctx, HandlerResult, furniture, garden, refuse};
use crate::ensure;
use crate::gamedata::plaza::PRESETS;

/// Longest preset name kept (characters): a safety cap, since the client's rename box has no
/// limit.
pub const NAME_MAX: usize = 64;
use crate::proto::{Status, pb};
use crate::store::System;

/// Gardens record kind of the presets (id = slot).
const PRESET: i64 = 1;

fn slot(id: u32) -> Result<u32, super::Refused> {
    match PRESETS.contains(&id) {
        true => Ok(id),
        false => refuse(Status::BadReq, format!("no preset slot {id}")),
    }
}

fn preset(ctx: &Ctx, id: u32) -> pb::SceneFurnitureScheme {
    ctx.player
        .record(System::Gardens, PRESET, id.into())
        .unwrap_or_default()
}

fn keep(ctx: &mut Ctx, id: u32, p: &pb::SceneFurnitureScheme) {
    ctx.player
        .put_record(System::Gardens, PRESET, id.into(), p, &mut ctx.uow);
}

pub fn list(ctx: &mut Ctx, _req: pb::GardenFurnitureSchemeReq) -> HandlerResult {
    let schemes = PRESETS.map(|id| (id, preset(ctx, id).name)).into();
    ctx.reply(&pb::GardenFurnitureSchemeRsp {
        status: Status::Ok as i32,
        schemes,
    });
    Ok(())
}

pub fn save(ctx: &mut Ctx, req: pb::GardenFurnitureSaveReq) -> HandlerResult {
    let id = slot(req.scheme_id)?;
    let pieces = garden::own_garden(ctx.player).garden_furniture_info_map;
    let mut furniture_count: HashMap<u32, i64> = HashMap::new();
    for p in pieces.values() {
        *furniture_count.entry(p.furniture_item_id).or_default() += 1;
    }
    let kept = pb::SceneFurnitureScheme {
        garden_furniture_info_map: pieces,
        furniture_count,
        ..preset(ctx, id)
    };
    keep(ctx, id, &kept);
    ctx.reply(&pb::GardenFurnitureSaveRsp {
        status: Status::Ok as i32,
        scheme_id: id,
    });
    Ok(())
}

pub fn apply(ctx: &mut Ctx, req: pb::GardenFurnitureApplySchemeReq) -> HandlerResult {
    let id = slot(req.scheme_id)?;
    let kept = preset(ctx, id);
    ensure!(
        !kept.garden_furniture_info_map.is_empty(),
        Status::BadReq,
        "preset {id} is empty"
    );
    // As many of each item as the bag holds, in a steady order.
    let mut pieces: Vec<pb::FurnitureDetailsInfo> =
        kept.garden_furniture_info_map.into_values().collect();
    pieces.sort_by_key(|p| p.furniture_id);
    let mut left: HashMap<u32, i64> = HashMap::new();
    pieces.retain(|p| {
        let n = (left.entry(p.furniture_item_id))
            .or_insert_with(|| ctx.player.count(p.furniture_item_id));
        *n -= 1;
        *n >= 0
    });
    let data = ctx.shared.data.clone();
    let (points, max) = (
        furniture::points(&data, &pieces),
        furniture::limit(ctx.player, &data),
    );
    ensure!(
        furniture::layout_fits(&data, &pieces, max),
        Status::FurnitureNumLimit,
        "preset {id} is {points} points, the plaza holds {max}"
    );
    furniture::lay_out(ctx, pieces.iter().map(|p| (p.furniture_id, *p)).collect());
    garden::tell_plaza(
        ctx,
        &pb::GardenFurnitureBatchUpdateNotice {
            status: Status::Ok as i32,
            player_id: ctx.player.id(),
            furniture_point_num: points,
            new_furniture_list: pieces,
        },
    );
    // The reply carries the status alone.
    ctx.reply(&pb::GardenFurnitureApplySchemeRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}

pub fn remove_all(ctx: &mut Ctx, _req: pb::GardenFurnitureRemoveAllReq) -> HandlerResult {
    furniture::lay_out(ctx, HashMap::new());
    garden::tell_plaza(
        ctx,
        &pb::GardenFurnitureBatchUpdateNotice {
            status: Status::Ok as i32,
            player_id: ctx.player.id(),
            ..Default::default()
        },
    );
    ctx.reply(&pb::GardenFurnitureRemoveAllRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

pub fn name(ctx: &mut Ctx, req: pb::GardenFurnitureSchemeSetNameReq) -> HandlerResult {
    let id = slot(req.scheme_id)?;
    let n = req.name.chars().count();
    ensure!(
        (1..=NAME_MAX).contains(&n),
        Status::IllegalLen,
        "a name of {n} characters (1-{NAME_MAX})"
    );
    let kept = pb::SceneFurnitureScheme {
        name: req.name.clone(),
        ..preset(ctx, id)
    };
    keep(ctx, id, &kept);
    ctx.reply(&pb::GardenFurnitureSchemeSetNameRsp {
        status: Status::Ok as i32,
        scheme_id: id,
        name: req.name,
    });
    Ok(())
}

pub fn items(ctx: &mut Ctx, req: pb::GardenSchemeFurnitureListReq) -> HandlerResult {
    let mut pieces: Vec<pb::FurnitureDetailsInfo> = preset(ctx, req.scheme_id)
        .garden_furniture_info_map
        .into_values()
        .collect();
    pieces.sort_by_key(|p| p.furniture_id);
    ctx.reply(&pb::GardenSchemeFurnitureListRsp {
        status: Status::Ok as i32,
        scheme_id: req.scheme_id,
        furniture_item_id: pieces.iter().map(|p| p.furniture_item_id).collect(),
    });
    Ok(())
}
