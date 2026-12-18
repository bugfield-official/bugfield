//! Dismantling weapons and armor into materials (gamedata::upgrades).
//!
//!   EquipDisassembleReq{weaponIds, armorIds} -> {items, weaponIds, armorIds}: the pieces gone,
//!     what they gave (summed), then the bag's new counts (PackNotice; an empty request OK,
//!     nothing).
//!     Each piece rolls its band's table: every item with its chance, a count from its least to
//!     its most. A weapon attachment on a dismantled weapon goes back to the bag (on no
//!     weapon). The pieces dismantled count for the quests ("Dismantle 1 Weapon", "Dismantle
//!     Weapons 50 times").
//! A piece that can't be dismantled (not the player's, locked, worn, a character's gathering
//! tool) is left: the others still go, and the answer is PARTIAL_EQUIP_DISASSEMBLE_FAILED
//! listing those that went. More pieces than Equip_Disassemble_MaxCount (100) in one request:
//! BAD_REQ, nothing dismantled.
//! A strengthened piece gives back what its band gives; the answer names no characters
//! (`character`: worn pieces stay).

use std::collections::BTreeSet;

use super::quests::{self, Event, Gear};
use super::state::PlayerState;
use super::{Ctx, HandlerResult, attachments, inventory, refuse};
use crate::gamedata::upgrades::Yield;
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, item_info::Item as Kind};

pub fn dismantle(ctx: &mut Ctx, req: pb::EquipDisassembleReq) -> HandlerResult {
    let weapons: BTreeSet<u32> = req.weapon_ids.iter().copied().collect();
    let armor: BTreeSet<u32> = req.armor_ids.iter().copied().collect();
    let max = ctx.data().upgrades.max_dismantle;
    if weapons.len() + armor.len() > max {
        return refuse(
            Status::BadReq,
            format!("{} pieces, at most {max}", weapons.len() + armor.len()),
        );
    }
    let data = ctx.shared.data.clone();
    let mut rows = Vec::new();
    let mut gains: Vec<(u32, i64)> = Vec::new();
    let (mut weapon_ids, mut armor_ids, mut kept) = (vec![], vec![], vec![]);
    for (tag, ids) in [(Tag::Weapon, &weapons), (Tag::Armor, &armor)] {
        for &id in ids {
            let Some((row, table)) = dismantlable(ctx.player, &data, tag, id) else {
                kept.push((tag, id));
                continue;
            };
            rows.push(row);
            gains.extend(roll(table));
            match tag {
                Tag::Weapon => weapon_ids.push(id),
                _ => armor_ids.push(id),
            }
        }
    }
    let items = inventory::grant(ctx, &gains)?;
    ctx.player.remove_items(&rows, &mut ctx.uow);
    for &w in &weapon_ids {
        attachments::unseat(ctx, w);
    }
    for (gear, n) in [
        (Gear::Weapon, weapon_ids.len()),
        (Gear::Armor, armor_ids.len()),
    ] {
        if n > 0 {
            quests::on(ctx, Event::Dismantled(gear, n as u32));
        }
    }
    log!(
        ctx.shared.log,
        "dismantled",
        player = ctx.player.id(),
        weapons = weapon_ids,
        armor = armor_ids,
        kept = kept
            .iter()
            .map(|(t, i)| format!("{t:?} {i}"))
            .collect::<Vec<_>>(),
        gains = gains
    );
    let status = if kept.is_empty() {
        Status::Ok
    } else {
        Status::PartialEquipDisassembleFailed
    };
    ctx.reply(&pb::EquipDisassembleRsp {
        status: status as i32,
        items,
        weapon_ids,
        armor_ids,
        ..Default::default()
    });
    Ok(())
}

/// A piece the player may dismantle: its bag row and what it gives.
fn dismantlable<'a>(
    player: &PlayerState,
    data: &'a crate::gamedata::GameData,
    tag: Tag,
    id: u32,
) -> Option<(i64, &'a [Yield])> {
    let it = player.instance(tag, id)?;
    let band = match it.kind()? {
        Kind::Weapon(w) if !w.is_lock && w.wearer_id == 0 && !is_tool_in_use(player, id) => {
            data.upgrades.weapon(w.weapon_id, w.property_index)?
        }
        Kind::Armor(a) if !a.is_lock && a.wearer_id == 0 => {
            data.upgrades.armor(a.armor_id, a.property_index)?
        }
        _ => return None,
    };
    Some((it.row_id, &band.dismantle))
}

/// Whether a character holds this weapon as their gathering tool.
fn is_tool_in_use(player: &PlayerState, instance_id: u32) -> bool {
    (player.characters.iter()).any(|c| c.gather_weapon == instance_id)
}

/// What one piece gives: each item with its chance, a count from its least to its most.
fn roll(table: &[Yield]) -> Vec<(u32, i64)> {
    (table.iter())
        .filter(|y| y.rate >= 1.0 || rand::random_bool(y.rate.clamp(0.0, 1.0)))
        .map(|y| {
            (
                y.item,
                rand::random_range(y.min.min(y.max)..=y.max.max(y.min)),
            )
        })
        .filter(|(_, n)| *n > 0)
        .collect()
}
