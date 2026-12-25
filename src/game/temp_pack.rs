//! The exploration bag (TempPack):
//!
//!   - what a field pickup gives waits here, currency apart (straight into the bag): each slot
//!     one item, a stack or a whole weapon / armor piece, at its slot index (ItemInfo.
//!     tempPackIndex, from 0); shown with packType TempPack in the pickup's reply and in its
//!     PackNotice (the amount picked).  A stack of an item already waiting joins its slot.
//!   - the bag holds the player's temp_pack_max slots (30, plus more for each Atlas bag box;
//!     game::atlas), and the nature of the pet that follows adds or takes some (game::pets); a
//!     pickup that needs one more is TEMP_PACK_IS_FULL (the client: "Unable to pick it up: your
//!     exploration bag is full"). In a Resource Field it takes any number (game::field_keys).
//!   - back in the plaza (ChangeSceneChannel to 9999), before the reply: the bag's items move
//!     into the inventory with one PackNotice{isClearTempPack} of their new totals, then the
//!     lost items come by mail; then the scene change's reply.
//!   - lost items: what the drops left behind hold (a kill's drop on the ground, a dropped
//!     chest, opened or not, a dungeon chest's leftovers), one mail each (model 2, Mail table:
//!     30 days; ReceiveMailNotice), gear as it was rolled, in the order they dropped (the
//!     chests', then the kills').  Leaving the game with drops behind mails them the same way,
//!     waiting in the mailbox.  A field's own chests keep what they hold.
//!
//! Its screen's own requests:
//!
//!   TempPackItemDropReq{index} -> {tempPack}: what the slot holds is thrown away. An empty slot,
//!                                 or a piece that is worn, BAD_REQ.
//!   TempPackItemStoreReq{}     -> {items: their new totals}: everything into the inventory, as in
//!                                 the plaza
//!   TempPackSortReq{}          -> {tempPack}: the slots in order from 0, by kind (weapons,
//!                                 armor, the rest), the best quality first
//!
//! Its equip buttons send the character's usual CharacterEquipUpdateReq (game::gear): a piece can
//! be worn while it waits here, and stays here until the plaza. It can't be thrown away then, and
//! nothing here can be strengthened, given stars or attachments, or dismantled ("Cannot enhance
//! items in the exploration bag").
//!
//! Not built: gathering's pickups (GatherReq).

use super::{
    Ctx, HandlerResult, PlayerState, Refused, chests, field_keys, inventory, kill_drops, mail,
    pets, refuse,
};
use crate::ensure;
use crate::gamedata::pets::Trait;
use crate::log;
use crate::log::unix_now;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, item_detail::PackType, item_info::Item as Kind};
use crate::store::System;

const SLOTS: i64 = 0;
/// The leftovers mail (Mail table row 2: "Exploring Lost Treasures", kept 30 days).
const LEFTOVERS_MAIL: u32 = 2;
const LEFTOVERS_DAYS: u32 = 30;

/// Whether a picked item goes into the exploration bag: everything but currency and player EXP
/// (which raises the player's level at once).
pub fn waits(info: &pb::ItemInfo) -> bool {
    ![Tag::Currency as i32, Tag::PlayerExp as i32].contains(&info.item_tag)
}

fn slots(ctx: &Ctx) -> Vec<(i64, pb::ItemInfo)> {
    ctx.player
        .record_ids(System::TempPack, SLOTS)
        .into_iter()
        .filter_map(|i| Some((i, ctx.player.record(System::TempPack, SLOTS, i)?)))
        .collect()
}

fn stack_num(info: &pb::ItemInfo) -> Option<i64> {
    match &info.item {
        Some(Kind::BaseItem(b)) => Some(b.num),
        _ => None,
    }
}

/// The slots, with what the pet that follows adds or takes, cut to whole slots as the client
/// does; any number in a Resource Field.
fn max_slots(ctx: &Ctx) -> usize {
    if field_keys::level(ctx).is_some() {
        return usize::MAX;
    }
    let own = (ctx.player.row.temp_pack_max).unwrap_or(ctx.shared.settings.temp_pack_max);
    let change = pets::change(ctx.player, ctx.data(), Trait::BagSlots);
    own.saturating_add_signed((own as f32 * change) as i32) as usize
}

/// Refused (TEMP_PACK_IS_FULL) unless the bag has room for all of these at once (a stack of
/// an item already waiting needs no new slot).
pub fn check_room(ctx: &Ctx, picked: &[pb::ItemInfo]) -> Result<(), Refused> {
    let held = slots(ctx);
    let mut stacked: Vec<u32> = held
        .iter()
        .filter(|(_, s)| stack_num(s).is_some())
        .map(|(_, s)| s.item_id)
        .collect();
    let mut needed = 0;
    for info in picked.iter().filter(|i| waits(i)) {
        if stack_num(info).is_some() {
            if stacked.contains(&info.item_id) {
                continue;
            }
            stacked.push(info.item_id);
        }
        needed += 1;
    }
    let max = max_slots(ctx);
    if held.len() + needed > max {
        return refuse(
            Status::TempPackIsFull,
            format!(
                "exploration bag: {} of {max} slots used, {needed} more needed",
                held.len()
            ),
        );
    }
    Ok(())
}

