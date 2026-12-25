//! Decorating plazas: furniture taken from the bag into the hands, put down, taken up again, put
//! back.
//!
//!   HandingFurnitureReq{itemId} -> {furnitureId}: a new piece in the player's hands.
//!   PlaceFurnitureReq{furnitureItemId, pos, rot, furnitureId, layerNum} -> the held piece put
//!     down: SceneGardenFurnitureUpdateNotice{furniture_info} to everyone in the channel (the
//!     placer too), then {furnitureDetailsInfo}.
//!   TakeOutFurnitureReq{furnitureId, isPutInPackage} -> {}: a piece put down is taken up into
//!     the hands, or with isPutInPackage straight back to the bag (a remove notice).
//!   TakeOutHandingFurnitureReq{furnitureId} -> {}, then SceneGardenFurnitureRemoveNotice
//!     {furniture_id, item_id}: the held piece goes back to the bag.
//!
//! In their own plaza a player's pieces are kept (the plaza's SceneGardenData), worth their
//! items' points (HomeItem), against the plaza's limit (gamedata::plaza: 50000 and the Making
//! skill's more): a piece is taken from the bag and put down only while the pieces down are
//! worth less than the limit, so the last piece may take the plaza over it; from the limit on,
//! pieces can only be taken up. Anywhere else (another player's plaza, a public plaza channel)
//! one piece at a time, until they leave the channel, kept by the channel (game::world).
//! Furniture stays in the bag while placed (bag counts are what is owned, never below what is
//! placed; no PackNotice on any step): a piece can be taken while the bag holds more of its item
//! than are placed or held. Main data says how many of each stand in the own plaza
//! (furnitureItemInfo): the client counts on from there and shows what is left of each. A
//! piece's id is the player id above a count of 31 bits, so no two players' pieces share one.
//! Taking a piece away stands up whoever sits on it and recalls characters placed on it
//! (game::garden).
//!
//! Refused: outside a plaza channel, or no piece / item asked BAD_REQ; not furniture
//! CFG_NOT_FOUND; none of the item left ITEM_NOT_ENOUGH; holding one already CANT_HANDING_MORE;
//! a second piece in a plaza not theirs CANT_REPEATED_PLACED_IN_OTHER_CHANNEL; the plaza at its
//! limit FurnitureNumLimit; a piece not held, or not put down by the player, FURNITURE_NOT_EXIST.
//!
//!   SetRoomDecorReq{decor_list: [{decor_id, pos_id, item_id}]} -> {}: ornaments on room decor
//!     furniture (HomeItem RoomDecor: the Zouchuan Hot Pot Stand's spots 1-4, the OF standee's
//!     5), kept in the plaza's SceneData.roomDecorList, one ornament a spot; item 0 clears a
//!     spot. An empty list BAD_REQ; no such decor or spot CFG_NOT_FOUND; an ornament not
//!     in the bag ITEM_NOT_ENOUGH; not in the own plaza BAD_REQ.
//!
//! A visitor's piece counts against no limit; furniture height (HomeItemHeightLimit) is not
//! checked; a sitter whose chair goes is stood up as if they stood (SceneSitChairRsp{isSit
//! false}); room decor's furniture need not be down.

use std::collections::{BTreeMap, HashMap};

use super::world::ChannelKey;
use super::{Ctx, HandlerResult, PlayerState, garden, life, quests, refuse};
use crate::gamedata::plaza::MORE_POINTS;
use crate::gamedata::{GameData, PLAZA};
use crate::proto::pb::LifeType;
use crate::proto::{Status, pb};
use crate::{ensure, log};

/// The counter keeping the last piece number given.
const PIECES: &str = "furniture_pieces";

/// The points furniture is worth.
pub fn points<'a>(
    data: &GameData,
    pieces: impl IntoIterator<Item = &'a pb::FurnitureDetailsInfo>,
) -> u32 {
    (pieces.into_iter())
        .filter_map(|f| data.plaza.points(f.furniture_item_id))
        .sum()
}

