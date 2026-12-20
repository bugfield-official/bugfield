//! The bag: what the login PackNotice carries, and the paged battle equipment lists.
//!
//! The login PackNotice holds every item except battle equipment and pets, which the client
//! pages in with GetWeapon/GetArmor/GetPoster and GetPet (game::pets); equipment the team wears
//! is in the PackNotice too.

use std::collections::HashSet;

use super::state::{Item, PlayerState};
use super::{Ctx, HandlerResult};
use crate::gamedata::GameData;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag, item_info::Item as Kind};

/// A preset list (equipment or outfit) and the index in use: the preset with that index, else
/// the one at that position.
pub fn in_use<P>(presets: &[P], index: u32, index_of: impl Fn(&P) -> u32) -> Option<&P> {
    presets
        .iter()
        .find(|p| index_of(p) == index)
        .or_else(|| presets.get(index as usize))
}

pub fn equipment(ch: &pb::Character) -> Option<&pb::EquipmentPreset> {
    in_use(
        &ch.equipment_presets,
        ch.in_use_equipment_preset_index,
        |p| p.preset_index,
    )
}

pub fn outfit(ch: &pb::Character) -> Option<&pb::OutfitPreset> {
    in_use(&ch.outfit_presets, ch.in_use_outfit_preset_index, |p| {
        p.preset_index
    })
}

/// (bag tag, instance id) of the weapons, armor and posters the team wears.
pub fn equipped(player: &PlayerState) -> HashSet<(i32, u32)> {
    let mut out = HashSet::new();
    for cid in player.team() {
        let Some(eq) = player.character(cid).and_then(equipment) else {
            continue;
        };
        out.insert((EBagItemTag::Weapon as i32, eq.weapon));
        out.extend(
            eq.armors
                .iter()
                .map(|a| (EBagItemTag::Armor as i32, a.armor_id)),
        );
        out.extend(
            eq.posters
                .iter()
                .map(|p| (EBagItemTag::Poster as i32, p.poster_id)),
        );
    }
    out.retain(|(_, i)| *i != 0);
    out
}

fn in_login_pack(data: &GameData, it: &Item, equipped: &HashSet<(i32, u32)>) -> bool {
    let worn = |tag: EBagItemTag, inst: u32| equipped.contains(&(tag as i32, inst));
    match it.kind() {
        Some(Kind::Weapon(w)) => {
            !GameData::is_battle_system(data.weapon_system.get(&w.weapon_id).copied().unwrap_or(0))
                || worn(EBagItemTag::Weapon, w.instance_id)
        }
        Some(Kind::Armor(a)) => worn(EBagItemTag::Armor, a.instance_id),
        Some(Kind::Poster(p)) => worn(EBagItemTag::Poster, p.instance_id),
        Some(Kind::Pet(_)) => false,
        _ => true,
    }
}

pub fn pack_notice(ctx: &Ctx) -> pb::PackNotice {
    let player = &*ctx.player;
    let worn = equipped(player);
    pb::PackNotice {
        status: Status::Ok as i32,
        temp_pack_max_size: player
            .row
            .temp_pack_max
            .unwrap_or(ctx.shared.settings.temp_pack_max),
        items: player
            .items
            .iter()
            .filter(|it| in_login_pack(ctx.data(), it, &worn))
            .map(|it| pb::ItemDetail {
                main_item: Some(it.info.clone()),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

/// Indexes [start, end) of a list of `len` (end 0 = to the end).
pub fn page(len: usize, start: u32, end: u32) -> (usize, usize) {
    let end = if end == 0 {
        len
    } else {
        (end as usize).min(len)
    };
    ((start as usize).min(end), end)
}

/// Battle equipment of one weapon system (0 = all): GetWeapon/GetArmor.
fn battle_list<T: Clone>(
    ctx: &Ctx,
    tag: EBagItemTag,
    want: i32,
    pick: impl Fn(&Kind) -> Option<(&T, u32)>,
) -> Vec<T> {
    ctx.player
        .items_tagged(tag)
        .filter_map(|it| it.kind().and_then(&pick))
        .filter(|(_, system)| {
            GameData::is_battle_system(*system) && (want == 0 || *system as i32 == want)
        })
        .map(|(x, _)| x.clone())
        .collect()
}

pub fn get_weapons(ctx: &mut Ctx, req: pb::GetWeaponReq) -> HandlerResult {
    let systems = &ctx.data().weapon_system;
    let found = battle_list(
        ctx,
        EBagItemTag::Weapon,
        req.weapon_system_type,
        |k| match k {
            Kind::Weapon(w) => Some((w, systems.get(&w.weapon_id).copied().unwrap_or(0))),
            _ => None,
        },
    );
    let (s, e) = page(found.len(), req.start_index, req.end_index);
    let rsp = pb::GetWeaponRsp {
        status: Status::Ok as i32,
        total_num: found.len() as u32,
        end_index: e as u32,
        weapons: found[s..e].to_vec(),
    };
    ctx.reply(&rsp);
    Ok(())
}

pub fn get_armors(ctx: &mut Ctx, req: pb::GetArmorReq) -> HandlerResult {
    let systems = &ctx.data().armor_system;
    let found = battle_list(
        ctx,
        EBagItemTag::Armor,
        req.weapon_system_type,
        |k| match k {
            Kind::Armor(a) => Some((a, systems.get(&a.armor_id).copied().unwrap_or(0))),
            _ => None,
        },
    );
    let (s, e) = page(found.len(), req.start_index, req.end_index);
    let rsp = pb::GetArmorRsp {
        status: Status::Ok as i32,
        total_num: found.len() as u32,
        end_index: e as u32,
        armors: found[s..e].to_vec(),
    };
    ctx.reply(&rsp);
    Ok(())
}

pub fn get_posters(ctx: &mut Ctx, req: pb::GetPosterReq) -> HandlerResult {
    let found: Vec<pb::PosterInstance> = ctx
        .player
        .items_tagged(EBagItemTag::Poster)
        .filter_map(|it| match it.kind() {
            Some(Kind::Poster(p)) => Some(*p),
            _ => None,
        })
        .collect();
    let (s, e) = page(found.len(), req.start_index, req.end_index);
    let rsp = pb::GetPosterRsp {
        status: Status::Ok as i32,
        total_num: found.len() as u32,
        end_index: e as u32,
        posters: found[s..e].to_vec(),
    };
    ctx.reply(&rsp);
    Ok(())
}
