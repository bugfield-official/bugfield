//! What characters wear: their equipment presets (a weapon, armor by slot, posters).
//!
//!   CharacterEquipUpdateReq{charId, equipmentPreset} -> {character, items}: replaces the
//!     preset of that index.  For the preset in use, every piece taken off loses its wearer,
//!     every piece in the preset is worn by the character (taken from whoever wore it), and
//!     `items` lists them all; `character` lists the character and each one that lost a piece to
//!     it (the client asks first: Tips_Bag_EquipItem_OtherCharacter).  If nothing changed,
//!     `items` is empty.  A battle weapon of any class may be worn (the client only warns:
//!     UICharacterSystem::Equip, Tips_Bag_EquipWeapon_NotSuitCharacter in a message box; the
//!     ultimate is then disabled, client-side), an armor piece only in its own slot (Armor
//!     NewEquipType), and each piece only once.  Anything else is BAD_REQ.  A piece waiting in the
//!     exploration bag is worn there (game::temp_pack).
//!     Then UPDATE_EQUIP for each changed character in the team, as for a gathering tool.

use std::collections::HashSet;

use super::quests::{Event, Gear};
use super::state::PlayerState;
use super::{Ctx, HandlerResult, quests, refuse, scene, temp_pack};
use crate::ensure;
use crate::gamedata::{BATTLE_SYSTEMS, GameData};
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag as Tag, SceneActionType, item_info::Item as Kind};

pub(super) type Piece = (Tag, u32);

/// The pieces a preset holds (tag, instance id).
pub(super) fn pieces(p: &pb::EquipmentPreset) -> Vec<Piece> {
    std::iter::once((Tag::Weapon, p.weapon))
        .chain(p.armors.iter().map(|a| (Tag::Armor, a.armor_id)))
        .chain(p.posters.iter().map(|x| (Tag::Poster, x.poster_id)))
        .filter(|(_, id)| *id != 0)
        .collect()
}

/// Why the player cannot wear this preset, if they cannot.
fn check(player: &PlayerState, data: &GameData, p: &pb::EquipmentPreset) -> HandlerResult {
    let all = pieces(p);
    ensure!(
        all.iter().collect::<HashSet<_>>().len() == all.len(),
        Status::BadReq,
        "a piece twice"
    );
    let mut slots = HashSet::new();
    for a in p.armors.iter() {
        ensure!(
            slots.insert(a.equip_type),
            Status::BadReq,
            "slot {} twice",
            a.equip_type
        );
    }
    let mut posters = HashSet::new();
    for x in p.posters.iter() {
        ensure!(
            posters.insert(x.poster_index),
            Status::BadReq,
            "poster slot {} twice",
            x.poster_index
        );
    }
    for (tag, id) in all {
        let fits = match temp_pack::wearable(player, (tag, id)) {
            Some(Kind::Weapon(w)) => data
                .weapon_system
                .get(&w.weapon_id)
                .is_some_and(|s| BATTLE_SYSTEMS.contains(s)),
            Some(Kind::Armor(a)) => p.armors.iter().any(|slot| {
                slot.armor_id == id
                    && data.equipment.armor_slot(a.armor_id) == Some(slot.equip_type())
            }),
            Some(Kind::Poster(_)) => true,
            _ => false,
        };
        ensure!(
            fits,
            Status::BadReq,
            "{tag:?} {id}: not owned or not for its slot"
        );
    }
    Ok(())
}

fn wearer(player: &PlayerState, piece: Piece) -> u32 {
    match temp_pack::wearable(player, piece) {
        Some(Kind::Weapon(w)) => w.wearer_id,
        Some(Kind::Armor(a)) => a.wearer_id,
        Some(Kind::Poster(x)) => x.wearer_id,
        _ => 0,
    }
}

/// Puts the piece on `who` (0: nobody) and returns the piece as it is now.
fn wear(ctx: &mut Ctx, (tag, id): Piece, who: u32) -> Option<pb::ItemInfo> {
    let put_on = |info: &mut pb::ItemInfo| match info.item.as_mut() {
        Some(Kind::Weapon(w)) => w.wearer_id = who,
        Some(Kind::Armor(a)) => a.wearer_id = who,
        Some(Kind::Poster(x)) => x.wearer_id = who,
        _ => {}
    };
    let Some(it) = ctx.player.instance(tag, id) else {
        return temp_pack::change(ctx, (tag, id), put_on);
    };
    let (row, mut info) = (it.row_id, it.info.clone());
    put_on(&mut info);
    ctx.player.set_item_info(row, info.clone(), &mut ctx.uow);
    Some(info)
}

