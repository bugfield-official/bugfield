//! Dyeing outfits: an outfit's dye slots and the dyes themselves (UIFashionSystem).
//!
//! Slots: an outfit has Fashion_ColoringPlan_Count (5) dye slots, its OutfitDyeScheme list; a
//! new outfit has slot 0, open. A duplicate of an owned outfit adds the next slot, closed
//! (main data: slots `{isUnLock: false}` after the open ones), which the client shows with
//! an unlock mark and opens for free; a slot not there yet is bought:
//!   OutfitDyeUnlockIndexReq{outfitId, index} -> OK; no slot there (an outfit without a
//!     duplicate) OUTFIT_SCHEME_INDEX_NOT_UNLOCK, open already
//!     OUTFIT_SCHEME_INDEX_HAS_UNLOCKED, past the last BAD_REQ
//!   GenericGameAReq{5 PaymentAddDyeScheme, [outfitId]} -> the next slot, open, for
//!     Fashion_ColoringPlan_Price (100 Starstones); all there BAD_REQ
//! Sewing an outfit the player owns also gives 10 Skin Coupons (item 107; the client's tip
//! "Weaving an outfit you already own unlocks an extra dye preset slot and grants 10 Appearance
//! Coupons"). A duplicate when all 5 slots are there is "converted" (client tip) into an item no
//! table names: not built.
//!
//! Dyeing:
//!   OutfitColorantSelectReq{outfitId, colorantItemId} -> the colorant chosen for the outfit (kept
//!     as main data's unSaveOutfitDyeScheme); a random one answers its palette, OutfitDyeParam
//!     {pictureId, 64 numbers}, the same each time until refreshed:
//!   GenericGameAReq{7 ResetDyeParameter, [outfitId]} -> new numbers next time (the client then
//!     selects again; it also sends this when the dye screen closes)
//!   OutfitDyeReq{outfitId, uvy, pos, schemeIndex, addRateColorIndex, specifyColor} -> one
//!     colorant used (PackNotice), the colour and the dye count (totalGuaranteeDyeNum; the
//!     client shows at most Fashion_DyeStuff_Num = 5): every dye adds one below 5; at 5 or more
//!     a custom colour still adds one (5 -> 14), a fixed colorant adds none and a random one is
//!     the sure dye, which empties it. A fixed colorant gives its colour; a random one gives one
//!     of the colours the client offers on row uvy (swirl.rs): the chosen one
//!     (addRateColorIndex, from 1) with Fashion_dye_ProbabilityAdd (10%) more chance, and for
//!     certain once the count is full, which empties it. specifyColor: that colour, for the
//!     chosen colorant AND Fashion_Customize_Color_Price (one 401 and 100 Starstones); never
//!     the sure one, so the count only grows.
//!   OutFitDyeSaveReq{outfitId, schemeIndex, pos, isSaveDyeResult} -> keeps the colour in the
//!     slot (answered with it; no PackNotice) or drops it (OK alone); either way the dye counts
//!     for quests (the QuestNotice after this reply)
//!   OutfitRandomColorReq{outfitId, uvy} -> one of the row's colours, nothing used (the client
//!     never sends it)
//!   PhotoShareCopyFashionDyeReq{outfit{outfitId, dyeSchemes}} -> a shared photo's colours into
//!     that slot of the player's outfit, for PhotoWall_CopyDye_Currency (50 Starstones). The
//!     photo itself is not checked (no photo server: OUTFIT_TYPE_DIFFER / OUTFIT_SEX_TYPE_DIFFER,
//!     the photo's outfit unlike the player's, are not mapped)
//! Refusals: an empty request BAD_REQ, a dye position past 6 or (copied) a colour list with one
//! twice or a channel past 255 BAD_REQ, an outfit not owned CFG_NOT_FOUND, a closed slot
//! OUTFIT_SCHEME_INDEX_NOT_UNLOCK, no colorant chosen or nothing to keep NOT_DYE, a random dye
//! without a chosen colour RANDOM_DYE_STUFF_NOT_RANDOM_COLOR, too few colorants or Starstones
//! ITEM_NOT_ENOUGH.

pub mod fix64;
pub mod swirl;

use super::{Ctx, HandlerResult, Refused, character, inventory, quests, refuse};
use crate::proto::{Status, pb};
use crate::store::System;
use crate::{ensure, log};

/// Kinds of dye records: the random palette, the dye in hand.
const PALETTE: i64 = 0;
const UNSAVED: i64 = 1;
/// Dyes counted towards the next sure one.
const COUNT: &str = "dye_count";
/// Skin Coupons for sewing an outfit already owned.
const SKIN_COUPON: u32 = 107;
const SEWN_DUPLICATE_COUPONS: i64 = 10;
/// GenericGameAReq ids
pub const BUY_SLOT: u32 = 5;
pub const NEW_PALETTE: u32 = 7;

