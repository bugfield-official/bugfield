//! The player's look on their profile card and in the world: picture and status line
//! (gamedata::profile has the rules), phone background and case, avatar frame and pendant; the
//! gender on the card, and what of it others are not shown.
//!
//!   UnlockHeadListReq{}  -> {heads: every picture the player has}, asked when the picture
//!                           list opens (no notice when one unlocks)
//!   ChangeHeadReq{head}  -> {head: the picture now}; a picture the Head table lacks
//!                           CFG_NOT_FOUND (head 0, say), one not unlocked HEAD_NOT_UNLOCK,
//!                           both with the current picture
//!   ChangeSignReq{sign}  -> {sign}; an empty line is allowed ({} -> OK), longer than
//!                           Player_Sign_Text_Cout ILLEGAL_LEN, with a listed word BAD_WORD
//!                           (game::words)
//!   ChangePhoneBackgroundReq{phoneBackground} -> {phoneBackground: the one now}: a wallpaper
//!                           item (bag tag WallPaper) the player holds; none or no wallpaper
//!                           SYS_ERR ({} -> SYS_ERR with the current one), one not held
//!                           PHONE_BACKGROUND_NOT_UNLOCK, both with the current one
//!   UpdatePlayerAppearanceReq{appearance{avatar_frame, pendant}} -> {appearance}: each a held
//!                           item of its bag tag (AvatarFrame, Pendant), 0 for none ({} -> OK,
//!                           echoed); the client has no code of its own for them: an item of
//!                           another kind CFG_NOT_FOUND, one not held ITEM_NOT_ENOUGH.
//!   ChangePhoneCaseReq{phoneCase} -> {phoneCase}, then UPDATE_PHONE_CASE for everyone who sees
//!                           the player: a held item of bag tag PhoneCase; anything else
//!                           CFG_NOT_FOUND ({} too), one not held ITEM_NOT_ENOUGH
//!   ChangePlayerSexReq{sex} -> {sex}: none (kept secret), male or female; another BAD_REQ
//!   ChangeIsHideBirthdayReq{} -> {}: the birthday hidden, or shown again
//!   ChangeHideTypeReq{hideType} -> {hideValue: every part hidden now, added up}: one part
//!                           (HideType: account, status line, abyss rank) hidden, or shown
//!                           again; no part or several BAD_REQ. The card tells others'
//!                           clients what to leave out; a hidden abyss rank is not sent.
//! Holding the item is the unlock, wherever it came from (inventory::check_held).
//! Others see the picture, status, background and frame on the player's card (game::friend),
//! and the frame on the scene card (game::scene), for the players who arrive after.

use super::{Ctx, HandlerResult, Refused, abyss, inventory, quests, refuse, scene, words};
use crate::ensure;
use crate::gamedata::profile::Unlock;
use crate::proto::pb::{EBagItemTag as Tag, HideType, SceneActionType};
use crate::proto::{Status, pb};

/// Whether the player has what `unlock` asks for.
fn has(ctx: &Ctx, unlock: Unlock) -> bool {
    match unlock {
        Unlock::Free => true,
        Unlock::Item(item) => inventory::count(ctx, item) > 0,
        Unlock::CharacterLevel { character, level } => ctx
            .player
            .character(character)
            .is_some_and(|c| c.level >= level),
    }
}

/// Every picture the player has, in the table's order.
pub fn heads(ctx: &Ctx) -> Vec<u32> {
    let heads = &ctx.data().profile.heads;
    heads
        .iter()
        .filter(|(_, u)| has(ctx, *u))
        .map(|(id, _)| *id)
        .collect()
}

pub fn unlock_head_list(ctx: &mut Ctx, _req: pb::UnlockHeadListReq) -> HandlerResult {
    ctx.reply(&pb::UnlockHeadListRsp {
        status: Status::Ok as i32,
        heads: heads(ctx),
    });
    Ok(())
}

pub fn change_head(ctx: &mut Ctx, req: pb::ChangeHeadReq) -> HandlerResult {
    let head = req.head;
    let refused = match ctx.data().profile.unlock(head) {
        None => Some(Refused::new(Status::CfgNotFound, format!("no head {head}"))),
        Some(u) if !has(ctx, u) => Some(Refused::new(
            Status::HeadNotUnlock,
            format!("head {head} is not unlocked ({u:?})"),
        )),
        Some(_) => None,
    };
    if let Some(r) = refused {
        let current = ctx.player.row.head;
        ctx.refused("ChangeHeadReq", r, |status| pb::ChangeHeadRsp {
            status,
            head: current,
        });
        return Ok(());
    }
    ctx.player.set_head(head, &mut ctx.uow);
    ctx.reply(&pb::ChangeHeadRsp {
        status: Status::Ok as i32,
        head,
    });
    Ok(())
}