/// Put a picked item in the exploration bag (`check_room` first); returns it as the pickup
/// shows it.
pub fn put(ctx: &mut Ctx, info: pb::ItemInfo) -> Result<pb::ItemDetail, Refused> {
    let held = slots(ctx);
    let joined = stack_num(&info).and_then(|n| {
        held.iter()
            .find(|(_, s)| s.item_id == info.item_id && stack_num(s).is_some())
            .map(|(i, s)| (*i, s.clone(), n))
    });
    let index = match joined {
        Some((i, mut s, n)) => {
            if let Some(Kind::BaseItem(b)) = s.item.as_mut() {
                b.num += n;
            }
            ctx.player
                .put_record(System::TempPack, SLOTS, i, &s, &mut ctx.uow);
            i
        }
        None => {
            let max = max_slots(ctx);
            if held.len() >= max {
                return refuse(
                    Status::TempPackIsFull,
                    format!("exploration bag full ({max} slots)"),
                );
            }
            let i = (0..)
                .find(|i| held.iter().all(|(h, _)| h != i))
                .unwrap_or(0);
            let s = pb::ItemInfo {
                temp_pack_index: i as u32,
                ..info.clone()
            };
            ctx.player
                .put_record(System::TempPack, SLOTS, i, &s, &mut ctx.uow);
            i
        }
    };
    log!(
        ctx.shared.log,
        "temp-pack-put",
        player = ctx.player.id(),
        item = info.item_id,
        slot = index,
        by = ctx.request
    );
    // The PackNotice gives every slot's index, the reply only gear's.
    let stack = stack_num(&info).is_some();
    let shown = pb::ItemDetail {
        main_item: Some(pb::ItemInfo {
            temp_pack_index: index as u32,
            ..info
        }),
        pack_type: PackType::TempPack as i32,
        ..Default::default()
    };
    inventory::show(ctx, shown.clone());
    let mut reply = shown;
    if stack && let Some(i) = reply.main_item.as_mut() {
        i.temp_pack_index = 0;
    }
    Ok(reply)
}

/// The bag's items into the inventory (PackNotice{isClearTempPack}); returns their new totals.
fn unpack(ctx: &mut Ctx) -> Result<Vec<pb::ItemDetail>, Refused> {
    let held = slots(ctx);
    if held.is_empty() {
        return Ok(vec![]);
    }
    let (indexes, items): (Vec<i64>, Vec<pb::ItemInfo>) = (held.into_iter())
        .map(|(i, mut s)| {
            s.temp_pack_index = 0;
            (i, s)
        })
        .unzip();
    inventory::grant_rolled(ctx, items)?;
    for i in indexes {
        clear(ctx, i);
    }
    Ok(inventory::flush_clearing_temp_pack(ctx))
}

fn clear(ctx: &mut Ctx, index: i64) {
    ctx.player
        .delete_record(System::TempPack, SLOTS, index, &mut ctx.uow);
}

/// Back in the plaza: the bag's items into the inventory, then the lost items by mail. Call
/// before the scene change's reply.
pub fn home(ctx: &mut Ctx) -> HandlerResult {
    unpack(ctx)?;
    mail_lost_items(ctx, true);
    Ok(())
}

/// The bag as the client has it.
fn whole(ctx: &Ctx) -> pb::TempPack {
    pb::TempPack {
        max_size: max_slots(ctx) as u32,
        item_infos: slots(ctx).into_iter().map(|(_, s)| s).collect(),
    }
}

pub fn discard(ctx: &mut Ctx, req: pb::TempPackItemDropReq) -> HandlerResult {
    let index = i64::from(req.index);
    let held = slots(ctx).into_iter().find(|(i, _)| *i == index);
    let Some((_, info)) = held else {
        return refuse(
            Status::BadReq,
            format!("exploration bag slot {index} is empty"),
        );
    };
    ensure!(
        !worn(&info),
        Status::BadReq,
        "item {} of exploration bag slot {index} is worn",
        info.item_id
    );
    clear(ctx, index);
    log!(
        ctx.shared.log,
        "temp-pack-discard",
        player = ctx.player.id(),
        item = info.item_id,
        n = stack_num(&info).unwrap_or(1),
        slot = index
    );
    let temp_pack = Some(whole(ctx));
    ctx.reply(&pb::TempPackItemDropRsp {
        status: Status::Ok as i32,
        temp_pack,
    });
    Ok(())
}