// --- slots --------------------------------------------------------------------------------

fn slot(schemes: &[pb::OutfitDyeScheme], index: u32) -> Option<&pb::OutfitDyeScheme> {
    schemes.iter().find(|s| s.scheme_index == index)
}

fn is_open(schemes: &[pb::OutfitDyeScheme], index: u32) -> bool {
    slot(schemes, index).is_some_and(|s| s.is_un_lock)
}

/// An owned outfit's slots; an empty request (outfit 0) is BAD_REQ.
fn schemes(ctx: &Ctx, outfit: u32) -> Result<Vec<pb::OutfitDyeScheme>, Refused> {
    ensure!(outfit != 0, Status::BadReq, "no outfit named");
    match character::outfit_schemes(ctx.player, outfit) {
        Some(s) => Ok(s.to_vec()),
        None => refuse(Status::CfgNotFound, format!("outfit {outfit} is not owned")),
    }
}

/// Change an outfit's slots (shown in the PackNotice when `notify`).
fn edit(ctx: &mut Ctx, outfit: u32, notify: bool, f: impl FnOnce(&mut Vec<pb::OutfitDyeScheme>)) {
    let Some(it) = ctx.player.items_of(outfit).next() else {
        return;
    };
    let (row, mut info) = (it.row_id, it.info.clone());
    let Some(pb::item_info::Item::Outfit(o)) = info.item.as_mut() else {
        return;
    };
    f(&mut o.dye_schemes);
    o.dye_schemes.sort_by_key(|s| s.scheme_index);
    ctx.player.set_item_info(row, info, &mut ctx.uow);
    if notify {
        ctx.bag.row(row);
    }
}

/// The index an owned outfit's next slot would have, if it may have one more.
fn next_slot(ctx: &Ctx, outfit: u32) -> Option<u32> {
    let slots = ctx.data().dye.slots;
    character::outfit_schemes(ctx.player, outfit)
        .map(|s| s.len() as u32)
        .filter(|&n| n < slots)
}

fn add_slot(ctx: &mut Ctx, outfit: u32, index: u32, open: bool) {
    edit(ctx, outfit, true, |s| {
        s.push(pb::OutfitDyeScheme {
            scheme_index: index,
            is_un_lock: open,
            ..Default::default()
        })
    });
}

/// A duplicate of an owned outfit adds its next slot, closed; false when all are there.
pub fn duplicate(ctx: &mut Ctx, outfit: u32) -> bool {
    let next = next_slot(ctx, outfit);
    next.inspect(|&i| add_slot(ctx, outfit, i, false)).is_some()
}

/// Sewing made an outfit the player already had: its coupons.
pub fn sewn_duplicate(ctx: &mut Ctx) -> Result<Vec<pb::ItemDetail>, Refused> {
    inventory::grant(ctx, &[(SKIN_COUPON, SEWN_DUPLICATE_COUPONS)])
}

