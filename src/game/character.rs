//! Characters: the team, each character's gathering tool, and how a team looks in a scene.
//!
//! UpdateTeamReq and CharacterGatherWeaponUpdateReq are answered with
//! status only; the player and everyone who sees them then get UPDATE_TEAM (the whole team) or
//! UPDATE_EQUIP (that character's slot: weapon and gathering tool). An empty team is refused
//! with BAD_REQ, an unknown character with CharNotExist. Character.gatherWeapon holds
//! the tool's weapon instance id (0 = none); a scene shows its weapon id.

use std::collections::HashSet;

use super::state::PlayerState;
use super::world::vector;
use super::{Ctx, HandlerResult, bag, quests, refuse, scene, temp_pack};
use crate::ensure;
use crate::gamedata::{GATHER_SYSTEM, GameData};
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, EBagItemTag, SceneActionType, item_info::Item as Kind};
use crate::store::Vec3;

/// Why these character ids are not a team the player can field, if they are not. `wrong`: the
/// status of a team without a leader, or with a character twice.
pub fn check_team(
    player: &PlayerState,
    team: [u32; 3],
    max_size: usize,
    wrong: Status,
) -> HandlerResult {
    let chosen: Vec<u32> = team.iter().copied().filter(|c| *c != 0).collect();
    ensure!(team[0] != 0, wrong, "no leader");
    ensure!(
        chosen.iter().collect::<HashSet<_>>().len() == chosen.len(),
        wrong,
        "a character twice"
    );
    ensure!(
        chosen.len() <= max_size,
        Status::DungeonTeamFull,
        "more than {max_size} characters"
    );
    let missing: Vec<u32> = chosen
        .into_iter()
        .filter(|c| !player.owns_character(*c))
        .collect();
    ensure!(
        missing.is_empty(),
        Status::CharNotExist,
        "not owned: {missing:?}"
    );
    Ok(())
}

/// Weapon id of an owned gathering tool, by instance id.
pub fn gather_weapon_id(player: &PlayerState, data: &GameData, instance_id: u32) -> Option<u32> {
    match player.instance(EBagItemTag::Weapon, instance_id)?.kind()? {
        Kind::Weapon(w) if data.weapon_system.get(&w.weapon_id) == Some(&GATHER_SYSTEM) => {
            Some(w.weapon_id)
        }
        _ => None,
    }
}

pub fn update_team(ctx: &mut Ctx, req: pb::UpdateTeamReq) -> HandlerResult {
    let team = [req.char1, req.char2, req.char3];
    check_team(ctx.player, team, 3, Status::BadReq)?;
    // The client asks to recall a placed character before it leads ("placed in Rota Plaza").
    ensure!(
        !super::garden::is_placed(ctx.player, team[0]),
        Status::CharacterPlaced,
        "captain {} is placed in the plaza",
        team[0]
    );
    let captain_before = ctx.player.row.team[0];
    ctx.player.set_team(team, &mut ctx.uow);
    if team[0] != captain_before {
        quests::on(ctx, quests::Event::CaptainSwitched);
    }
    ctx.quests.state_changed(); // The team's size
    log!(
        ctx.shared.log,
        "team-update",
        player = ctx.player.id(),
        team = team
    );
    ctx.reply(&pb::UpdateTeamRsp {
        status: Status::Ok as i32,
    });
    // Others see the whole new team where the player stands (UPDATE_TEAM).
    let shown = scene_team(
        ctx.player,
        ctx.data(),
        &team,
        ctx.session.pos,
        ctx.session.rot,
    );
    scene::announce(ctx, SceneActionType::UpdateTeam, Some(shown));
    Ok(())
}

