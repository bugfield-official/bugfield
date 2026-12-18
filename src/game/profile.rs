//! The player's look on their profile card and in the world: picture and status line
//! (gamedata::profile has the rules), phone background, avatar frame and pendant.
//!
//!   UnlockHeadListReq{}  -> {heads: every picture the player has}, asked when the picture
//!                           list opens (no notice when one unlocks)
//!   ChangeHeadReq{head}  -> {head: the picture now}; a picture the Head table lacks
//!                           CFG_NOT_FOUND (head 0, say), one not unlocked HEAD_NOT_UNLOCK,
//!                           both with the current picture
//!   ChangeSignReq{sign}  -> {sign}; an empty line is allowed ({} -> OK), longer than
//!                           Player_Sign_Text_Cout ILLEGAL_LEN
//!   ChangePhoneBackgroundReq{phoneBackground} -> {phoneBackground: the one now}: a wallpaper
//!                           item (bag tag WallPaper) the player holds; none or no wallpaper
//!                           SYS_ERR ({} -> SYS_ERR with the current one), one not held
//!                           PHONE_BACKGROUND_NOT_UNLOCK, both with the current one
//!   UpdatePlayerAppearanceReq{appearance{avatar_frame, pendant}} -> {appearance}: each a held
//!                           item of its bag tag (AvatarFrame, Pendant), 0 for none ({} -> OK,
//!                           echoed); the client has no code of its own for them: an item of
//!                           another kind CFG_NOT_FOUND, one not held ITEM_NOT_ENOUGH.
//! Holding the item is the unlock, wherever it came from (inventory::check_held).
//! Others see the picture, status, background and frame on the player's card (game::friend),
//! and the frame on the scene card (game::scene), for the players who arrive after.

use super::{Ctx, HandlerResult, Refused, inventory, quests, scene};
use crate::ensure;
use crate::gamedata::profile::Unlock;
use crate::proto::pb::{EBagItemTag as Tag, SceneActionType};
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