/// Whether more can be put down in a plaza whose pieces are worth `down` points.
pub fn under_limit(down: u32, limit: u32) -> bool {
    down < limit
}

/// Whether a whole layout could be put down piece by piece: without its biggest piece it is
/// under the limit.
pub fn layout_fits<'a>(
    data: &GameData,
    pieces: impl IntoIterator<Item = &'a pb::FurnitureDetailsInfo>,
    limit: u32,
) -> bool {
    let worth: Vec<u32> = (pieces.into_iter())
        .filter_map(|f| data.plaza.points(f.furniture_item_id))
        .collect();
    let biggest = worth.iter().copied().max().unwrap_or(0);
    under_limit(worth.iter().sum::<u32>() - biggest, limit)
}

/// How many points of furniture a player's plaza may hold.
pub fn limit(player: &PlayerState, data: &GameData) -> u32 {
    let more: f64 = life::skill_effects(player, data, LifeType::Making)
        .iter()
        .filter(|e| e.0 == MORE_POINTS)
        .map(|e| e.1)
        .sum();
    data.plaza.point_base + more as u32
}

/// What a plaza channel shows beyond its owner's furniture: the pieces visitors put down and
/// what players hold, and the points of all of it (SceneGardenData).
pub fn show(ctx: &Ctx, key: ChannelKey, g: &mut pb::SceneGardenData) {
    let data = ctx.data();
    let (lent, hands) = ctx.world.garden_extras(key);
    let lent_pieces = lent.iter().filter_map(|(_, o)| o.furniture_info.as_ref());
    g.furniture_current_point_num =
        points(data, g.garden_furniture_info_map.values()) + points(data, lent_pieces);
    g.other_player_furniture_info_map = lent.into_iter().collect();
    g.player_handing_furniture_info_map = hands.into_iter().collect();
}

/// The plaza channel the player is in, and whether it is their own.
fn plaza(ctx: &Ctx) -> Result<(ChannelKey, bool), super::Refused> {
    let me = ctx.player.id();
    match ctx.world.location(me) {
        Some(key @ (PLAZA, owner)) => Ok((key, owner == me)),
        _ => refuse(Status::BadReq, "not in a plaza channel"),
    }
}

/// How many of each item stand in the player's own plaza, by item.
pub fn down(player: &PlayerState) -> Vec<pb::BaseItem> {
    let mut down = BTreeMap::<u32, i64>::new();
    for f in (garden::own_garden(player).garden_furniture_info_map).values() {
        *down.entry(f.furniture_item_id).or_default() += 1;
    }
    (down.into_iter())
        .map(|(item_id, num)| pb::BaseItem { item_id, num })
        .collect()
}

/// How many of an item the player may still take into their hands: what the bag holds less
/// what their plaza has of it.
fn free(ctx: &Ctx, item_id: u32) -> i64 {
    let placed = (garden::own_garden(ctx.player)
        .garden_furniture_info_map
        .values())
    .filter(|f| f.furniture_item_id == item_id)
    .count() as i64;
    ctx.player.count(item_id) - placed
}

/// Refused FurnitureNumLimit if the player's plaza is at its limit.
fn room(ctx: &Ctx) -> Result<(), super::Refused> {
    let data = ctx.data();
    let down = points(
        data,
        garden::own_garden(ctx.player)
            .garden_furniture_info_map
            .values(),
    );
    let max = limit(ctx.player, data);
    ensure!(
        under_limit(down, max),
        Status::FurnitureNumLimit,
        "{down} points of furniture down, the plaza holds {max}"
    );
    Ok(())
}