pub fn gather_weapon_update(
    ctx: &mut Ctx,
    req: pb::CharacterGatherWeaponUpdateReq,
) -> HandlerResult {
    let Some(mut ch) = ctx.player.character(req.character_id).cloned() else {
        return refuse(Status::CharNotExist, "no such character");
    };
    ensure!(
        req.weapon_id == 0 || gather_weapon_id(ctx.player, ctx.data(), req.weapon_id).is_some(),
        Status::GatherWeaponTypeDiffer,
        "not an owned gathering tool: {}",
        req.weapon_id
    );
    ch.gather_weapon = req.weapon_id;
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&pb::CharacterGatherWeaponUpdateRsp {
        status: Status::Ok as i32,
    });
    // UPDATE_EQUIP: the character's slot with its weapon and gathering tool.
    let slot = scene::team_slot(ctx, req.character_id, |full, sc| {
        (sc.weapon_id, sc.gather_weapon) = (full.weapon_id, full.gather_weapon)
    });
    if slot.is_some() {
        scene::announce(ctx, SceneActionType::UpdateEquip, slot);
    }
    Ok(())
}

// --- outfit slots ---------------------------------------------------------------------------

/// One outfit slot: OutfitPreset (item id, dye scheme index) -> SceneCharacterOutfitPreset
/// (item id, dye scheme).
pub struct Slot {
    pub item: fn(&pb::OutfitPreset) -> u32,
    pub scheme: fn(&pb::OutfitPreset) -> u32,
    pub show: fn(&mut pb::SceneCharacterOutfitPreset, u32, Option<pb::OutfitDyeScheme>),
    /// The slot emptied (no piece, dye scheme 0).
    pub clear: fn(&mut pb::OutfitPreset),
}

macro_rules! slots {
    ($(($id:ident, $idx:ident, $dye:ident)),* $(,)?) => {
        &[$(Slot {
            item: |p| p.$id,
            scheme: |p| p.$idx,
            show: |o, v, d| { o.$id = v; o.$dye = d; },
            clear: |p| { p.$id = 0; p.$idx = 0; },
        }),*]
    };
}

/// The slots in EFashionType order: a slot's index is the type of piece it takes.
pub const SLOTS: &[Slot] = slots![
    (hat, hat_dye_scheme_index, hat_dye_scheme),
    (hair, hair_dye_scheme_index, hair_dye_scheme),
    (clothes, clothes_dye_scheme_index, cloth_dye_scheme),
    (ornament, ornament_dye_scheme_index, orn_dye_scheme),
    (pend_top, pend_top_dye_scheme_index, pend_top_dye_scheme),
    (
        pend_chest,
        pend_chest_dye_scheme_index,
        pend_chest_dye_scheme
    ),
    (
        pend_pelvis,
        pend_pelvis_dye_scheme_index,
        pend_pelvis_dye_scheme
    ),
    (
        pend_up_face,
        pend_up_face_dye_scheme_index,
        pend_up_face_dye_scheme
    ),
    (
        pend_down_face,
        pend_down_face_dye_scheme_index,
        pend_down_face_dye_scheme
    ),
    (
        pend_left_hand,
        pend_left_hand_dye_scheme_index,
        pend_left_hand_dye_scheme
    ),
    (
        pend_right_hand,
        pend_right_hand_dye_scheme_index,
        pend_right_hand_dye_scheme
    ),
    (
        pend_left_foot,
        pend_left_foot_dye_scheme_index,
        pend_left_foot_dye_scheme
    ),
    (
        pend_right_foot,
        pend_right_foot_dye_scheme_index,
        pend_right_foot_dye_scheme
    ),
];

/// The dye schemes of an owned outfit.
pub fn outfit_schemes(player: &PlayerState, outfit_id: u32) -> Option<&[pb::OutfitDyeScheme]> {
    player.items_of(outfit_id).find_map(|it| match it.kind() {
        Some(Kind::Outfit(o)) => Some(o.dye_schemes.as_slice()),
        _ => None,
    })
}

// --- how a team looks in a scene (SceneTeam: field entry, dungeon entry) ---------------------

fn scene_outfit(player: &PlayerState, preset: &pb::OutfitPreset) -> pb::SceneCharacterOutfitPreset {
    let mut out = pb::SceneCharacterOutfitPreset::default();
    for slot in SLOTS {
        let id = (slot.item)(preset);
        if id == 0 {
            continue;
        }
        let idx = (slot.scheme)(preset);
        let dye = outfit_schemes(player, id)
            .and_then(|s| s.iter().find(|d| d.scheme_index == idx))
            .cloned();
        (slot.show)(&mut out, id, dye);
    }
    out.hide_info = preset.outfit_hide_info;
    out
}