/// Clears the piece from a preset.
pub(super) fn take_off(p: &mut pb::EquipmentPreset, (tag, id): Piece) {
    match tag {
        Tag::Weapon if p.weapon == id => p.weapon = 0,
        Tag::Armor => p
            .armors
            .iter_mut()
            .filter(|a| a.armor_id == id)
            .for_each(|a| a.armor_id = 0),
        Tag::Poster => (p.posters.iter_mut())
            .filter(|x| x.poster_id == id)
            .for_each(|x| x.poster_id = 0),
        _ => {}
    }
}

fn in_use(ch: &mut pb::Character) -> Option<&mut pb::EquipmentPreset> {
    let at = ch.in_use_equipment_preset_index;
    ch.equipment_presets
        .iter_mut()
        .find(|p| p.preset_index == at)
}

pub fn update(ctx: &mut Ctx, req: pb::CharacterEquipUpdateReq) -> HandlerResult {
    let Some(mut ch) = ctx.player.character(req.char_id).cloned() else {
        return refuse(Status::BadReq, format!("no character {}", req.char_id));
    };
    let new = req.equipment_preset.unwrap_or_default();
    let Some(at) = (ch.equipment_presets.iter()).position(|p| p.preset_index == new.preset_index)
    else {
        return refuse(Status::BadReq, format!("no preset {}", new.preset_index));
    };
    check(ctx.player, ctx.data(), &new)?;
    let old = std::mem::replace(&mut ch.equipment_presets[at], new.clone());
    let (before, after) = (pieces(&old), pieces(&new));
    let mut others: Vec<pb::Character> = Vec::new();
    let mut items = Vec::new();
    if new.preset_index == ch.in_use_equipment_preset_index && before != after {
        for &piece in before.iter().filter(|p| !after.contains(p)) {
            items.extend(wear(ctx, piece, 0));
        }
        for &piece in &after {
            let holder = wearer(ctx.player, piece);
            // Taken from the character who wore it.
            if holder != 0
                && holder != ch.character_id
                && let Some(mut other) = ctx.player.character(holder).cloned()
            {
                in_use(&mut other)
                    .into_iter()
                    .for_each(|p| take_off(p, piece));
                ctx.player.put_character(other.clone(), &mut ctx.uow);
                others.push(other);
            }
            items.extend(wear(ctx, piece, ch.character_id));
        }
    }
    let weapon_changed = old.weapon != new.weapon && !items.is_empty();
    ctx.player.put_character(ch.clone(), &mut ctx.uow);
    let changed: Vec<u32> = std::iter::once(ch.character_id)
        .filter(|_| weapon_changed)
        .chain(others.iter().map(|o| o.character_id))
        .collect();
    ctx.reply(&pb::CharacterEquipUpdateRsp {
        status: Status::Ok as i32,
        character: std::iter::once(ch).chain(others).collect(),
        items: (items.into_iter())
            .map(|info| pb::ItemDetail {
                main_item: Some(info),
                ..Default::default()
            })
            .collect(),
    });
    for char_id in changed {
        let slot = scene::team_slot(ctx, char_id, |full, sc| {
            (sc.weapon_id, sc.weapon_star) = (full.weapon_id, full.weapon_star)
        });
        if slot.is_some() {
            scene::announce(ctx, SceneActionType::UpdateEquip, slot);
        }
    }
    // What was put on, counted once per kind per request: a weapon swapped for another, an armor
    // piece, a poster.
    let put_on = |tag: Tag| after.iter().any(|p| p.0 == tag && !before.contains(p));
    let worn = [
        (Tag::Weapon, Gear::Weapon),
        (Tag::Armor, Gear::Armor),
        (Tag::Poster, Gear::Poster),
    ];
    for (_, gear) in worn.into_iter().filter(|(tag, _)| put_on(*tag)) {
        quests::on(ctx, Event::Equipped(gear));
    }
    Ok(())
}