pub fn change_sign(ctx: &mut Ctx, req: pb::ChangeSignReq) -> HandlerResult {
    let max = ctx.data().profile.sign_max;
    let n = req.sign.chars().count();
    ensure!(
        n <= max,
        Status::IllegalLen,
        "a status of {n} characters (at most {max})"
    );
    words::allowed(ctx, "status", &req.sign)?;
    ctx.player.set_sign(&req.sign, &mut ctx.uow);
    ctx.reply(&pb::ChangeSignRsp {
        status: Status::Ok as i32,
        sign: req.sign,
    });
    Ok(())
}

pub fn change_phone_background(ctx: &mut Ctx, req: pb::ChangePhoneBackgroundReq) -> HandlerResult {
    let id = req.phone_background;
    let checked = if id == 0 {
        Err(Refused::new(Status::SysErr, "no background"))
    } else {
        let held = inventory::check_held;
        held(
            ctx,
            id,
            Tag::WallPaper,
            Status::SysErr,
            Status::PhoneBackgroundNotUnlock,
        )
    };
    if let Err(r) = checked {
        let current = ctx.player.profile.phone_background;
        ctx.refused("ChangePhoneBackgroundReq", r, |status| {
            pb::ChangePhoneBackgroundRsp {
                status,
                phone_background: current,
            }
        });
        return Ok(());
    }
    let changed = ctx.player.profile.phone_background != id;
    ctx.player.profile.phone_background = id;
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::ChangePhoneBackgroundRsp {
        status: Status::Ok as i32,
        phone_background: id,
    });
    if changed {
        quests::on(ctx, quests::Event::CardChanged);
    }
    Ok(())
}

pub fn change_phone_case(ctx: &mut Ctx, req: pb::ChangePhoneCaseReq) -> HandlerResult {
    let id = req.phone_case;
    inventory::check_held(
        ctx,
        id,
        Tag::PhoneCase,
        Status::CfgNotFound,
        Status::ItemNotEnough,
    )?;
    let changed = ctx.player.profile.phone_case != id;
    ctx.player.profile.phone_case = id;
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::ChangePhoneCaseRsp {
        status: Status::Ok as i32,
        phone_case: id,
    });
    let shown = pb::ScenePlayer {
        phone_case: id,
        ..Default::default()
    };
    scene::announce_change(ctx, SceneActionType::UpdatePhoneCase, shown);
    if changed {
        quests::on(ctx, quests::Event::CardChanged);
    }
    Ok(())
}

pub fn change_sex(ctx: &mut Ctx, req: pb::ChangePlayerSexReq) -> HandlerResult {
    ensure!(
        pb::ESexType::try_from(req.sex).is_ok(),
        Status::BadReq,
        "gender {}",
        req.sex
    );
    ctx.player.profile.sex = req.sex;
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::ChangePlayerSexRsp {
        status: Status::Ok as i32,
        sex: req.sex,
    });
    Ok(())
}

pub fn toggle_birthday(ctx: &mut Ctx, _req: pb::ChangeIsHideBirthdayReq) -> HandlerResult {
    ctx.player.profile.is_hide_birthday ^= true;
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::ChangeIsHideBirthdayRsp {
        status: Status::Ok as i32,
    });
    Ok(())
}

pub fn toggle_hidden(ctx: &mut Ctx, req: pb::ChangeHideTypeReq) -> HandlerResult {
    let part = match HideType::try_from(req.hide_type) {
        Ok(part) if part != HideType::None => part,
        _ => return refuse(Status::BadReq, format!("hide type {}", req.hide_type)),
    };
    ctx.player.profile.hide_value ^= part as u32;
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::ChangeHideTypeRsp {
        status: Status::Ok as i32,
        hide_value: ctx.player.profile.hide_value,
    });
    if part == HideType::AbyssRankType {
        abyss::show_title_to_others(ctx);
    }
    Ok(())
}

/// Whether the player hides this part of their card.
pub fn hides(ctx: &Ctx, part: HideType) -> bool {
    ctx.player.profile.hide_value & part as u32 != 0
}

pub fn update_appearance(ctx: &mut Ctx, req: pb::UpdatePlayerAppearanceReq) -> HandlerResult {
    let asked = req.appearance.unwrap_or_default();
    for (id, tag) in [
        (asked.avatar_frame, Tag::AvatarFrame),
        (asked.pendant, Tag::Pendant),
    ] {
        if id != 0 {
            inventory::check_held(ctx, id, tag, Status::CfgNotFound, Status::ItemNotEnough)?;
        }
    }
    let changed = ctx.player.profile.appearance.unwrap_or_default() != asked;
    ctx.player.profile.appearance = Some(asked);
    ctx.player.save_profile(&mut ctx.uow);
    ctx.reply(&pb::UpdatePlayerAppearanceRsp {
        status: Status::Ok as i32,
        appearance: Some(asked),
    });
    scene::announce(ctx, SceneActionType::UpdateAppearance, None);
    if changed {
        quests::on(ctx, quests::Event::CardChanged);
    }
    Ok(())
}