pub fn handing(ctx: &mut Ctx, req: pb::HandingFurnitureReq) -> HandlerResult {
    let (me, item_id) = (ctx.player.id(), req.item_id);
    let (_, own) = plaza(ctx)?;
    ensure!(item_id != 0, Status::BadReq, "no item");
    ensure!(
        ctx.data().plaza.points(item_id).is_some(),
        Status::CfgNotFound,
        "item {item_id} is no furniture"
    );
    ensure!(
        ctx.world.held(me).is_none(),
        Status::CantHandingMore,
        "holding a piece already"
    );
    ensure!(
        own || ctx.world.lent_by(me).is_none(),
        Status::CantRepeatedPlacedInOtherChannel,
        "a piece is down in this plaza already"
    );
    ensure!(
        free(ctx, item_id) > 0,
        Status::ItemNotEnough,
        "no {item_id} left to take"
    );
    if own {
        room(ctx)?;
    }
    let n = ctx.player.counter(PIECES) + 1;
    ctx.player.set_counter(PIECES, n, &mut ctx.uow);
    let furniture_id = (i64::from(me) << 31) | n;
    ctx.world.hold(
        me,
        pb::FurnitureDetailsInfo {
            furniture_id,
            furniture_item_id: item_id,
            ..Default::default()
        },
    );
    ctx.reply(&pb::HandingFurnitureRsp {
        status: Status::Ok as i32,
        furniture_id,
    });
    Ok(())
}

pub fn place(ctx: &mut Ctx, req: pb::PlaceFurnitureReq) -> HandlerResult {
    let me = ctx.player.id();
    let (key, own) = plaza(ctx)?;
    ensure!(req.furniture_id != 0, Status::BadReq, "no piece");
    let Some(held) = ctx.world.held(me).copied() else {
        return refuse(Status::FurnitureNotExist, "holding no piece");
    };
    ensure!(
        held.furniture_id == req.furniture_id && held.furniture_item_id == req.furniture_item_id,
        Status::FurnitureNotExist,
        "holding {} ({}), not {} ({})",
        held.furniture_id,
        held.furniture_item_id,
        req.furniture_id,
        req.furniture_item_id
    );
    let piece = pb::FurnitureDetailsInfo {
        pos: req.pos,
        rotation: req.rot,
        layer_num: req.layer_num,
        ..held
    };
    if own {
        room(ctx)?;
        let mut garden = garden::own_garden(ctx.player);
        garden
            .garden_furniture_info_map
            .insert(piece.furniture_id, piece);
        garden::save_garden(ctx, garden);
        ctx.world
            .put_furniture(key, piece.furniture_id, Some((&piece).into()));
    } else {
        ctx.world.lend(me, piece);
    }
    ctx.world.take_held(me);
    ctx.world.tell_channel(
        key,
        &pb::SceneGardenFurnitureUpdateNotice {
            status: Status::Ok as i32,
            furniture_info: Some(piece),
        },
    );
    ctx.reply(&pb::PlaceFurnitureRsp {
        status: Status::Ok as i32,
        furniture_details_info: Some(piece),
    });
    quests::on(ctx, quests::Event::FurniturePlaced);
    ctx.quests.state_changed(); // How many of a piece stand there (game::watch_step)
    log!(
        ctx.shared.log,
        "furniture-placed",
        player = me,
        plaza = key.1,
        piece = piece.furniture_id,
        item = piece.furniture_item_id
    );
    Ok(())
}