fn scene_character(
    player: &PlayerState,
    data: &GameData,
    ch: &pb::Character,
) -> pb::SceneCharacter {
    let mut sc = pb::SceneCharacter {
        char_id: ch.character_id,
        outfit_preset: bag::outfit(ch).map(|p| scene_outfit(player, p)),
        character_appearance: ch.character_appearance,
        char_lv: ch.level,
        char_star: ch.star,
        char_break_lv: ch.max_level,
        ..Default::default()
    };
    if ch.gather_weapon != 0 {
        sc.gather_weapon = gather_weapon_id(player, data, ch.gather_weapon).unwrap_or(0);
    }
    let Some(eq) = bag::equipment(ch) else {
        return sc;
    };
    if let Some(Kind::Weapon(w)) = temp_pack::wearable(player, (EBagItemTag::Weapon, eq.weapon)) {
        sc.weapon_id = w.weapon_id;
        sc.weapon_star = w.star;
        let ins = player
            .items_tagged(EBagItemTag::Inscription)
            .find_map(|it| match it.kind() {
                Some(Kind::Inscription(x)) if x.weapon_instance_id == w.instance_id => Some(x),
                _ => None,
            });
        if let Some(ins) = ins {
            sc.inscription_id = ins.inscription_id;
            sc.inscription_lv = ins.level;
        }
    }
    for a in &eq.armors {
        let piece = (EBagItemTag::Armor, a.armor_id);
        if let Some(Kind::Armor(ai)) = temp_pack::wearable(player, piece) {
            // armorStar is the piece's strengthen level.
            sc.armors.push(pb::BaseArmor {
                armor_id: ai.armor_id,
                armor_star: ai.strength_level,
            });
        }
    }
    for x in &eq.posters {
        if let Some(Kind::Poster(pi)) = player
            .instance(EBagItemTag::Poster, x.poster_id)
            .and_then(|i| i.kind())
        {
            sc.posters.push(pb::BasePoster {
                poster_id: pi.poster_id,
                poster_star: pi.star,
            });
        }
    }
    sc
}

/// These characters as others see them: outfit, gear, levels; all at `pos`/`rot` if given.
pub fn scene_team(
    player: &PlayerState,
    data: &GameData,
    char_ids: &[u32],
    pos: Option<Vec3>,
    rot: Option<Vec3>,
) -> pb::SceneTeam {
    let mut slots = char_ids
        .iter()
        .filter(|c| **c != 0)
        .filter_map(|c| player.character(*c))
        .map(|ch| {
            let mut sc = scene_character(player, data, ch);
            sc.pos = pos.map(vector);
            sc.rot = rot.map(vector);
            sc
        });
    pb::SceneTeam {
        char1: slots.next(),
        char2: slots.next(),
        char3: slots.next(),
    }
}

/// Every item a character wears (weapons, armor, posters with a wearer), as the character
/// screen asks for them all at once.
pub fn all_equipment(ctx: &mut Ctx, _req: pb::GetAllCharacterEquipReq) -> HandlerResult {
    let worn = |k: &Kind| match k {
        Kind::Weapon(w) => w.wearer_id != 0,
        Kind::Armor(a) => a.wearer_id != 0,
        Kind::Poster(p) => p.wearer_id != 0,
        _ => false,
    };
    let items = [EBagItemTag::Weapon, EBagItemTag::Armor, EBagItemTag::Poster]
        .into_iter()
        .flat_map(|t| ctx.player.items_tagged(t))
        .filter(|it| it.kind().is_some_and(worn))
        .map(|it| pb::ItemDetail {
            main_item: Some(it.info.clone()),
            ..Default::default()
        })
        .collect();
    ctx.reply(&pb::GetAllCharacterEquipRsp {
        status: Status::Ok as i32,
        items,
    });
    Ok(())
}
