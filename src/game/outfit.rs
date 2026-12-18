//! Outfit presets: what each character wears, saved in the character (Character.outfitPresets).
//! An outfit's dye slots and dyes are dye/.
//! Each change is answered by echoing the request with status OK; a change to what a team
//! character wears is shown to everyone who sees the player (UPDATE_FASHION).
//!
//! Who wears what (Fashion table: each piece's slot, gender and the character it is made for):
//! a piece goes only in its own slot, a character wears pieces of their gender and the
//! unisex ones, and of the exclusive pieces only their own. Soul of Cross-dressing (global
//! buff 481) lets any character wear every female piece, other characters' exclusives too;
//! Roseheart (491) every male piece. Refused: a piece not owned FAIL; in another slot, or
//! another character's exclusive, OUTFIT_TYPE_DIFFER; of the other gender
//! OUTFIT_SEX_TYPE_DIFFER; a dye scheme not open OUTFIT_SCHEME_INDEX_NOT_UNLOCK.  When either
//! buff ends, the pieces only it allowed come off every preset of every character (the slot
//! left empty), and a worn look that changed is shown.

use super::{Ctx, HandlerResult, bag, buffs, character, quests, scene};
use crate::gamedata::potions::{CROSS_DRESSING, ROSEHEART};
use crate::log;
use crate::proto::Status;
use crate::proto::pb::{self, SceneActionType};

/// ESexType of pieces and characters.
const MALE: i32 = 1;
const FEMALE: i32 = 2;

/// The buffs that open every piece of one gender: (buff, gender).
const OPENERS: [(u32, i32); 2] = [(CROSS_DRESSING, FEMALE), (ROSEHEART, MALE)];

/// Whether the buff is one that opens a gender's pieces.
pub fn opens_pieces(buff_id: u32) -> bool {
    OPENERS.iter().any(|&(b, _)| b == buff_id)
}

/// Why the character may not wear the piece in the slot (its EFashionType), if they may not.
fn may_wear(ctx: &Ctx, char_id: u32, slot: usize, piece: u32) -> Option<Status> {
    let data = ctx.data();
    let Some(f) = data.fashion.get(&piece) else {
        return Some(Status::OutfitTypeDiffer);
    };
    if usize::try_from(f.slot).ok() != Some(slot) {
        return Some(Status::OutfitTypeDiffer);
    }
    let opened = (OPENERS.iter()).any(|&(b, sex)| sex == f.sex && buffs::has_global(ctx, b));
    let own_sex = data.characters.get(&char_id).map(|c| c.sex);
    if f.sex != 0 && Some(f.sex) != own_sex && !opened {
        return Some(Status::OutfitSexTypeDiffer);
    }
    if f.only.is_some_and(|c| c != char_id) && !opened {
        return Some(Status::OutfitTypeDiffer);
    }
    None
}

/// Why the character cannot wear the preset, if they cannot.
pub fn check_preset(ctx: &Ctx, char_id: u32, preset: &pb::OutfitPreset) -> Option<Status> {
    for (slot_type, slot) in character::SLOTS.iter().enumerate() {
        let id = (slot.item)(preset);
        if id == 0 {
            continue;
        }
        let Some(schemes) = character::outfit_schemes(ctx.player, id) else {
            return Some(Status::Fail);
        };
        if let Some(why) = may_wear(ctx, char_id, slot_type, id) {
            return Some(why);
        }
        let idx = (slot.scheme)(preset);
        if !schemes
            .iter()
            .any(|d| d.scheme_index == idx && d.is_un_lock)
        {
            return Some(Status::OutfitSchemeIndexNotUnlock);
        }
    }
    None
}