pub fn take_out(ctx: &mut Ctx, req: pb::TakeOutFurnitureReq) -> HandlerResult {
    let (me, id) = (ctx.player.id(), req.furniture_id);
    let (key, own) = plaza(ctx)?;
    ensure!(id != 0, Status::BadReq, "no piece");
    ensure!(
        ctx.world.held(me).is_none(),
        Status::CantHandingMore,
        "holding a piece already"
    );
    let piece = if own {
        let mut garden = garden::own_garden(ctx.player);
        let Some(piece) = garden.garden_furniture_info_map.remove(&id) else {
            return refuse(Status::FurnitureNotExist, format!("no piece {id} down"));
        };
        garden::save_garden(ctx, garden);
        ctx.world.put_furniture(key, id, None);
        garden::clear_furniture(ctx, key, id);
        piece
    } else {
        let Some(piece) = ctx.world.take_lent(me, id) else {
            return refuse(
                Status::FurnitureNotExist,
                format!("piece {id} is not the player's"),
            );
        };
        piece
    };
    if req.is_put_in_package {
        tell_removed(ctx, key, &piece);
    } else {
        ctx.world.hold(me, piece);
    }
    // The reply carries the status alone.
    ctx.reply(&pb::TakeOutFurnitureRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    Ok(())
}

pub fn put_back(ctx: &mut Ctx, req: pb::TakeOutHandingFurnitureReq) -> HandlerResult {
    let (me, id) = (ctx.player.id(), req.furniture_id);
    let (key, _) = plaza(ctx)?;
    ensure!(id != 0, Status::BadReq, "no piece");
    ensure!(
        ctx.world.held(me).is_some_and(|p| p.furniture_id == id),
        Status::FurnitureNotExist,
        "not holding piece {id}"
    );
    let Some(piece) = ctx.world.take_held(me) else {
        return refuse(Status::FurnitureNotExist, "holding no piece");
    };
    ctx.reply(&pb::TakeOutHandingFurnitureRsp {
        status: Status::Ok as i32,
        ..Default::default()
    });
    tell_removed(ctx, key, &piece);
    Ok(())
}

pub fn room_decor(ctx: &mut Ctx, req: pb::SetRoomDecorReq) -> HandlerResult {
    let (_, own) = plaza(ctx)?;
    ensure!(own, Status::BadReq, "not in the player's own plaza");
    ensure!(!req.decor_list.is_empty(), Status::BadReq, "no decor");
    let data = ctx.shared.data.clone();
    for d in &req.decor_list {
        let spots = data.plaza.room_decor.get(&d.decor_id);
        ensure!(
            spots.is_some_and(|s| s.contains(&d.pos_id)),
            Status::CfgNotFound,
            "no spot {} on decor {}",
            d.pos_id,
            d.decor_id
        );
        ensure!(
            d.item_id == 0 || ctx.player.count(d.item_id) > 0,
            Status::ItemNotEnough,
            "ornament {} not in the bag",
            d.item_id
        );
    }
    super::scene::update_data(ctx, PLAZA, |s| {
        for d in req.decor_list {
            s.room_decor_list
                .retain(|k| (k.decor_id, k.pos_id) != (d.decor_id, d.pos_id));
            if d.item_id != 0 {
                s.room_decor_list.push(d);
            }
        }
    });
    ctx.reply(&pb::SetRoomDecorRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

/// Lay the player's plaza out anew (a preset applied, everything taken away): the pieces no
/// longer down clear their seats (game::garden), the channel keeps the new furniture.
pub fn lay_out(ctx: &mut Ctx, pieces: HashMap<i64, pb::FurnitureDetailsInfo>) {
    let key = (PLAZA, ctx.player.id());
    let mut garden = garden::own_garden(ctx.player);
    let gone: Vec<i64> = (garden.garden_furniture_info_map.keys())
        .filter(|id| !pieces.contains_key(id))
        .copied()
        .collect();
    ctx.world
        .set_furniture(key, pieces.values().map(|p| (p.furniture_id, p.into())));
    garden.garden_furniture_info_map = pieces;
    garden::save_garden(ctx, garden);
    for id in gone {
        garden::clear_furniture(ctx, key, id);
    }
}

fn tell_removed(ctx: &mut Ctx, key: ChannelKey, piece: &pb::FurnitureDetailsInfo) {
    ctx.world.tell_channel(
        key,
        &pb::SceneGardenFurnitureRemoveNotice {
            status: Status::Ok as i32,
            furniture_id: piece.furniture_id,
            item_id: piece.furniture_item_id,
            ..Default::default()
        },
    );
}