pub fn store(ctx: &mut Ctx, _req: pb::TempPackItemStoreReq) -> HandlerResult {
    let items = unpack(ctx)?;
    ctx.reply(&pb::TempPackItemStoreRsp {
        status: Status::Ok as i32,
        items,
    });
    Ok(())
}

pub fn sort(ctx: &mut Ctx, _req: pb::TempPackSortReq) -> HandlerResult {
    let mut held = slots(ctx);
    for (i, _) in &held {
        clear(ctx, *i);
    }
    let items = &ctx.data().items;
    held.sort_by_key(|(i, s)| {
        let quality = items.item(s.item_id).map_or(0, |c| c.quality);
        (s.item_tag, std::cmp::Reverse(quality), s.item_id, *i)
    });
    for (i, (_, mut s)) in (0..).zip(held) {
        s.temp_pack_index = i as u32;
        ctx.player
            .put_record(System::TempPack, SLOTS, i, &s, &mut ctx.uow);
    }
    let temp_pack = Some(whole(ctx));
    ctx.reply(&pb::TempPackSortRsp {
        status: Status::Ok as i32,
        temp_pack,
    });
    Ok(())
}

/// The weapon or armor piece waiting in the bag with this instance id, and its slot.
fn waiting(p: &PlayerState, (tag, id): (Tag, u32)) -> Option<(i64, pb::ItemInfo)> {
    let same = |s: &pb::ItemInfo| match &s.item {
        Some(Kind::Weapon(w)) => tag == Tag::Weapon && w.instance_id == id,
        Some(Kind::Armor(a)) => tag == Tag::Armor && a.instance_id == id,
        _ => false,
    };
    (p.record_ids(System::TempPack, SLOTS).into_iter())
        .filter_map(|i| Some((i, p.record(System::TempPack, SLOTS, i)?)))
        .find(|(_, s)| id != 0 && same(s))
}

/// A piece a character can wear: one of the inventory, or a weapon or armor piece waiting here.
/// (Whatever changes a piece itself looks in the inventory alone.)
pub fn wearable(p: &PlayerState, piece: (Tag, u32)) -> Option<Kind> {
    let owned = p.instance(piece.0, piece.1).and_then(|it| it.kind());
    owned.cloned().or_else(|| waiting(p, piece)?.1.item)
}

/// Changes a piece waiting here, in its slot; returns it as it is now.
pub fn change(
    ctx: &mut Ctx,
    piece: (Tag, u32),
    change: impl FnOnce(&mut pb::ItemInfo),
) -> Option<pb::ItemInfo> {
    let (index, mut info) = waiting(ctx.player, piece)?;
    change(&mut info);
    ctx.player
        .put_record(System::TempPack, SLOTS, index, &info, &mut ctx.uow);
    Some(info)
}

fn worn(info: &pb::ItemInfo) -> bool {
    match &info.item {
        Some(Kind::Weapon(w)) => w.wearer_id != 0,
        Some(Kind::Armor(a)) => a.wearer_id != 0,
        _ => false,
    }
}

/// Leaving the game: the lost items by mail, waiting in the mailbox.
pub fn left_the_game(ctx: &mut Ctx) {
    mail_lost_items(ctx, false);
}

/// What the drops left behind hold, one mail each; `tell`: with ReceiveMailNotice.
fn mail_lost_items(ctx: &mut Ctx, tell: bool) {
    let mut lost = chests::take_dropped(ctx);
    lost.extend(kill_drops::take_left(ctx));
    let n = lost.len();
    for reward in lost {
        let m = pb::MailBriefData {
            mail_id: mail::next_id(ctx),
            model_id: LEFTOVERS_MAIL,
            mail_state: pb::MailState::Unread as i32,
            send_time: unix_now(),
            content_type: pb::MailContentType::TextId as i32,
            overdue_day: LEFTOVERS_DAYS,
            reward,
            ..Default::default()
        };
        match tell {
            true => mail::put_and_notify(ctx, m),
            false => mail::put_quietly(ctx, &m),
        }
    }
    if n > 0 {
        log!(
            ctx.shared.log,
            "lost-items-mailed",
            player = ctx.player.id(),
            mails = n
        );
    }
}

/// Offers everything waiting here to `change`, which says whether it changed it; how many it did.
pub fn change_each(ctx: &mut Ctx, change: impl Fn(&mut pb::ItemInfo) -> bool) -> usize {
    let mut changed = 0;
    for index in ctx.player.record_ids(System::TempPack, SLOTS) {
        let Some(mut info) = ctx.player.record(System::TempPack, SLOTS, index) else {
            continue;
        };
        if change(&mut info) {
            ctx.player
                .put_record(System::TempPack, SLOTS, index, &info, &mut ctx.uow);
            changed += 1;
        }
    }
    changed
}
