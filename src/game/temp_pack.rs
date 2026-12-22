//! The exploration bag (TempPack):
//!
//!   - what a field pickup gives waits here, currency apart (straight into the bag): each slot
//!     one item, a stack or a whole weapon / armor piece, at its slot index (ItemInfo.
//!     tempPackIndex, from 0); shown with packType TempPack in the pickup's reply and in its
//!     PackNotice (the amount picked).  A stack of an item already waiting joins its slot.
//!   - the bag holds the player's temp_pack_max slots (30, plus more for each Atlas bag box;
//!     game::atlas), and the nature of the pet that follows adds or takes some (game::pets); a
//!     pickup that needs one more is TEMP_PACK_IS_FULL (the client: "Unable to pick it up: your
//!     exploration bag is full").
//!   - back in the plaza (ChangeSceneChannel to 9999), before the reply: the bag's items move
//!     into the inventory with one PackNotice{isClearTempPack} of their new totals, then the
//!     lost items come by mail; then the scene change's reply.
//!   - lost items: what the drops left behind hold (a kill's drop on the ground, a dropped
//!     chest, opened or not, a dungeon chest's leftovers), one mail each (model 2, Mail table:
//!     30 days; ReceiveMailNotice), gear as it was rolled, in the order they dropped (the
//!     chests', then the kills').  Leaving the game with drops behind mails them the same way,
//!     waiting in the mailbox.  A field's own chests keep what they hold.
//!
//! Not built: the bag's own requests (TempPackItemDrop/Store/Sort/WearEquip), and gathering's
//! pickups (GatherReq).

use super::{Ctx, Refused, chests, inventory, kill_drops, mail, pets, refuse};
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
/// does.
fn max_slots(ctx: &Ctx) -> usize {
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

/// Back in the plaza: the bag's items into the inventory (PackNotice{isClearTempPack}), then the
/// lost items by mail. Call before the scene change's reply.
pub fn home(ctx: &mut Ctx) -> Result<(), Refused> {
    let held = slots(ctx);
    if !held.is_empty() {
        let items: Vec<pb::ItemInfo> = held
            .iter()
            .map(|(_, s)| pb::ItemInfo {
                temp_pack_index: 0,
                ..s.clone()
            })
            .collect();
        inventory::grant_rolled(ctx, items)?;
        for (i, _) in &held {
            ctx.player
                .delete_record(System::TempPack, SLOTS, *i, &mut ctx.uow);
        }
        inventory::flush_clearing_temp_pack(ctx);
    }
    mail_lost_items(ctx, true);
    Ok(())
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
