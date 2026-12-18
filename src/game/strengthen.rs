//! Strengthening weapons and armor (gamedata::upgrades): one level at a time, each level's items
//! paid; the stats it adds are the client's to show from the tables. The piece's rolls and
//! random properties stay as dropped (game::equipment).
//!
//!   WeaponStrengthReq{weaponInstanceId} -> {weaponInstanceId, strengthLevel}: the new level,
//!     then the bag's spent items (PackNotice) and the quests it moved ("Ascend Weapon" and
//!     "Enhance Equipment" each +1).
//!   ArmorStrengthReq{armorInstanceId} -> {armorInstanceId, strengthLevel}: the same for armor
//!     ("Ascend Armor" and "Enhance Equipment").
//! Refused: no piece named, or not the player's, BAD_REQ; at the last level of its band
//! WEAPON_MAX_STRENGTH_LEVEL / ARMOR_MAX_STRENGTH_LEVEL; the items lacking ITEM_NOT_ENOUGH.
//! Not built: the account's achievement book (AchieveNotice) counting it.

use super::quests::{self, Event, Gear};
use super::{Ctx, HandlerResult, inventory, refuse};
use crate::gamedata::upgrades::Band;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, item_info::Item as Kind};

pub fn weapon(ctx: &mut Ctx, req: pb::WeaponStrengthReq) -> HandlerResult {
    let level = strengthen(ctx, Gear::Weapon, req.weapon_instance_id)?;
    ctx.reply(&pb::WeaponStrengthRsp {
        status: Status::Ok as i32,
        weapon_instance_id: req.weapon_instance_id,
        strength_level: level,
    });
    Ok(())
}

pub fn armor(ctx: &mut Ctx, req: pb::ArmorStrengthReq) -> HandlerResult {
    let level = strengthen(ctx, Gear::Armor, req.armor_instance_id)?;
    ctx.reply(&pb::ArmorStrengthRsp {
        status: Status::Ok as i32,
        armor_instance_id: req.armor_instance_id,
        strength_level: level,
    });
    Ok(())
}

/// Strengthens a piece one level and returns its new level.
fn strengthen(ctx: &mut Ctx, gear: Gear, instance_id: u32) -> Result<u32, super::Refused> {
    let tag = match gear {
        Gear::Weapon => Tag::Weapon,
        _ => Tag::Armor,
    };
    let Some(it) = (instance_id != 0)
        .then(|| ctx.player.instance(tag, instance_id))
        .flatten()
    else {
        return refuse(Status::BadReq, format!("no {gear:?} {instance_id}"));
    };
    let (row_id, mut info) = (it.row_id, it.info.clone());
    let data = ctx.shared.data.clone();
    let (band, level, at_max) = match info.item.as_ref() {
        Some(Kind::Weapon(w)) => (
            data.upgrades.weapon(w.weapon_id, w.property_index),
            w.strength_level,
            Status::WeaponMaxStrengthLevel,
        ),
        Some(Kind::Armor(a)) => (
            data.upgrades.armor(a.armor_id, a.property_index),
            a.strength_level,
            Status::ArmorMaxStrengthLevel,
        ),
        _ => {
            return refuse(
                Status::BadReq,
                format!("{gear:?} {instance_id} has no data"),
            );
        }
    };
    let next = level + 1;
    let Some(cost) = band.and_then(|b: &Band| b.cost(next)).map(<[_]>::to_vec) else {
        return refuse(
            at_max,
            format!("{gear:?} {instance_id} at level {level}, its last"),
        );
    };
    inventory::spend(ctx, &cost)?;
    match info.item.as_mut() {
        Some(Kind::Weapon(w)) => w.strength_level = next,
        Some(Kind::Armor(a)) => a.strength_level = next,
        _ => unreachable!("checked above"),
    }
    ctx.player.set_item_info(row_id, info, &mut ctx.uow);
    quests::on(ctx, Event::Strengthened(gear));
    log!(
        ctx.shared.log,
        "strengthened",
        player = ctx.player.id(),
        gear = format!("{gear:?}"),
        instance = instance_id,
        level = next,
        cost = cost
    );
    Ok(next)
}