pub fn unlock_slot(ctx: &mut Ctx, req: pb::OutfitDyeUnlockIndexReq) -> HandlerResult {
    let (outfit, index) = (req.outfit_id, req.index);
    let schemes = schemes(ctx, outfit)?;
    let slots = ctx.data().dye.slots;
    ensure!(
        index < slots,
        Status::BadReq,
        "outfit {outfit} has {slots} dye slots, not {index}"
    );
    ensure!(
        !is_open(&schemes, index),
        Status::OutfitSchemeIndexHasUnlocked,
        "slot {index} of {outfit} is open"
    );
    ensure!(
        slot(&schemes, index).is_some(),
        Status::OutfitSchemeIndexNotUnlock,
        "outfit {outfit} has no slot {index}"
    );
    edit(ctx, outfit, true, |s| {
        s.iter_mut()
            .filter(|s| s.scheme_index == index)
            .for_each(|s| s.is_un_lock = true)
    });
    ctx.reply(&pb::OutfitDyeUnlockIndexRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

/// GenericGameAReq{BUY_SLOT, [outfit]}: the next slot, open, paid.
pub fn buy_slot(ctx: &mut Ctx, outfit: u32) -> HandlerResult {
    schemes(ctx, outfit)?;
    let Some(next) = next_slot(ctx, outfit) else {
        return refuse(
            Status::BadReq,
            format!("outfit {outfit} has all its dye slots"),
        );
    };
    if let Some(price) = ctx.data().dye.slot_price {
        inventory::spend(ctx, &[price])?;
    }
    add_slot(ctx, outfit, next, true);
    Ok(())
}

// --- dyeing -------------------------------------------------------------------------------

/// The dye in hand: the colorant chosen for an outfit, and the colour once dyed.
pub fn unsaved(ctx: &Ctx) -> Option<pb::UnSaveOutfitDyeScheme> {
    ctx.player.record(System::Dye, UNSAVED, 0)
}

fn put_unsaved(ctx: &mut Ctx, u: &pb::UnSaveOutfitDyeScheme) {
    ctx.player
        .put_record(System::Dye, UNSAVED, 0, u, &mut ctx.uow);
}

pub fn count(ctx: &Ctx) -> u32 {
    ctx.player.counter(COUNT).max(0) as u32
}

/// The random palette, made when first needed.
fn palette(ctx: &mut Ctx) -> pb::OutfitDyeParam {
    if let Some(p) = ctx.player.record(System::Dye, PALETTE, 0) {
        return p;
    }
    let p = new_palette();
    ctx.player
        .put_record(System::Dye, PALETTE, 0, &p, &mut ctx.uow);
    p
}

/// New numbers (two decimals; per swirl a centre and a strength with a random
/// sign, as the client's own generator, SetSwirlParam, makes them) on picture 1-3 (the
/// generator's Random.Range(1, 4)). A radius of 0 would make the client divide by zero.
fn new_palette() -> pb::OutfitDyeParam {
    let two = |v: f64| (v * 100.0).floor() / 100.0;
    loop {
        let params: Vec<f64> = (0..swirl::PARAMS / 4)
            .flat_map(|_| {
                let sign = if rand::random::<f32>() > 0.5 {
                    1.0
                } else {
                    -1.0
                };
                [
                    two(rand::random()),
                    two(rand::random()),
                    two(rand::random::<f64>()) * sign,
                    two(rand::random()),
                ]
            })
            .collect();
        if swirl::usable(&params) {
            return pb::OutfitDyeParam {
                picture_id: rand::random_range(1..=3),
                params,
                ..Default::default()
            };
        }
    }
}

pub fn reset_palette(ctx: &mut Ctx, outfit: u32) -> HandlerResult {
    schemes(ctx, outfit)?;
    ctx.player
        .delete_record(System::Dye, PALETTE, 0, &mut ctx.uow);
    Ok(())
}

/// A colorant's colour: Some(fixed), None for random; refused if it is no colorant.
fn colorant(ctx: &Ctx, id: u32) -> Result<Option<[u8; 3]>, Refused> {
    match ctx.data().dye.colorants.get(&id) {
        Some(c) => Ok(*c),
        None => refuse(Status::CfgNotFound, format!("{id} is no colorant")),
    }
}

pub fn select(ctx: &mut Ctx, req: pb::OutfitColorantSelectReq) -> HandlerResult {
    schemes(ctx, req.outfit_id)?;
    let fixed = colorant(ctx, req.colorant_item_id)?;
    put_unsaved(
        ctx,
        &pb::UnSaveOutfitDyeScheme {
            outfit_id: req.outfit_id,
            dye_item_id: req.colorant_item_id,
            ..Default::default()
        },
    );
    let param = fixed.is_none().then(|| palette(ctx));
    ctx.reply(&pb::OutfitColorantSelectRsp {
        status: Status::Ok as i32,
        param,
    });
    Ok(())
}

/// The colours the client offers on row `uvy` of the palette.
fn offered(ctx: &mut Ctx, uvy: f32) -> Result<Vec<[u8; 3]>, Refused> {
    let p = palette(ctx);
    let picture = ctx.data().dye.palettes.get(&p.picture_id);
    match picture.and_then(|pic| swirl::candidates(&p.params, pic, uvy)) {
        Some(c) => Ok(c),
        None => refuse(Status::Fail, format!("palette {} unusable", p.picture_id)),
    }
}

/// Which offered colour a random dye gives: the chosen one for certain when `sure`, else with
/// 1/n + `bonus` chance (`roll`), else one of the others alike (`other`). Rolls in [0, 1).
pub fn pick(n: usize, chosen: usize, bonus: f64, sure: bool, roll: f64, other: f64) -> usize {
    if sure || n < 2 || roll < 1.0 / n as f64 + bonus {
        return chosen;
    }
    let k = ((other * (n - 1) as f64) as usize).min(n - 2);
    if k >= chosen { k + 1 } else { k }
}

/// Dye positions on an outfit: 0 to DYE_POSITIONS - 1.
pub const DYE_POSITIONS: u32 = 7;

/// A slot's colours as a photo carries them: at most one per position, each a dye position and
/// an RGB colour (channels 0-255).
fn check_colours(colors: &[pb::PosColor]) -> Result<(), Refused> {
    let mut seen = [false; DYE_POSITIONS as usize];
    for c in colors {
        ensure!(
            c.pos < DYE_POSITIONS,
            Status::BadReq,
            "dye position {} (0-{})",
            c.pos,
            DYE_POSITIONS - 1
        );
        ensure!(
            [c.red, c.green, c.blue].iter().all(|v| *v <= 255),
            Status::BadReq,
            "colour {:?} past 255",
            (c.red, c.green, c.blue)
        );
        ensure!(
            !std::mem::replace(&mut seen[c.pos as usize], true),
            Status::BadReq,
            "dye position {} twice",
            c.pos
        );
    }
    Ok(())
}

fn colour(rgb: [u8; 3], pos: u32) -> pb::PosColor {
    let [red, green, blue] = rgb.map(u32::from);
    pb::PosColor {
        pos,
        red,
        green,
        blue,
    }
}

pub fn dye(ctx: &mut Ctx, req: pb::OutfitDyeReq) -> HandlerResult {
    let schemes = schemes(ctx, req.outfit_id)?;
    ensure!(
        req.pos < DYE_POSITIONS,
        Status::BadReq,
        "dye position {} (0-{})",
        req.pos,
        DYE_POSITIONS - 1
    );
    ensure!(
        is_open(&schemes, req.scheme_index),
        Status::OutfitSchemeIndexNotUnlock,
        "slot {} of {} is closed",
        req.scheme_index,
        req.outfit_id
    );
    let mut held = unsaved(ctx)
        .filter(|u| u.outfit_id == req.outfit_id)
        .unwrap_or_default();
    let (before, full) = (count(ctx), ctx.data().dye.guarantee);
    let (rgb, sure) = match req.specify_color {
        Some(c) => (custom_colour(ctx, &req, held.dye_item_id, c)?, false),
        None => colorant_colour(ctx, &req, held.dye_item_id, before >= full)?,
    };
    // Custom colours count on past full (5 -> 14), a fixed colorant only below it, and the sure
    // random dye empties it.
    let fixed =
        req.specify_color.is_none() && matches!(colorant(ctx, held.dye_item_id), Ok(Some(_)));
    let after = match (sure, fixed) {
        (true, _) => 0,
        (false, true) if before >= full => before,
        _ => before + 1,
    };
    ctx.player
        .set_counter(COUNT, i64::from(after), &mut ctx.uow);
    held.outfit_id = req.outfit_id;
    held.color = Some(colour(rgb, req.pos));
    (held.scheme_index, held.pos) = (req.scheme_index, req.pos);
    put_unsaved(ctx, &held);
    ctx.reply(&pb::OutfitDyeRsp {
        status: Status::Ok as i32,
        pos_color: held.color,
        total_guarantee_dye_num: after,
        ..Default::default()
    });
    Ok(())
}

/// A colour of the player's choosing: one of the chosen colorant used and the Starstones paid.
fn custom_colour(
    ctx: &mut Ctx,
    req: &pb::OutfitDyeReq,
    item: u32,
    c: pb::PosColor,
) -> Result<[u8; 3], Refused> {
    ensure!(
        item != 0,
        Status::NotDye,
        "no colorant chosen for {}",
        req.outfit_id
    );
    colorant(ctx, item)?;
    let mut cost = vec![(item, 1)];
    cost.extend(ctx.data().dye.custom_price);
    inventory::spend(ctx, &cost)?;
    Ok([c.red, c.green, c.blue].map(|v| v.min(255) as u8))
}

/// A colorant's dye (one used): its colour, or for a random colorant one of the offered ones;
/// and whether it was the sure one.
fn colorant_colour(
    ctx: &mut Ctx,
    req: &pb::OutfitDyeReq,
    item: u32,
    full: bool,
) -> Result<([u8; 3], bool), Refused> {
    ensure!(
        item != 0,
        Status::NotDye,
        "no colorant chosen for {}",
        req.outfit_id
    );
    let (got, roll) = match colorant(ctx, item)? {
        Some(rgb) => ((rgb, false), None),
        None => {
            let (rgb, sure, roll) = random_colour(ctx, req, full)?;
            ((rgb, sure), Some(roll))
        }
    };
    inventory::spend(ctx, &[(item, 1)])?;
    if let Some((offered, chosen, given)) = roll {
        // Every random dye, to check the chosen colour's share.
        log!(
            ctx.shared.log,
            "dye-random",
            player = ctx.player.id(),
            outfit = req.outfit_id,
            offered = offered,
            chosen = chosen,
            given = given,
            sure = got.1,
            count_before = count(ctx)
        );
    }
    Ok(got)
}

/// The offered colours, the chosen one and the one given (1-based, as the client counts).
type Roll = (Vec<[u8; 3]>, usize, usize);

/// A random dye's colour, whether it was the sure one, and the roll (for the log).
fn random_colour(
    ctx: &mut Ctx,
    req: &pb::OutfitDyeReq,
    sure: bool,
) -> Result<([u8; 3], bool, Roll), Refused> {
    let offered = offered(ctx, req.uvy)?;
    let chosen = req.add_rate_color_index as usize;
    ensure!(
        (1..=offered.len()).contains(&chosen),
        Status::RandomDyeStuffNotRandomColor,
        "chosen colour {chosen} of {}",
        offered.len()
    );
    let bonus = ctx.data().dye.chosen_bonus;
    let i = pick(
        offered.len(),
        chosen - 1,
        bonus,
        sure,
        rand::random(),
        rand::random(),
    );
    Ok((offered[i], sure, (offered, chosen, i + 1)))
}

pub fn save(ctx: &mut Ctx, req: pb::OutFitDyeSaveReq) -> HandlerResult {
    let schemes = schemes(ctx, req.outfit_id)?;
    let held = unsaved(ctx).filter(|u| u.outfit_id == req.outfit_id);
    let Some((mut held, c)) = held.and_then(|u| u.color.map(|c| (u, c))) else {
        return refuse(
            Status::NotDye,
            format!("nothing dyed for {}", req.outfit_id),
        );
    };
    let mut rsp = pb::OutFitDyeSaveRsp {
        status: Status::Ok as i32,
        ..Default::default()
    };
    if req.is_save_dye_result {
        let index = held.scheme_index;
        ensure!(
            is_open(&schemes, index),
            Status::OutfitSchemeIndexNotUnlock,
            "slot {index} of {} is closed",
            req.outfit_id
        );
        edit(ctx, req.outfit_id, false, |s| {
            if let Some(slot) = s.iter_mut().find(|s| s.scheme_index == index) {
                slot.colors.retain(|k| k.pos != c.pos);
                slot.colors.push(c);
                slot.colors.sort_by_key(|k| k.pos);
            }
        });
        (rsp.scheme_index, rsp.pos_color, rsp.is_save_dye_result) = (index, Some(c), true);
    }
    held.color = None;
    (held.scheme_index, held.pos) = (0, 0);
    put_unsaved(ctx, &held);
    ctx.reply(&rsp);
    quests::on(ctx, quests::Event::Dye);
    Ok(())
}

pub fn random_colour_preview(ctx: &mut Ctx, req: pb::OutfitRandomColorReq) -> HandlerResult {
    schemes(ctx, req.outfit_id)?;
    let random = unsaved(ctx)
        .filter(|u| u.outfit_id == req.outfit_id)
        .is_some_and(|u| ctx.data().dye.colorants.get(&u.dye_item_id) == Some(&None));
    ensure!(
        random,
        Status::RandomDyeStuffNotRandomColor,
        "no random colorant chosen"
    );
    let offered = offered(ctx, req.uvy)?;
    let rgb = offered[rand::random_range(0..offered.len())];
    ctx.reply(&pb::OutfitRandomColorRsp {
        status: Status::Ok as i32,
        outfit_id: req.outfit_id,
        pos_color: Some(colour(rgb, 0)),
    });
    Ok(())
}

pub fn copy_from_photo(ctx: &mut Ctx, req: pb::PhotoShareCopyFashionDyeReq) -> HandlerResult {
    let outfit = req.outfit.unwrap_or_default();
    let Some(from) = outfit.dye_schemes else {
        return refuse(Status::BadReq, "no dye to copy");
    };
    check_colours(&from.colors)?;
    let schemes = schemes(ctx, outfit.outfit_id)?;
    let index = from.scheme_index;
    ensure!(
        is_open(&schemes, index),
        Status::OutfitSchemeIndexNotUnlock,
        "slot {index} of {} is closed",
        outfit.outfit_id
    );
    if let Some(price) = ctx.data().dye.copy_price {
        inventory::spend(ctx, &[price])?;
    }
    edit(ctx, outfit.outfit_id, true, |s| {
        if let Some(slot) = s.iter_mut().find(|s| s.scheme_index == index) {
            slot.colors = from.colors;
        }
    });
    ctx.reply(&pb::PhotoShareCopyFashionDyeRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}