pub fn preset_update(ctx: &mut Ctx, req: pb::OutfitPresetUpdateReq) -> HandlerResult {
    let preset = req.preset.unwrap_or_default();
    let why = match ctx.player.character(req.char_id) {
        None => Some(Status::CfgNotFound),
        Some(_) => check_preset(ctx, req.char_id, &preset),
    };
    if let Some(status) = why {
        log!(
            ctx.shared.log,
            "outfit-refused",
            player = ctx.player.id(),
            char = req.char_id,
            why = status.as_str_name()
        );
        ctx.reply(&pb::OutfitPresetUpdateRsp {
            status: status as i32,
            char_id: req.char_id,
            ..Default::default()
        });
        return Ok(());
    }
    let mut ch = ctx
        .player
        .character(req.char_id)
        .cloned()
        .expect("checked above");
    match ch
        .outfit_presets
        .iter_mut()
        .find(|p| p.preset_index == preset.preset_index)
    {
        Some(p) => *p = preset,
        None => ch.outfit_presets.push(preset),
    }
    let worn = bag::outfit(&ch).map(|p| p.preset_index) == Some(preset.preset_index);
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&pb::OutfitPresetUpdateRsp {
        status: Status::Ok as i32,
        char_id: req.char_id,
        preset: Some(preset),
    });
    if worn {
        show(ctx, req.char_id);
    }
    // OutfitPresetUpdateReq moves "Equip Fashion once" (522006).
    quests::on(ctx, quests::Event::OutfitWorn);
    Ok(())
}

/// Others in the scene see the character's new look (UPDATE_FASHION: the character's
/// team slot with its outfit), if it is in the team.
fn show(ctx: &mut Ctx, char_id: u32) {
    let slot = scene::team_slot(ctx, char_id, |full, sc| {
        sc.outfit_preset = full.outfit_preset.clone()
    });
    if slot.is_some() {
        scene::announce(ctx, SceneActionType::UpdateFashion, slot);
    }
}

pub fn preset_switch(ctx: &mut Ctx, req: pb::OutfitPresetSwitchReq) -> HandlerResult {
    let ch = ctx.player.character(req.char_id).filter(|ch| {
        bag::in_use(&ch.outfit_presets, req.use_preset_index, |p| p.preset_index).is_some()
    });
    let Some(mut ch) = ch.cloned() else {
        ctx.reply(&pb::OutfitPresetSwitchRsp {
            status: Status::CfgNotFound as i32,
            char_id: req.char_id,
            ..Default::default()
        });
        return Ok(());
    };
    ch.in_use_outfit_preset_index = req.use_preset_index;
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&pb::OutfitPresetSwitchRsp {
        status: Status::Ok as i32,
        char_id: req.char_id,
        use_preset_index: req.use_preset_index,
    });
    show(ctx, req.char_id);
    Ok(())
}

pub fn hide_switch(ctx: &mut Ctx, req: pb::OutfitHideSwitchReq) -> HandlerResult {
    let mut ch = match ctx.player.character(req.char_id) {
        Some(ch) if bag::outfit(ch).is_some() => ch.clone(),
        _ => {
            ctx.reply(&pb::OutfitHideSwitchRsp {
                status: Status::CfgNotFound as i32,
                char_id: req.char_id,
                ..Default::default()
            });
            return Ok(());
        }
    };
    let idx = ch.in_use_outfit_preset_index;
    let pos = ch
        .outfit_presets
        .iter()
        .position(|p| p.preset_index == idx)
        .unwrap_or(idx as usize);
    ch.outfit_presets[pos].outfit_hide_info = req.hide_info;
    ctx.player.put_character(ch, &mut ctx.uow);
    ctx.reply(&pb::OutfitHideSwitchRsp {
        status: Status::Ok as i32,
        char_id: req.char_id,
        hide_info: req.hide_info,
    });
    show(ctx, req.char_id);
    Ok(())
}

/// Pieces no longer allowed (a buff that opened them ended) taken off every preset of every
/// character; each worn look that changed is shown when `tell`.
pub fn take_off_closed(ctx: &mut Ctx, tell: bool) {
    for mut ch in ctx.player.characters.clone() {
        let id = ch.character_id;
        let worn = bag::outfit(&ch).map(|p| p.preset_index);
        let mut worn_changed = false;
        let mut taken = Vec::new();
        for p in &mut ch.outfit_presets {
            for (slot_type, slot) in character::SLOTS.iter().enumerate() {
                let piece = (slot.item)(p);
                if piece != 0 && may_wear(ctx, id, slot_type, piece).is_some() {
                    (slot.clear)(p);
                    worn_changed |= Some(p.preset_index) == worn;
                    taken.push(piece);
                }
            }
        }
        if taken.is_empty() {
            continue;
        }
        log!(
            ctx.shared.log,
            "outfit-taken-off",
            player = ctx.player.id(),
            char = id,
            pieces = taken
        );
        ctx.player.put_character(ch, &mut ctx.uow);
        if tell && worn_changed {
            show(ctx, id);
        }
    }
}
